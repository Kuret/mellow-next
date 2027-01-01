// Run every fixture in a plain Chromium, once without filtering and once with
// the stand-in policy behind DevTools interception. It proves the fixtures:
// each signal must show both outcomes in a real engine. It is no adapter.
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { Chromium } from './chromium.mjs'

// Limits of this driver, not of a product engine. DevTools can't hold back a
// WebSocket, and the stand-in has no procedural rules.
const LIMITS = { procedural: ['match', 'later'], websocket: ['socket'] }
const KINDS = {
  Document: 'frame', Stylesheet: 'style', Image: 'image', Media: 'media', Font: 'font', Script: 'script',
  XHR: 'fetch', Fetch: 'fetch', Ping: 'ping', WebSocket: 'websocket',
}
const pause = ms => new Promise(done => setTimeout(done, ms))
const site = spawn(process.argv[2], { stdio: ['pipe', 'pipe', 'inherit'] })
const lines = createInterface({ input: site.stdout })[Symbol.asyncIterator]()
const line = async () => JSON.parse((await lines.next()).value)
let turn = Promise.resolve()
const question = (rules, ask) => turn = turn.then(() => {
  site.stdin.write(JSON.stringify({ ...rules, ask }) + '\n')
  return line()
})
const { origin } = await line()
const json = path => fetch(origin + path).then(r => r.status === 204 ? null : r.json())

const sessions = new Map()

async function open(browser, name, rules) {
  const filtering = !!rules
  const ask = it => question(rules, it)
  const { visit, url } = await json('/open/' + name)
  const { browserContextId } = await browser.send('Target.createBrowserContext')
  const { targetId } = await browser.send('Target.createTarget', { url: 'about:blank', browserContextId })
  const top = url.split('?')[0]
  let stopped = false
  const document = asked => ask({ document: {
    url: asked, top: url,
    // A real adapter reports names it finds. These are all there can be.
    classes: ['mellow-generic-class', 'mellow-generic-later', 'mellow-generic-excepted'], ids: ['mellow-generic-id'],
  } })
  // Install the rules in a session before anything in it runs.
  const prepare = async (session, type) => {
    const send = (method, params) => browser.send(method, params, session)
    if (filtering && type !== 'service_worker_page') {
      await send('Fetch.enable', { patterns: [{ urlPattern: '*' }] }).catch(() => {})
    }
    if (type === 'page' || type === 'iframe') {
      await send('Page.enable')
      if (filtering) {
        const rules = {}
        for (const at of [url, url.replace('//page.', '//frame.')]) rules[new URL(at).hostname] = await document(at)
        await send('Page.addScriptToEvaluateOnNewDocument', { source: `(() => {
          const rules = ${JSON.stringify(rules)}
          let host = location.hostname
          try { host ||= parent.location.hostname } catch {}
          const mine = rules[host]
          if (!mine) return
          Function(mine.scriptlets)()
          const sheet = new CSSStyleSheet()
          sheet.replaceSync(mine.css + mine.selectors.map(s => s + '{display:none!important}').join(''))
          document.adoptedStyleSheets = [sheet]
        })()` })
      }
    }
    await send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true }).catch(() => {})
    await send('Runtime.runIfWaitingForDebugger').catch(() => {})
  }
  const paused = async (event, session) => {
    const send = (method, params) => browser.send(method, { requestId: event.requestId, ...params }, session)
    const { url: asked, method } = event.request
    if (event.responseStatusCode) {
      const headers = event.responseHeaders.filter(h => h.name.toLowerCase() !== 'content-length')
      const { csp } = await document(asked)
      const { body, base64Encoded } = await send('Fetch.getResponseBody')
      return send('Fetch.fulfillRequest', {
        responseCode: event.responseStatusCode, responseHeaders: [...headers, { name: 'Content-Security-Policy', value: csp }],
        body: base64Encoded ? body : Buffer.from(body).toString('base64'),
      })
    }
    let kind = KINDS[event.resourceType] ?? 'other'
    if (kind === 'frame' && asked.split('?')[0] === top) kind = 'document'
    // DevTools has no kind for an <object>.
    if (asked.endsWith('.svg') && asked.includes('/requests/')) kind = 'object'
    const verdict = await ask({ check: { url: asked, source: event.request.headers.Referer ?? url, top: url, kind, method } })
    if (verdict.block || verdict.stop) {
      stopped ||= !!verdict.stop
      return send('Fetch.failRequest', { errorReason: 'BlockedByClient' })
    }
    if (verdict.rewrite && kind === 'document') {
      return send('Fetch.fulfillRequest', { responseCode: 307, responseHeaders: [{ name: 'Location', value: verdict.rewrite }] })
    }
    if (verdict.rewrite) return send('Fetch.continueRequest', { url: verdict.rewrite })
    if (verdict.replace) {
      return send('Fetch.fulfillRequest', {
        responseCode: 200, responseHeaders: [{ name: 'Content-Type', value: verdict.replace.mime }],
        body: Buffer.from(verdict.replace.body).toString('base64'),
      })
    }
    const { csp } = kind === 'document' ? await document(asked) : {}
    return send('Fetch.continueRequest', csp ? { interceptResponse: true } : {})
  }
  const handle = (method, params, session) => {
    const report = error => {
      // A frame can disappear while a command is under way.
      if (!/Session with given id|Invalid InterceptionId/.test(error.message)) console.error(name, error.message)
    }
    if (method === 'Target.attachedToTarget') {
      sessions.set(params.sessionId, handle)
      prepare(params.sessionId, params.targetInfo.type).catch(report)
    } else if (method === 'Fetch.requestPaused') {
      paused(params, session).catch(report)
    } else if (method === 'Page.windowOpen') {
      const check = { url: params.url, source: url, top: url, kind: 'popup', method: 'GET' }
      const allowed = filtering ? ask({ check }) : Promise.resolve({ allow: true })
      allowed.then(v => v.allow && json(`/visit/${visit}/opened?url=${params.url}`)).catch(report)
    }
  }
  const { sessionId } = await browser.send('Target.attachToTarget', { targetId, flatten: true })
  sessions.set(sessionId, handle)
  await prepare(sessionId, 'page')
  await browser.send('Page.navigate', { url }, sessionId)
  return { visit, sessionId, browserContextId, stopped: () => stopped }
}

// `rules` is null for a run without filtering.
async function run(browser, fixture, rules) {
  const filtering = !!rules, expected = filtering && !rules.off
  const page = await open(browser, fixture.name, rules)
  const state = () => json(`/visit/${page.visit}/state`)
  if (fixture.holds) {
    while (!(await state()).holding) await pause(20)
    await json(`/visit/${page.visit}/release`)
  }
  for (let i = 0; i < fixture.clicks; i++) {
    await pause(400)
    for (const type of ['mousePressed', 'mouseReleased']) {
      await browser.send('Input.dispatchMouseEvent', { type, x: 100, y: 100, button: 'left', clickCount: 1 }, page.sessionId)
    }
  }
  const start = Date.now()
  while (!(await state()).complete && !page.stopped() && Date.now() - start < 15000) await pause(50)
  await pause(400)
  let problems = await json(`/visit/${page.visit}/check?filtering=${expected ? 'on' : 'off'}`)
  const limits = filtering ? LIMITS[fixture.name] ?? [] : []
  problems = problems.filter(p => !limits.some(part => p.startsWith(`${fixture.name}/${part}:`)))
  console.log(problems.length ? 'FAIL' : 'ok  ', expected ? 'filtered  ' : 'unfiltered', fixture.name, `${Date.now() - start} ms`)
  for (const problem of problems) console.log('       ', problem)
  if (problems.length) console.log('        arrived:', (await state()).seen.map(s => s.join('/')).join(' '))
  await browser.send('Target.disposeBrowserContext', { browserContextId: page.browserContextId })
  return problems.length
}

const { fixtures } = await json('/suite.json')
const only = process.argv.slice(3)
const browser = await Chromium.start(['--block-new-web-contents'])
browser.onEvent = (method, params, session) => sessions.get(session)?.(method, params, session)
let failed = 0
try {
  console.log((await browser.send('Browser.getVersion')).product)
  const jobs = fixtures.filter(f => !only.length || only.includes(f.name)).flatMap(fixture => {
    const updated = fixture.name === 'update-next'
    const runs = [null, { updated, off: false }]
    if (fixture.name.startsWith('switch')) runs.push({ updated, off: true })
    return runs.map(rules => () => run(browser, fixture, rules))
  })
  await Promise.all(Array.from({ length: 6 }, async () => {
    for (let job; (job = jobs.shift());) {
      const problems = await job()
      failed += problems
    }
  }))
} finally {
  await browser.stop()
  site.stdin.end()
}
process.exit(failed ? 1 : 0)
