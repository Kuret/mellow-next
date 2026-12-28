"use strict";

const markerName = "__Secure-mellow-field";
const key = "mellow.field.marker";
const cookie = (value, seconds) => {
  document.cookie = markerName + "=" + value + "; Secure; SameSite=Strict; Path=/field-check; Max-Age=" + seconds;
};

function report(id, title, probe) {
  const element = document.getElementById(id);
  try {
    const value = probe();
    const found = typeof value === "string" && /^[A-F0-9]{6}$/.test(value);
    element.textContent = title + (found ? " · " + value : " missing");
    element.dataset.state = found ? "live" : "waiting";
  } catch {
    element.textContent = title + " unavailable";
    element.dataset.state = "offline";
  }
}

function inspect() {
  report("cookie", "Cookie", () => document.cookie.split(/;\s*/)
    .find(pair => pair.startsWith(markerName + "="))?.slice(markerName.length + 1));
  report("storage", "Local storage", () => localStorage.getItem(key));
}

function update(save) {
  const value = save ? Array.from(crypto.getRandomValues(new Uint8Array(3)),
    byte => byte.toString(16).padStart(2, "0")).join("").toUpperCase() : "";
  try { cookie(value, save ? 43200 : 0); } catch { /* inspect reports denied access */ }
  try {
    if (save) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch { /* storage can be disabled */ }
  inspect();
}

document.getElementById("save").onclick = () => update(true);
document.getElementById("clear").onclick = () => update(false);
window.addEventListener("focus", inspect);
window.addEventListener("storage", inspect);
window.addEventListener("pageshow", inspect);
document.addEventListener("visibilitychange", inspect);
inspect();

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
