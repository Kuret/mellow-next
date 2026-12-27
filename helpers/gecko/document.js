function findInPage(view) {
  let query = "";
  const listener = {
    onCurrentSelection() {},
    onHighlightFinished() {},
    onFindResult({ searchString }) {
      if (searchString !== query || !query) return;
      // FinderParent.doFind has already queued the highlight and count.
      // A second count races the next step and can report the previous index.
      view.wake();
    },
    onMatchesCountResult({ searchString, current, total, limit }) {
      if (searchString !== query || !query) return;
      const count = total < 0 ? limit : total;
      emit({
        Matches: {
          index: Math.max(current || 0, 0),
          total: Math.max(count || 0, 0),
        },
      });
      view.wake();
    },
  };
  return ({ text, next, forward }) => {
    const finder = browser.finder;
    finder.addResultListener(listener);
    const again = next && text === query;
    query = text;
    if (!query) {
      finder.removeSelection(false);
      finder.onFindbarClose();
      finder.removeResultListener(listener);
      browser.focus();
    } else if (again) finder.findAgain(query, !forward, false, false);
    else {
      finder.onFindbarOpen();
      finder.fastFind(query, false, false);
    }
  };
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
