// Shared by every fixture page. The server fills in the values with an @.
const here = '@here', ads = '@ads', far = '@far', home = '@home'
const pause = ms => new Promise(done => setTimeout(done, ms))
const note = (part, value) =>
  fetch(here + 'note?' + new URLSearchParams({ part, value }), { cache: 'no-store' }).catch(() => {})
// Create elements from a script, so no speculative loader asks twice.
const load = (tag, set, parent = document.documentElement) => new Promise(done => {
  const element = document.createElement(tag)
  element.onload = () => done('loaded')
  element.onerror = () => done('blocked')
  Object.assign(element, set)
  parent.append(element)
})
const script = src => load('script', { src })
const get = url => fetch(url, { cache: 'no-store' })
  .then(r => r.ok ? 'loaded' : 'status ' + r.status, () => 'blocked')
// Rules can hide an element a moment after it appears.
const shown = async element => {
  for (let i = 0; i < 30; i++) {
    if (getComputedStyle(element).display === 'none') return 'hidden'
    await pause(50)
  }
  return 'visible'
}
// `early` was read by the first script of the page.
const order = async (name, early) => {
  if (early) return 'first'
  for (let i = 0; i < 15; i++) {
    if (window[name]) return 'late'
    await pause(50)
  }
  return 'never'
}
// Settle `check` as blocked only some time after its allowed twin has loaded.
// A fixed time is too short on a busy machine, and some engines fire no event
// for what they block.
const beside = (twin, check) =>
  Promise.race([check, twin.then(() => pause(1000)).then(() => 'blocked')])
// A frame fires load for an error page too, so wait for its message.
const frame = src => new Promise(done => {
  const element = document.createElement('iframe')
  addEventListener('message', e => { if (e.source === element.contentWindow) done('loaded') })
  element.src = src
  document.documentElement.append(element)
})
// A few parts at a time. Each has its own time limit from its own start.
const run = async parts => {
  const queue = Object.entries(parts)
  await Promise.all(Array.from({ length: 5 }, async () => {
    for (let next; (next = queue.shift());) {
      const [part, check] = next
      let value
      try {
        value = await Promise.race([check(), pause(15000).then(() => 'timeout')])
      } catch (error) {
        value = 'error ' + error.name
      }
      await note(part, value)
    }
  }))
}
// The title only helps a person. Tests read the server's record.
const finish = async () => {
  for (let i = 0; i < 600; i++) {
    const state = await fetch(here + 'state', { cache: 'no-store' }).then(r => r.json())
    if (state.complete) {
      document.title = 'done ' + Object.entries(state.notes).map(n => n.join('=')).join(' ')
      return
    }
    await pause(50)
  }
  document.title = 'incomplete'
}
