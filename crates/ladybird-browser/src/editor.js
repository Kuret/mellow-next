// Read only the active editor's type and (on a selection gesture) the
// selected text. Never send an entire form or a password to the shell.
(readSelection => {
  let item = document.activeElement;
  while (item?.shadowRoot?.activeElement)
    item = item.shadowRoot.activeElement;
  let editable = Boolean(item?.isContentEditable);
  const control = item?.localName === 'input' || item?.localName === 'textarea';
  if (control)
    editable = !item.disabled && !item.readOnly &&
      /^(text|search|email|tel|url|password|number|textarea|date|time|datetime-local|month|week)$/.test(item.type);
  // A cross-origin editor may contain a draft we can't inspect.
  if (!readSelection)
    return editable || item?.localName === 'iframe' || item?.localName === 'canvas' ||
      document.designMode === 'on';
  if (item?.localName === 'iframe') return '';
  if (control) {
    if (!/^(text|search|tel|url|textarea)$/.test(item.type) ||
        /password|one-time-code|cc-/.test(item.autocomplete)) return '';
    const start = item.selectionStart, end = item.selectionEnd;
    return start < end && end - start <= 12288 ? item.value.slice(start, end) : '';
  }
  const selection = document.getSelection();
  if (!selection || selection.isCollapsed) return '';
  const text = selection.toString();
  return text.length <= 12288 ? text : '';
})
