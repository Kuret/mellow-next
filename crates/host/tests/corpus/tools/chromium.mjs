// The smallest client for Chromium's DevTools protocol that the reference
// run and the recorder need. Node 22 or later, no packages.
import { spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { existsSync, globSync } from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'

export function findChromium() {
  const given = process.env.CORPUS_CHROMIUM
  if (given) return given
  const found = globSync(path.join(homedir(),
    '.cache/ms-playwright/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell'))
  if (!found.length || !existsSync(found.at(-1))) {
    throw new Error('Set CORPUS_CHROMIUM to a Chromium or headless shell.')
  }
  return found.at(-1)
}

export class Chromium {
  #next = 1
  #waiting = new Map()
  // Called for every event with (method, params, session).
  onEvent = () => {}

  static async start(args = []) {
    const self = new Chromium()
    // A fresh profile on disk. /tmp is in memory on some machines.
    self.home = await mkdtemp('/var/tmp/corpus-chromium-')
    self.process = spawn(findChromium(), [
      '--headless', '--remote-debugging-port=0', `--user-data-dir=${self.home}`,
      '--no-first-run', '--disable-gpu', '--site-per-process', '--mute-audio', ...args, 'about:blank',
    ], { stdio: ['ignore', 'ignore', 'pipe'] })
    const address = await new Promise((done, fail) => {
      let text = ''
      self.process.stderr.on('data', data => {
        text += data
        const match = text.match(/DevTools listening on (\S+)/)
        if (match) done(match[1])
      })
      self.process.on('exit', () => fail(new Error('Chromium stopped: ' + text)))
    })
    self.socket = new WebSocket(address)
    await new Promise((done, fail) => { self.socket.onopen = done; self.socket.onerror = fail })
    self.socket.onmessage = ({ data }) => {
      const message = JSON.parse(data)
      if (!message.id) return self.onEvent(message.method, message.params, message.sessionId)
      const { done, fail, method } = self.#waiting.get(message.id)
      self.#waiting.delete(message.id)
      if (message.error) fail(new Error(`${method}: ${message.error.message}`))
      else done(message.result)
    }
    return self
  }

  send(method, params = {}, sessionId) {
    const id = this.#next++
    return new Promise((done, fail) => {
      this.#waiting.set(id, { done, fail, method })
      this.socket.send(JSON.stringify({ id, method, params, sessionId }))
    })
  }

  async stop() {
    const ended = new Promise(done => this.process.on('exit', done))
    this.process.kill()
    await ended
    await rm(this.home, { recursive: true, force: true, maxRetries: 5 })
  }
}
