"use strict";

// Load after the real Field checks script in the disposable test origin.
// Show success only when every store agrees. The driver also compares the
// actual cookie on later visits so two signed-in profiles can't be swapped.
window.addEventListener("pageshow", () => setTimeout(async () => {
  // A no-cors fetch succeeds even with an opaque response. The server
  // also checks which TLS handshakes were followed by an HTTP request.
  const probes = /* CHECK_TLS */[];
  if (probes.length) {
    const results = await Promise.all(probes.map(url =>
      fetch(url, {mode: "no-cors", credentials: "include", cache: "no-store"})
        .then(() => true, () => false)
    ));
    if (results.join() !== "true,false,false") {
      document.title = "TLS " + results.join();
      document.body.style.background = "red";
      return;
    }
  }
  const write = location.search === "?save";
  const values = () => ["cookie", "storage", "database", "cache", "worker"].map(id =>
    document.getElementById(id));
  const missing = () => values().every(el => el.dataset.state === "waiting");
  const present = () => {
    const all = values();
    return all.every(el => el.dataset.state === "live") &&
      new Set(all.slice(0, -1).map(el => el.textContent.split(" · ")[1])).size === 1;
  };
  await inspect();
  const fresh = missing();
  if (write && fresh) await save.onclick();
  if (!write && missing()) document.body.style.background = "#EMPTY";
  else if (present() && (!write || fresh)) {
    document.body.style.background = write ? "#WRITTEN" : "#MATCH";
  } else {
    document.title = values().map(el => el.textContent).join(" / ");
    document.body.style.background = "red";
  }
}, 0));
