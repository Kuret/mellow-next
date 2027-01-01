// Record pages for the corpus. This is the only tool here that uses the
// network. One browser with a fresh profile, never signed in, no clicks.
//
//   node record.mjs <corpus-import binary> [--all | id ...]
//
// Without ids it records the sites that have no folder yet. The result goes
// through a pipe to corpus-import, which scrubs it before anything is stored.
import { spawn } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { Chromium } from './chromium.mjs'

const root = path.join(import.meta.dirname, '..')
const pages = path.join(root, 'pages')
const sites = JSON.parse(readFileSync(path.join(root, 'sites.json')))
const [importer, ...ids] = process.argv.slice(2)
const KINDS = {
  Document: 'frame', Stylesheet: 'style', Image: 'image', Media: 'media', Font: 'font', Script: 'script',
  XHR: 'fetch', Fetch: 'fetch', EventSource: 'fetch', Ping: 'ping',
}
const pause = ms => new Promise(done => setTimeout(done, ms))

// Tag names, ids and classes. No text and no other attributes.
const TREE = `(() => {
  const skip = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'LINK', 'META'])
  let left = 4000
  const walk = element => {
    left--
    const children = element.tagName === 'svg' ? [] : [...element.children]
    return {
      tag: element.tagName.toLowerCase(), id: typeof element.id === 'string' ? element.id : '',
      classes: [...element.classList],
      children: children.filter(c => !skip.has(c.tagName) && left > 0).map(walk),
    }
  }
  return JSON.stringify(walk(document.body))
})()`

async function record(browser, site) {
  const { browserContextId } = await browser.send('Target.createBrowserContext')
  const { targetId } = await browser.send('Target.createTarget', { url: 'about:blank', browserContextId, width: 1280, height: 900 })
  const { sessionId } = await browser.send('Target.attachToTarget', { targetId, flatten: true })
  const documents = new Map(), parents = new Map(), types = new Map([[sessionId, 'page']])
  let requests = [], last = new Map(), loader, status = 0, top = site.url, loaded = false
  const add = (id, request) => {
    last.set(id, requests.length)
    requests.push(request)
  }
  const prepare = async session => {
    const send = (method, params) => browser.send(method, params, session).catch(() => {})
    await Promise.all([
      send('Network.enable'), send('Page.enable'),
      send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true }),
    ])
    await send('Runtime.runIfWaitingForDebugger')
  }
  const handle = (method, p, session) => {
    if (method === 'Target.attachedToTarget') {
      sessions.set(p.sessionId, handle)
      types.set(p.sessionId, p.targetInfo.type)
      prepare(p.sessionId)
    } else if (method === 'Page.frameAttached') {
      parents.set(p.frameId, p.parentFrameId)
    } else if (method === 'Page.loadEventFired' && session === sessionId) {
      loaded = true
    } else if (method === 'Network.webSocketCreated') {
      add(p.requestId, { kind: 'websocket', url: p.url, method: 'GET', source: null, via: null })
    } else if (method === 'Network.responseReceived' && p.requestId === loader) {
      status = p.response.status
    } else if (method === 'Network.requestWillBeSent') {
      if (p.type === 'Preflight') return
      const { url, method: verb } = p.request
      if (p.type === 'Document' && p.frameId === targetId) {
        // A new page, or a redirect to it. Only the last one counts.
        requests = []
        last = new Map()
        loader = p.requestId
        loaded = false
        top = url
        documents.set(p.frameId, url)
        return add(p.requestId, { kind: 'document', url, method: 'GET', source: null, via: null })
      }
      let source = p.documentURL
      if (p.type === 'Document') {
        source = documents.get(parents.get(p.frameId)) ?? top
        documents.set(p.frameId, url)
      }
      // A worker has an address, but its page is what asks.
      if (!['page', 'iframe'].includes(types.get(session))) source = top
      const via = p.redirectResponse ? last.get(p.requestId) ?? null : null
      add(p.requestId, { kind: KINDS[p.type] ?? 'other', url, method: verb, source, via })
    }
  }
  sessions.set(sessionId, handle)
  await prepare(sessionId)
  try {
    const { errorText } = await browser.send('Page.navigate', { url: site.url }, sessionId)
    if (errorText) throw new Error(errorText)
    for (let i = 0; i < 60 && !loaded; i++) await pause(250)
    // Scroll, because most adverts only load when they come near.
    for (let i = 0; i < 8; i++) {
      await browser.send('Runtime.evaluate', { expression: 'scrollBy(0, 700)' }, sessionId)
      await pause(700)
    }
    if (status >= 400 || !status) throw new Error('status ' + status)
    const { result } = await browser.send('Runtime.evaluate', { expression: TREE, returnByValue: true }, sessionId)
    return {
      id: site.id, group: site.group, top, recorded: new Date().toISOString().slice(0, 10),
      requests, tree: JSON.parse(result.value),
    }
  } finally {
    await browser.send('Target.disposeBrowserContext', { browserContextId })
  }
}

const store = raw => new Promise((done, fail) => {
  const child = spawn(importer, [pages], { stdio: ['pipe', 'inherit', 'inherit'] })
  child.on('exit', code => code ? fail(new Error('import failed')) : done())
  child.stdin.end(JSON.stringify(raw))
})

const sessions = new Map()
const wanted = sites.filter(({ id }) =>
  ids.includes('--all') || (ids.length ? ids.includes(id) : !existsSync(path.join(pages, id))))
const browser = await Chromium.start(['--block-new-web-contents', '--lang=nl-NL'])
browser.onEvent = (method, params, session) => sessions.get(session)?.(method, params, session)
let failed = 0
try {
  // Three tabs in one browser.
  await Promise.all([1, 2, 3].map(async () => {
    for (let site; (site = wanted.shift());) {
      try {
        const raw = await Promise.race([record(browser, site), pause(45000).then(() => { throw new Error('too slow') })])
        // A refusal or an interstitial asks for next to nothing.
        if (raw.requests.length < (site.least ?? 15)) throw new Error(`only ${raw.requests.length} requests at ${new URL(raw.top).host}`)
        await store(raw)
      } catch (error) {
        failed++
        console.log(`${site.id}: not recorded, ${error.message}`)
      }
    }
  }))
} finally {
  await browser.stop()
}
process.exit(failed ? 1 : 0)
