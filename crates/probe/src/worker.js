// The per-case scope is deliberately empty. This worker never takes control of
// the test page and never handles requests from any other page.
self.addEventListener("install", event => {
  event.waitUntil(checkRequests())
})

async function checkRequests() {
  const local = path => fetch(path, { cache: "no-store" })
  const control = await local("/worker-control/@id")
  if (!control.ok) throw new Error("Missing control response")
  await Promise.allSettled([
    local("/ads/@id/worker-direct"),
    local("/worker-via/@id")
  ])
  await local("/audit/@id/worker-done")
}
