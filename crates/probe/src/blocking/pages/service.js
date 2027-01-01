const here = '@here', ads = '@ads'
const note = (part, value) =>
  fetch(here + 'note?' + new URLSearchParams({ part, value }), { cache: 'no-store' })
// Read the body. With two bodies left unread, a service worker in Chromium 158 got no further answers.
const get = url => fetch(url, { cache: 'no-store' }).then(r => r.text()).then(() => 'loaded', () => 'blocked')
self.addEventListener('install', event => event.waitUntil((async () => {
  await note('fetch', await get(ads + 'blocked.json'))
  await note('fetch-control', await get(ads + 'allowed.json'))
  // From the third party to itself. In WebKitGTK a redirect from this site to
  // another one failed even without rules.
  await note('redirect', await get(ads + 'hop-ads-last.json'))
})()))
