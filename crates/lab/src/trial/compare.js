"use strict";
const byId = (id) => document.getElementById(id);
const gecko = / Gecko\//.test(navigator.userAgent);
document.body.classList.toggle("gecko", gecko);
let picks = 0;
let selected = null;
const stops = [
  ["lake", "Stillwater Lake", "640 m"],
  ["pass", "Birch Pass", "928 m"],
  ["ridge", "Marble Ridge", "1,412 m"],
];
function show(stop) {
  byId("focus").textContent = stop?.[1] ?? "Pick a stop";
  byId("height").textContent = stop?.[2] ?? "";
}
for (const stop of stops) {
  const button = byId(stop[0]);
  button.addEventListener("pointerenter", () => show(stop));
  button.addEventListener("pointerleave", () => show(selected));
  button.addEventListener("click", () => {
    selected = stop;
    picks++;
    byId("count").textContent = picks === 1 ? "1 pick" : picks + " picks";
    for (const [id] of stops)
      byId(id).setAttribute("aria-pressed", String(stop[0] === id));
    show(stop);
  });
}
byId("daylight").addEventListener("input", (event) => {
  const value = Number(event.target.value);
  document.body.style.setProperty("--light", String(value / 100));
  byId("percent").textContent = value + "%";
});
const trail = byId("trail");
function distance() {
  const total = trail.scrollHeight - trail.clientHeight;
  const percent = total > 0 ? Math.round((trail.scrollTop / total) * 100) : 0;
  byId("distance").textContent = percent + "%";
  const rect = trail.getBoundingClientRect();
  const center = rect.top + rect.height / 2;
  const nearest = Array.from(trail.children).find((stop) => {
    const row = stop.getBoundingClientRect();
    return row.top <= center && center < row.bottom;
  });
  const previous = trail.querySelector("[aria-current]");
  if (previous !== nearest) {
    previous?.removeAttribute("aria-current");
    nearest?.setAttribute("aria-current", "location");
  }
}
trail.addEventListener("scroll", distance);
function measure() {
  byId("viewport").textContent =
    Math.round(window.innerWidth) + " × " + Math.round(window.innerHeight) + " CSS px";
  distance();
}
measure();
window.addEventListener("resize", measure);
const detour = byId("detour");
detour.textContent = gecko ? "Take the ferry" : "Cross the bridge";
detour.addEventListener("click", () => {
  byId("choice").textContent = gecko ? "Ferry selected" : "Bridge selected";
});
