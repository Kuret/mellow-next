// Runs in the isolated world. Send only previously unseen selector tokens,
// never text, attribute values, HTML or addresses.
(() => {
  const seen = new Set(),
    classes = [],
    ids = [];
  let timer;
  function flush() {
    timer = null;
    browser.runtime
      .sendMessage({ classes: classes.splice(0, 128), ids: ids.splice(0, 128) })
      .catch(() => {});
    if (classes.length || ids.length) timer = setTimeout(flush, 50);
  }
  function add(list, value) {
    if (!value || value.length > 128 || seen.size >= 4096) return;
    const key = (list === classes ? "." : "#") + value;
    if (seen.has(key)) return;
    seen.add(key);
    list.push(value);
    timer ??= setTimeout(flush, 20);
  }
  function inspect(el) {
    add(ids, el.id);
    for (const name of el.classList) add(classes, name);
  }
  const observer = new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === "attributes") inspect(record.target);
      for (const node of record.addedNodes)
        if (node.nodeType === 1) {
          inspect(node);
          for (const child of node.querySelectorAll("[class],[id]"))
            inspect(child);
        }
    }
    if (seen.size >= 4096) observer.disconnect();
  });
  observer.observe(document, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["class", "id"],
  });
  for (const node of document.querySelectorAll("[class],[id]")) inspect(node);
})();
