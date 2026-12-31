// Treat the result as an untrusted hint. Mellow supplies the coordinates.
((x, y) => {
  let item = document.elementFromPoint(x, y);
  while (item?.shadowRoot?.elementFromPoint) {
    const child = item.shadowRoot.elementFromPoint(x, y);
    if (!child || child === item) break;
    item = child;
  }
  if (!item) return '';
  const link = item.closest('a[href],area[href]');
  const editable = item.isContentEditable || (
    item.matches('input:not(:disabled),textarea:not(:disabled)') && !item.readOnly
  );
  const url = link?.href;
  const target = link?.target || document.querySelector('base[target]')?.target;
  return JSON.stringify({
    url: typeof url === 'string' && url.length <= 8192 && !link.hasAttribute('download') ? url : '',
    blank: target?.toLowerCase() === '_blank',
    cursor: getComputedStyle(item).cursor,
    editable
  });
})
