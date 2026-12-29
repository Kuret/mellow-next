// The native AppKit comparison has only the built-in trail guide. Scroll
// its list locally without posting a wheel event to the user's desktop.
function guideScroll(doc, x, y, dx, dy) {
  const view = doc.defaultView;
  if (!view || doc.readyState !== "complete") return false;
  const px = (value, size) => Math.min(size - 1, (value / 65535) * size);
  const el = doc.elementFromPoint(px(x, view.innerWidth), px(y, view.innerHeight));
  if (!el) return false;
  const list = el.closest("ol");
  const owner =
    list && list.scrollHeight > list.clientHeight ? list : doc.scrollingElement;
  if (!owner) return false;
  owner.scrollBy({ left: dx, top: dy, behavior: "instant" });
  return true;
}
