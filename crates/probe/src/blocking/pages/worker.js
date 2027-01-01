const here = '@here', ads = '@ads'
const note = (part, value) =>
  fetch(here + 'note?' + new URLSearchParams({ part, value }), { cache: 'no-store' })
const get = url => fetch(url, { cache: 'no-store' }).then(() => 'loaded', () => 'blocked')
const load = url => {
  try { importScripts(url); return 'loaded' } catch { return 'blocked' }
}
(async () => {
  await note('fetch', await get(ads + 'blocked.json'))
  await note('fetch-control', await get(ads + 'allowed.json'))
  await note('import', load(ads + 'blocked.js'))
  await note('import-control', load(ads + 'allowed.js'))
})()
