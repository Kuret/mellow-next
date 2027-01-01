// These frames inherit their parent’s origin and have no response headers.
if (window !== top && /^about:(blank|srcdoc)([?#]|$)/.test(location.href))
  browser.runtime.sendMessage({ inherited: true }).catch(() => {});
