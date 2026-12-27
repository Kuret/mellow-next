const devices = ["windows", "android"];
const labels = { live: "Live", offline: "Offline", waiting: "Waiting to join" };
const marker = document.getElementById("marker");
const progress = document.getElementById("progress");
const phone = /android/i.test(navigator.userAgent);
document.body.classList.toggle("phone", phone);

function show(device, state) {
  const badge = document.querySelector("#" + device + " .status");
  badge.dataset.state = state;
  badge.textContent = labels[state] ?? "Unavailable";
}

async function refresh() {
  if (!document.hidden) {
    try {
      const response = await fetch("/status", { cache: "no-store", signal: AbortSignal.timeout(6000) });
      if (!response.ok) throw new Error();
      const status = await response.json();
      devices.forEach(device => show(device, status[device]));
      marker.textContent = status.last?.code ?? "—";
      const live = devices.filter(device => status[device] === "live");
      let text = "Join the test on both devices. Keep Tailscale connected.";
      if (live.length === 2) {
        text = status.last
          ? "Both apps are live. The relay saved edit " + status.sequence + " from " + status.last.from + "."
          : "Both apps are live. Open Stillwater Lake from the steps below.";
      } else if (live.length === 1) {
        text = live[0] === "windows"
          ? "Windows is live. Open Mellow Next on your phone."
          : "Android is live. Open Mellow Next on your PC.";
      } else if (devices.some(device => status[device] === "offline")) {
        text = "Open both apps and check that Tailscale is connected.";
      }
      if (progress.textContent !== text) progress.textContent = text;
    } catch {
      devices.forEach(device => show(device, "unknown"));
      marker.textContent = "—";
      progress.textContent = "Cannot reach the relay. Check Tailscale on this device.";
    }
  }
  setTimeout(refresh, 2000);
}
refresh();
