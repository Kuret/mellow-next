function findInPage(view) {
  // FinderParent launches an asynchronous frame search. Calling findAgain
  // before the count arrives can reset the selection or cancel that count.
  // Keep the latest text and run its Return/Shift+Return steps in order.
  let finder = null;
  let query = "";
  let running = null;
  let timer = null;
  const pending = [];

  function finish() {
    clearTimeout(timer);
    timer = null;
    running = null;
    pump();
  }

  function pump() {
    if (running || !pending.length || closed || !finder) return;
    const job = (running = pending.shift());
    // A discarded subframe can leave the finder without a count.
    // Never let a missing reply strand later searches.
    timer = setTimeout(() => {
      if (running === job) finish();
    }, 2000);
    if (job.next) finder.findAgain(job.text, !job.forward, false, false);
    else {
      finder.onFindbarOpen();
      finder.fastFind(job.text, false, false);
    }
  }

  const listener = {
    onCurrentSelection() {},
    onHighlightFinished() {},
    onFindResult({ searchString }) {
      if (running?.text !== searchString || closed) return;
      running.found = true;
      if (query === searchString) view.wake();
    },
    onMatchesCountResult({ searchString, current, total, limit }) {
      if (!running?.found || running.text !== searchString || closed) return;
      if (searchString === query && !running.superseded) {
        const count = total < 0 ? limit : total;
        emit({
          Matches: {
            index: Math.max(current || 0, 0),
            total: Math.max(count || 0, 0),
          },
        });
        view.wake();
      }
      finish();
    },
  };

  function reset() {
    pending.length = 0;
    query = "";
    if (!finder) return;
    finder.removeResultListener(listener);
    finder = null;
    finish();
  }

  function submit({ text, next, forward }) {
    if (finder && finder !== browser.finder) reset();
    if (!text) {
      const current = finder;
      reset();
      current?.removeSelection(false);
      current?.onFindbarClose();
      browser.focus();
      return;
    }
    if (!finder) {
      finder = browser.finder;
      finder.addResultListener(listener);
    }
    if (!next || text !== query) {
      if (running) running.superseded = true;
      pending.length = 0;
      query = text;
      next = false;
    }
    if (pending.length < 128) pending.push({ text, next, forward });
    pump();
  }

  submit.reset = reset;
  return submit;
}

// Firefox loads site icons with the document's security policy. Use only a
// raster image already resolved by that pipeline. Never fetch a remote icon
// or load page-supplied SVG into browser chrome.
function siteIcon() {
  let lastUri = "";
  let lastUrl = "";
  return (url) => {
    const uri = browser.mIconURL;
    if (
      !uri ||
      (uri === lastUri && url === lastUrl) ||
      uri.length > 262144 ||
      !/^data:image\/(png|x-icon|vnd\.microsoft\.icon|gif|webp|jpeg);base64,/i.test(
        uri,
      )
    )
      return;
    lastUri = uri;
    lastUrl = url;
    const icon = new Image();
    icon.onload = () => {
      if (
        closed ||
        url !== browser.currentURI?.spec ||
        uri !== browser.mIconURL
      )
        return;
      const canvas = document.createElementNS(
        "http://www.w3.org/1999/xhtml",
        "canvas",
      );
      const side = 24;
      canvas.width = canvas.height = side;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(icon, 0, 0, side, side);
      const bytes = ctx.getImageData(0, 0, side, side).data;
      for (let pos = 0; pos < bytes.length; pos += 4) {
        const r = bytes[pos];
        bytes[pos] = bytes[pos + 2];
        bytes[pos + 2] = r;
      }
      emit({
        Icon: { url, width: side, height: side, bgra: Array.from(bytes) },
      });
    };
    icon.src = uri;
  };
}
