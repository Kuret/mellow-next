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
const run = async parts => {
  await Promise.all(Object.entries(parts).map(async ([part, check]) => {
    let value
    try {
      value = await Promise.race([check(), pause(8000).then(() => 'timeout')])
    } catch (error) {
      value = 'error ' + error.name
    }
    await note(part, value)
  }))
}
// The title only helps a person. Tests read the server's record.
const finish = async () => {
  for (let i = 0; i < 200; i++) {
    const state = await fetch(here + 'state', { cache: 'no-store' }).then(r => r.json())
    if (state.complete) {
      document.title = 'done ' + Object.entries(state.notes).map(n => n.join('=')).join(' ')
      return
    }
    await pause(50)
  }
  document.title = 'incomplete'
}
