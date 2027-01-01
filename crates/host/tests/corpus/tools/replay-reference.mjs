// Prove the replay with a plain Chromium. Without filtering every request
// must arrive. With the stored answers of the core applied through DevTools,
// corpus-compare must find no difference.
//
//   replay.sh node replay-reference.mjs <off|on> <results folder> [page ...]
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { Chromium } from './chromium.mjs'

const [mode, out, ...only] = process.argv.slice(2)
const root = path.join(import.meta.dirname, '../pages')
mkdirSync(out, { recursive: true })
const browser = await Chromium.start(['--ignore-certificate-errors', '--autoplay-policy=no-user-gesture-required'])
const sessions = new Map()
browser.onEvent = (method, params, session) => sessions.get(session)?.(method, params, session)
// An empty body is no image, so the page would see an error.
const PIXEL = 'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'
const pause = ms => new Promise(done => setTimeout(done, ms))
const href = url => new URL(url).href

for (const id of only.length ? only : readdirSync(root)) {
  const page = JSON.parse(readFileSync(path.join(root, id, 'requests.json')))
  const verdicts = new Map()
  if (mode === 'on') {
    for (const line of readFileSync(path.join(root, id, 'verdicts.txt'), 'utf8').split('\n').filter(Boolean)) {
      const [index, verdict] = line.split(' ')
      const r = page.requests[index]
      verdicts.set(`${r.method ?? 'GET'} ${href(r.url)}`, verdict)
    }
  }
  const { targetId } = await browser.send('Target.createTarget', { url: 'about:blank' })
  const { sessionId } = await browser.send('Target.attachToTarget', { targetId, flatten: true })
  const prepare = async session => {
    const send = (method, params) => browser.send(method, params, session).catch(() => {})
    if (mode === 'on') await send('Fetch.enable', { patterns: [{ urlPattern: '*' }] })
    await send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true })
    await send('Runtime.runIfWaitingForDebugger')
  }
  const handle = (method, p, session) => {
    if (method === 'Target.attachedToTarget') {
      sessions.set(p.sessionId, handle)
      prepare(p.sessionId)
    } else if (method === 'Fetch.requestPaused') {
      const verdict = verdicts.get(`${p.request.method} ${href(p.request.url)}`)
      const send = (method, more = {}) => browser.send(method, { requestId: p.requestId, ...more }, session).catch(() => {})
      if (verdict === 'block') send('Fetch.failRequest', { errorReason: 'BlockedByClient' })
      else if (verdict?.startsWith('replace')) send('Fetch.fulfillRequest', { responseCode: 200, body: verdict.includes(':image/') ? PIXEL : '', responseHeaders: [
        // Without this a page sees a replaced fetch to another site as an error.
        { name: 'Access-Control-Allow-Origin', value: '*' }, { name: 'Content-Type', value: verdict.split(':')[1] },
      ] })
      else if (verdict?.startsWith('rewrite')) send('Fetch.continueRequest', { url: verdict.slice(8) })
      else send('Fetch.continueRequest')
    }
  }
  sessions.set(sessionId, handle)
  await prepare(sessionId)
  const start = Date.now()
  await browser.send('Page.navigate', { url: page.top }, sessionId)
  let result
  do {
    await pause(100)
    result = await fetch(`${process.env.CORPUS_CONTROL}/result/${id}`).then(r => r.json())
  } while (!result.done && Date.now() - start < 30000)
  writeFileSync(path.join(out, id + '.json'), JSON.stringify(result))
  const count = {}
  for (const o of result.outcomes) count[o] = (count[o] ?? 0) + 1
  console.log(id, result.done ? '' : 'NOT DONE', JSON.stringify(count), `${Date.now() - start} ms`, result.other.length)
  await browser.send('Target.closeTarget', { targetId })
}
await browser.stop()
