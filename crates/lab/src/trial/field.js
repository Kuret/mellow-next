"use strict";

const markerName = "__Secure-mellow-field";
const key = "mellow.field.marker";
const workerScope = "/storage-check/";
const cacheEntry = "/storage-check/marker";
const probes = [
  ["cookie", "Cookie", value => {
    if (value !== undefined) {
      document.cookie = markerName + "=" + value + "; Secure; SameSite=Strict; Path=/field-check; Max-Age=" + (value ? 43200 : 0);
    }
    return document.cookie.split(/;\s*/)
      .find(pair => pair.startsWith(markerName + "="))?.slice(markerName.length + 1);
  }],
  ["storage", "Local storage", value => {
    if (value) localStorage.setItem(key, value);
    if (value === "") localStorage.removeItem(key);
    return localStorage.getItem(key);
  }],
  ["database", "IndexedDB", database],
  ["cache", "Cache storage", cache],
  ["worker", "Service worker", worker],
];

function database(value) {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(key, 1);
    let absent = false;
    open.onupgradeneeded = () => {
      // Inspecting a fresh profile must not create persistent data.
      if (value) open.result.createObjectStore("test");
      else {
        absent = true;
        open.transaction.abort();
      }
    };
    open.onblocked = () => reject(new Error());
    open.onerror = () => absent ? resolve() : reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      try {
        const tx = db.transaction("test", value === undefined ? "readonly" : "readwrite");
        const store = tx.objectStore("test");
        if (value) store.put(value, key);
        if (value === "") store.delete(key);
        const read = store.get(key);
        tx.oncomplete = () => resolve(read.result);
        tx.onabort = () => reject(tx.error);
      } catch (error) {
        reject(error);
      } finally {
        db.close();
      }
    };
  });
}

async function cache(value) {
  if (value) await (await caches.open(key)).put(cacheEntry, new Response(value));
  if (value === "") await caches.delete(key);
  const item = await caches.match(cacheEntry, {cacheName: key});
  return item?.text();
}

// The worker has no fetch handler. Its narrow scope contains no pages.
// Use a fixed URL so the test code never appears in a request for the script.
async function worker(value) {
  const workers = navigator.serviceWorker;
  const scope = new URL(workerScope, location.href).href;
  if (value) await workers.register(workerScope + "worker.js");
  const registration = await workers.getRegistration(scope);
  if (!registration || registration.scope !== scope) return false;
  if (value === "") {
    await registration.unregister();
    return (await workers.getRegistration(scope))?.scope === scope;
  }
  return true;
}

let revision = 0;
async function inspect(value) {
  const request = ++revision;
  async function report([id, title, probe]) {
    const element = document.getElementById(id);
    try {
      const result = await probe(value);
      if (revision !== request) return;
      const isWorker = id === "worker";
      const found = isWorker ? result === true : typeof result === "string" && /^[A-F0-9]{6}$/.test(result);
      const detail = isWorker ? " registered" : " · " + result;
      element.textContent = title + (found ? detail : " missing");
      element.dataset.state = found ? "live" : "waiting";
    } catch {
      if (revision !== request) return;
      element.textContent = title + " unavailable";
      element.dataset.state = "offline";
    }
  }
  // The storage event in sibling tabs should follow all committed writes.
  const finalProbe = probes.find(([id]) => id === "storage");
  await Promise.all(probes.filter(probe => probe !== finalProbe).map(report));
  if (revision === request) await report(finalProbe);
}

const save = document.getElementById("save");
const clear = document.getElementById("clear");
const refresh = () => save.disabled ? undefined : inspect();
async function update(write) {
  if (save.disabled) return;
  const value = write ? Array.from(crypto.getRandomValues(new Uint8Array(3)),
    byte => byte.toString(16).padStart(2, "0")).join("").toUpperCase() : "";
  save.disabled = clear.disabled = true;
  try {
    await inspect(value);
  } finally {
    save.disabled = clear.disabled = false;
  }
}
save.onclick = () => update(true);
clear.onclick = () => update(false);
window.addEventListener("focus", refresh);
window.addEventListener("storage", refresh);
window.addEventListener("pageshow", refresh);
document.addEventListener("visibilitychange", refresh);
refresh();

// A local live track exercises the engine's actual video controls, including
// full screen, without a media server, codecs, camera or microphone access.
function sample() {
  const video = document.querySelector("video");
  const unavailable = () => {
    video.hidden = true;
    document.getElementById("unavailable").hidden = false;
  };
  const canvas = document.createElement("canvas");
  canvas.width = 960;
  canvas.height = 540;
  const g = canvas.getContext("2d");
  if (!g || !canvas.captureStream) return unavailable();
  const sky = g.createLinearGradient(0, 0, 0, 540);
  for (const [at, color] of [[0, "#0b1032"], [.45, "#555d9f"], [.64, "#f7baa3"], [.65, "#705785"], [1, "#0b1737"]]) {
    sky.addColorStop(at, color);
  }
  function dot(x, y, radius) {
    g.beginPath();
    g.arc(x, y, radius, 0, Math.PI * 2);
    g.fill();
  }
  function frame() {
    const t = video.currentTime;
    g.fillStyle = sky;
    g.fillRect(0, 0, 960, 540);
    g.fillStyle = "#faf4dc";
    for (let i = 0; i < 160; i++) {
      const wind = (i % 5 + 2) * t;
      dot((i * 197 + wind) % 960, (i * i * 7) % 239, 0.6 + i % 4 * .25);
    }
    const moon = 650 + Math.sin(t / 18) * 148;
    dot(moon, 152 + Math.cos(t / 9) * 25, 45);
    for (let i = 0; i < 3; i++) {
      g.fillStyle = ["#4c436b", "#2c3058", "#101c38"][i];
      g.beginPath();
      g.moveTo(0, 355);
      for (let x = 0; x <= 960; x += 16) {
        const above = Math.abs(x - 535) * .19;
        const y = 287 + i * 28 - above + 26 * Math.cos(x * .022 + i * 3) + 10 * Math.sin(x * .082 + i);
        g.lineTo(x, Math.min(353, y));
      }
      g.lineTo(960, 355);
      g.fill();
    }
    for (let n = 0; n < 82; n++) {
      g.fillStyle = n % 3 ? "#ebc6bc77" : "#ffd8b180";
      const dx = Math.sin(n * 481.3 + t * 1.6) * (22 + n);
      g.fillRect(moon + dx, 357 + n * 2.2, 8 + n * .47, 1 + n % 2);
    }
    g.fillStyle = "#fffcf3";
    g.font = "500 32px monospace";
    g.fillText(String(Math.floor(t)) + " s", 36, 57);
  }
  let timer;
  function refresh() {
    clearInterval(timer);
    if (!video.paused && (!document.hidden || document.fullscreenElement === video)) {
      timer = setInterval(frame, 1000 / 20);
    }
  }
  video.onplay = video.onpause = refresh;
  document.addEventListener("visibilitychange", refresh);
  video.onerror = unavailable;
  try {
    video.srcObject = canvas.captureStream(20);
    frame();
  } catch { unavailable(); }
}

sample();
// A fixed, low-level PCM signal needs no network access or permission to
// capture media. Use ordinary audio elements to exercise native playback.
function tone(hz) {
  const rate = 16000, frames = 20 * rate;
  const bytes = new DataView(new ArrayBuffer(44));
  const tag = (offset, text) => {
    for (let i = 0; i < text.length; i++) bytes.setUint8(offset + i, text.charCodeAt(i));
  };
  tag(0, "RIFF");
  bytes.setUint32(4, 36 + 2 * frames, true);
  tag(8, "WAVEfmt ");
  bytes.setUint32(16, 16, true);
  bytes.setUint16(20, 1, true);
  bytes.setUint16(22, 1, true);
  bytes.setUint32(24, rate, true);
  bytes.setUint32(28, 2 * rate, true);
  bytes.setUint16(32, 2, true);
  bytes.setUint16(34, 16, true);
  tag(36, "data");
  bytes.setUint32(40, 2 * frames, true);
  // Both frequencies repeat in exactly one second. Only the first and
  // last 50 ms need a fade to avoid clicks at the ends.
  const body = new DataView(new ArrayBuffer(2 * rate));
  for (let i = 0; i < rate; i++) {
    body.setInt16(2 * i, 1024 * Math.sin(2 * Math.PI * hz * i / rate), true);
  }
  const start = new DataView(body.buffer.slice(0));
  const end = new DataView(body.buffer.slice(0));
  const fade = rate / 20;
  for (let i = 0; i < fade; i++) {
    const j = rate - 1 - i;
    start.setInt16(2 * i, body.getInt16(2 * i, true) * i / fade, true);
    end.setInt16(2 * j, body.getInt16(2 * j, true) * i / fade, true);
  }
  return new Blob([bytes, start, ...Array(18).fill(body), end], {type: "audio/wav"});
}

const low = document.getElementById("low");
const high = document.getElementById("high");
function prepareTones() {
  const failed = () => {
    document.getElementById("tone-info").textContent = "This engine couldn’t play the test tones.";
  };
  for (const [player, other, hz] of [[low, high, 400], [high, low, 1000]]) {
    player.onplay = () => other.pause();
    player.onerror = failed;
    try {
      player.src = URL.createObjectURL(tone(hz));
    } catch { failed(); }
  }
}

prepareTones();
window.addEventListener("pagehide", () => {
  low.pause();
  high.pause();
});
