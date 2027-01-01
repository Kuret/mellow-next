// Serve recorded pages to one engine, without any network. Every host of the
// corpus must resolve to this process, which replay.sh arranges.
//
//   node replay-server.mjs <certificate folder>
//
// A page repeats its own recorded requests and reports what it saw of each.
// The control port has /result/<page>: what happened to every request, or null
// for one that was never made. Answers are empty bodies of the right type.
import { createHash } from 'node:crypto'
import { readFileSync, readdirSync } from 'node:fs'
import http from 'node:http'
import https from 'node:https'
import path from 'node:path'

const folder = process.argv[2]
const CONTROL = 8199
const root = path.join(import.meta.dirname, '../pages')
const pages = new Map(readdirSync(root).map(id => {
  const page = JSON.parse(readFileSync(path.join(root, id, 'requests.json')))
  const html = readFileSync(path.join(root, id, 'page.html'), 'utf8')
  return [id, { ...page, html, arrived: new Set(), seen: new Map(), other: [], busy: new Set(), slow: [], scripts: new Map(), last: 0 }]
}))
const canonical = url => new URL(url).href
// The page that is being replayed. One at a time, because pages share hosts.
let current

const SCRIPT = `
const list = @list, name = @name, index = @index
const pause = ms => new Promise(done => setTimeout(done, ms))
const load = (tag, set) => new Promise(done => {
  const element = document.createElement(tag)
  element.onload = () => done(true)
  element.onerror = () => done(false)
  Object.assign(element, set)
  document.body.append(element)
})
const ask = {
  script: url => load('script', { src: url }),
  style: url => load('link', { rel: 'stylesheet', href: url }),
  image: url => load('img', { src: url }),
  font: url => new FontFace('x', 'url(' + JSON.stringify(url) + ')').load().then(() => true, () => false),
  media: url => new Promise(done => {
    const audio = new Audio()
    audio.onloadedmetadata = () => done(true)
    audio.onerror = () => done(false)
    audio.src = url
  }),
  fetch: (url, method) => fetch(url, {
    method, credentials: 'omit', cache: 'no-store', ...(['GET', 'HEAD'].includes(method) ? {} : { body: '' }),
  }).then(() => true, () => false),
  object: url => load('object', { type: 'image/svg+xml', data: url }),
  ping: url => { navigator.sendBeacon(url, ''); return pause(200) },
  websocket: url => new Promise(done => {
    const socket = new WebSocket(url)
    socket.onopen = () => { done(true); socket.close() }
    socket.onerror = () => done(false)
  }),
  // Some engines fire nothing for a blocked frame, and the page can't tell anyway.
  frame: url => Promise.race([load('iframe', { src: url }), pause(700)]),
}
const tell = (what, more) => fetch('https://corpus.test/__corpus/' + what + '?' + new URLSearchParams({ page: name, ...more }), { cache: 'no-store' }).catch(() => {});
(async () => {
  const queue = [...list]
  await Promise.all(Array.from({ length: 6 }, async () => {
    for (let next; (next = queue.shift());) {
      const [i, kind, url, method] = next
      const start = performance.now()
      const ok = await Promise.race([ask[kind](url, method).catch(() => false), pause(4000)])
      await tell('seen', { i, ok: ok === true ? 1 : 0, ms: Math.round(performance.now() - start) })
    }
  }))
  await tell('end', { i: index })
  if (window === top) document.title = 'asked ' + name
})()`

const REPEATED = new Set(['script', 'style', 'image', 'font', 'media', 'fetch', 'object', 'ping', 'websocket', 'frame'])

function html(page, index, body) {
  const source = page.requests[index].url
  const mine = []
  page.requests.forEach((r, i) => {
    // A later hop follows from the first one.
    if (r.via === undefined && REPEATED.has(r.kind) && (r.source ?? page.top) === source) {
      mine.push([i, r.kind, r.url, r.method ?? 'GET'])
    }
  })
  const script = SCRIPT.replace('@list', () => JSON.stringify(mine)).replace('@name', () => JSON.stringify(page.id)).replace('@index', index)
  // A file of its own, on a host that no list names. The lists can empty an inline script that mentions some
  // of these very addresses.
  page.scripts.set(index, script)
  return `<!doctype html><html lang="en"><meta charset="utf-8"><title>${page.id}</title><body>${body}`
    + `<script src="https://corpus.test/__corpus/script?page=${page.id}&i=${index}"></script>`
}

// A tenth of a second of silence, 8-bit mono at 8 kHz.
const WAV = Buffer.concat([
  Buffer.from('UklGRkQDAABXQVZFZm10IBAAAAABAAEAQB8AAEAfAAABAAgAZGF0YSADAAA=', 'base64'), Buffer.alloc(800, 128),
])
const FONT = readFileSync(path.join(import.meta.dirname, '../../../../probe/src/blocking/square.ttf'))
const PIXEL = Buffer.from('R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7', 'base64')
const ANSWERS = {
  script: ['text/javascript', ''], style: ['text/css', ''], image: ['image/gif', PIXEL], font: ['font/ttf', FONT],
  media: ['audio/wav', WAV], fetch: ['application/json', '{}'], ping: ['text/plain', ''],
  object: ['image/svg+xml', '<svg xmlns="http://www.w3.org/2000/svg"/>'],
}
const headers = type => ({
  'Content-Type': type, 'Cache-Control': 'no-store', 'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': '*', 'Access-Control-Allow-Methods': '*', 'Timing-Allow-Origin': '*',
})

function answer(request, response, scheme) {
  const url = new URL(`${scheme}://${request.headers.host}${request.url}`)
  const send = (status, type, body, more = {}) => response.writeHead(status, { ...headers(type), ...more }).end(body)
  if (url.pathname.startsWith('/__corpus/')) {
    const page = pages.get(url.searchParams.get('page'))
    const i = Number(url.searchParams.get('i'))
    page.last = Date.now()
    if (url.pathname.endsWith('/script')) return send(200, 'text/javascript', page.scripts.get(i))
    if (url.pathname.endsWith('/end')) {
      page.busy.delete(i)
    } else {
      page.seen.set(i, url.searchParams.get('ok') === '1')
      const ms = Number(url.searchParams.get('ms'))
      if (ms > 1000) page.slow.push(`${page.requests[i].kind} ${i} ${ms} ms`)
    }
    return send(204, 'text/plain')
  }
  if (request.method === 'OPTIONS') return send(204, 'text/plain')
  const top = [...pages.values()].find(p => canonical(p.top) === url.href)
  if (top && request.headers['sec-fetch-dest'] !== 'empty' && (top !== current || !top.arrived.size)) {
    current = top
    for (const list of [top.arrived, top.seen, top.busy]) list.clear()
    top.other.length = top.slow.length = 0
  }
  if (!current) return send(404, 'text/plain', '')
  const index = current.requests.findIndex(r => canonical(r.url) === url.href && (r.method ?? 'GET') === request.method)
  const found = index < 0 ? current.requests.findIndex(r => canonical(r.url) === url.href) : index
  if (found < 0) {
    current.other.push(url.href)
    return send(200, 'text/plain', '')
  }
  const recorded = current.requests[found]
  // The same address can be recorded for several kinds and methods.
  current.requests.forEach((r, i) => { if (canonical(r.url) === url.href) current.arrived.add(i) })
  const next = current.requests.find(r => r.via !== undefined && canonical(current.requests[r.via].url) === url.href)
  if (next) return send(307, 'text/plain', '', { Location: next.url })
  current.last = Date.now()
  if (['document', 'frame'].includes(recorded.kind)) {
    current.busy.add(found)
    return send(200, 'text/html', html(current, found, found ? '' : current.html))
  }
  return send(200, ...(ANSWERS[recorded.kind] ?? ['text/plain', '']))
}

function socket(request, stream) {
  const url = `wss://${request.headers.host}${request.url}`
  current?.requests.forEach((r, i) => {
    if (r.kind === 'websocket' && canonical(r.url).replace('ws:', 'wss:') === canonical(url)) current.arrived.add(i)
  })
  const accept = createHash('sha1').update(request.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')
  stream.on('error', () => {})
  stream.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n'
    + `Sec-WebSocket-Accept: ${accept.digest('base64')}\r\n\r\n`)
  stream.on('data', () => stream.end())
}

function result(page) {
  const outcomes = page.requests.map((r, i) => {
    if (i === 0) return page.arrived.has(0) ? 'allowed' : null
    if (page.arrived.has(i)) return 'allowed'
    // Later hops share the answer that the page got for the first one.
    let first = i, reached = true
    while (page.requests[first].via !== undefined) {
      first = page.requests[first].via
      reached &&= page.arrived.has(first)
    }
    if (!page.seen.has(first) || !reached) return null
    const address = new URL(r.url)
    const shorter = other => other.startsWith(address.origin + address.pathname)
    if (address.search && page.other.some(shorter)) return 'rewritten'
    return page.seen.get(first) ? 'replaced' : 'blocked'
  })
  // Every document has asked for its part, and nothing came after that. Pings
  // have no end that a page can see.
  const done = page.arrived.has(0) && !page.busy.size && Date.now() - page.last > 400
  const waiting = [...page.busy].map(i => page.requests[i].url)
  return { done, outcomes, other: page.other, waiting, slow: page.slow }
}

const tls = { cert: readFileSync(path.join(folder, 'site.crt')), key: readFileSync(path.join(folder, 'site.key')) }
const listen = (port, server) => new Promise(done =>
  server.on('upgrade', socket).on('clientError', (_, stream) => stream.destroy()).listen(port, '127.0.0.1', done))
// Some hosts use a port of their own.
const secure = new Set([443]), plain = new Set([80])
for (const { url } of [...pages.values()].flatMap(page => page.requests)) {
  const { protocol, port } = new URL(url)
  if (port) (['https:', 'wss:'].includes(protocol) ? secure : plain).add(Number(port))
}
await Promise.all([
  ...[...secure].map(port => listen(port, https.createServer(tls, (q, s) => answer(q, s, 'https')))),
  ...[...plain].map(port => listen(port, http.createServer((q, s) => answer(q, s, 'http')))),
])
http.createServer((request, response) => {
  const page = pages.get(request.url.replace('/result/', ''))
  response.writeHead(page ? 200 : 404, headers('application/json')).end(page ? JSON.stringify(result(page)) : '')
}).listen(CONTROL, '127.0.0.1', () => console.log('ready'))
