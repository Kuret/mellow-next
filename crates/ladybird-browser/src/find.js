// The page never receives the search field. Return bounded runs of text
// from rendered nodes, then select the requested numeric DOM range.
((start, offset, target, end) => {
  const selection = document.getSelection();
  if (start === -1) {
    selection?.removeAllRanges();
    return true;
  }
  if (!document.body) return false;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  const runs = [];
  let budget = 48000, i = -1;
  while (walker.nextNode()) {
    if (++i < start) continue;
    const node = walker.currentNode;
    if (target) {
      if (end > node.length || !selection) return false;
      const range = document.createRange();
      range.setStart(node, offset);
      range.setEnd(node, end);
      const rect = range.getBoundingClientRect();
      if (!rect.width || !rect.height) return false;
      selection.removeAllRanges();
      selection.addRange(range);
      if (rect.top < 0 || rect.bottom > innerHeight || rect.left < 0 || rect.right > innerWidth)
        node.parentElement.scrollIntoView({block: 'center', inline: 'nearest'});
      return true;
    }
    const parent = node.parentElement;
    if (!node.length || !parent || parent.closest('script,style,noscript,input,textarea,select') ||
        !parent.getClientRects().length || getComputedStyle(parent).visibility !== 'visible') continue;
    const from = i === start ? offset : 0;
    // Keep a surrogate pair intact at the IPC boundary.
    let text = node.substringData(from, budget);
    if (/[\uD800-\uDBFF]$/.test(text) && from + text.length < node.length)
      text += node.substringData(from + text.length, 1);
    runs.push([i, from, text]);
    budget -= text.length + 20;
    if (budget <= 0) {
      const after = from + text.length;
      return JSON.stringify([runs, after < node.length ? [i, after] : [i + 1, 0]]);
    }
  }
  return target ? false : JSON.stringify([runs, null]);
})
