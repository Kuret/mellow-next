"use strict";

// Load after the real Field checks script in the disposable test origin.
// Show success only when every store agrees. The driver also compares the
// actual cookie on later visits so two signed-in profiles can't be swapped.
window.addEventListener("pageshow", () => setTimeout(async () => {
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
