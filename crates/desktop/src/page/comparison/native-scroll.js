// Match the scroll region chosen by mellowTarget without posting a wheel
// event to the user's desktop. Only the target view receives this input.
function nativeScroll(doc, x, y, dx, dy) {
  const view = doc.defaultView;
  if (!view || view.top !== view || doc.readyState !== "complete") return false;
  const viewport = view.visualViewport;
  const left = viewport?.offsetLeft || 0;
  const top = viewport?.offsetTop || 0;
  const unpinched = viewport?.scale === 1 && !left && !top;
  const px = (value, visible, full) => {
    const size = unpinched && full > visible + 1 ? full : visible || full;
    return Math.min(size - 0.5, (value / 65535) * size);
  };
  const leaf = doc.elementFromPoint(
    left + px(x, viewport?.width, view.innerWidth),
    top + px(y, viewport?.height, view.innerHeight),
  );
  const root = doc.scrollingElement || doc.documentElement;
  if (!leaf || !root) return false;
  const across = Math.abs(dx) > Math.abs(dy);
  let owner = root;
  for (let el = leaf; el && el !== root; el = el.parentElement) {
    const span = across
      ? el.scrollWidth - el.clientWidth
      : el.scrollHeight - el.clientHeight;
    if (span <= 0) continue;
    const style = view.getComputedStyle(el);
    const overflow = across ? style.overflowX : style.overflowY;
    if (/^(auto|scroll|overlay)$/.test(overflow)) {
      owner = el;
      break;
    }
  }
  owner.scrollBy({ left: dx, top: dy, behavior: "instant" });
  return true;
}
