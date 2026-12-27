// Only the registered browsing contexts belong to a page.
// Parent-process checks also cover server redirects and navigations a
// content event listener cannot see.
function enforcePolicy(owners) {
  const policy = Ci.nsIContentPolicy;
  function owner(info) {
    const top = info?.browsingContext?.top;
    const host = top?.embedderElement;
    if (host && host.browsingContext === top) return owners.get(host);
    return null;
  }
  function refuse(info) {
    owner(info)?.emit("Refused");
  }
  function page(info) {
    const kind = info.externalContentPolicyType;
    return (
      kind === policy.TYPE_DOCUMENT ||
      kind === policy.TYPE_SUBDOCUMENT ||
      kind === policy.TYPE_OBJECT
    );
  }
  function allowed(uri, info) {
    const kind = info.externalContentPolicyType;
    if (kind === policy.TYPE_SAVEAS_DOWNLOAD) return false;
    if (!page(info)) return true;
    const ctx = info.browsingContext;
    if (web(uri.spec)) {
      return !ctx || !!owner(info);
    }
    // Keep internal startup, extension and network error pages out of
    // the embedded web view. Firefox still needs them in its own chrome.
    const view = owner(info);
    if (!view) return true;
    if (kind === policy.TYPE_SUBDOCUMENT && view.protection.frame(uri.spec))
      return true;
    if (kind !== policy.TYPE_DOCUMENT && ["data", "blob"].includes(uri.scheme))
      return true;
    return (
      uri.scheme === "about" &&
      /^(blank|srcdoc|neterror|certerror|blocked)([?#]|$)/.test(
        uri.pathQueryRef,
      )
    );
  }

  const reject = (channel) => {
    refuse(channel.loadInfo);
    channel.cancel(Cr.NS_BINDING_ABORTED);
  };
  const handler = {
    QueryInterface: ChromeUtils.generateQI([
      "nsIContentPolicy",
      "nsIChannelEventSink",
      "nsIObserver",
      "nsIFactory",
    ]),
    createInstance(iid) {
      return this.QueryInterface(iid);
    },
    shouldLoad(uri, info) {
      if (allowed(uri, info)) return policy.ACCEPT;
      refuse(info);
      return policy.REJECT_POLICY;
    },
    shouldProcess() {
      return policy.ACCEPT;
    },
    asyncOnChannelRedirect(_old, next, _flags, done) {
      if (!allowed(next.URI, next.loadInfo)) {
        refuse(next.loadInfo);
        done.onRedirectVerifyCallback(Cr.NS_BINDING_ABORTED);
        return;
      }
      done.onRedirectVerifyCallback(Cr.NS_OK);
    },
    observe(request, topic) {
      const channel = request.QueryInterface(Ci.nsIHttpChannel);
      const info = channel.loadInfo;
      if (topic === "http-on-modify-request") {
        if (!allowed(channel.URI, info)) reject(channel);
        return;
      }
      if (!page(info)) return;
      if (channel.responseStatus >= 300 && channel.responseStatus < 400) {
        try {
          const redirect = Services.io.newURI(
            channel.getResponseHeader("Location"),
            null,
            channel.URI,
          );
          if (!allowed(redirect, info)) reject(channel);
        } catch {
          /* No redirect location, e.g. a 304. */
        }
        return;
      }
      let attachment = false;
      try {
        attachment =
          channel.contentDisposition === Ci.nsIChannel.DISPOSITION_ATTACHMENT;
      } catch {
        /* No Content-Disposition. */
      }
      const mime = channel.contentType;
      const display =
        /^(?:text\/|image\/|audio\/|video\/|application\/(?:[a-z0-9._-]+\+xml|xml|json|javascript|pdf)$)/i;
      if (
        attachment ||
        (!display.test(mime) &&
          channel.responseStatus !== 204 &&
          channel.responseStatus !== 205)
      ) {
        if (info.externalContentPolicyType === policy.TYPE_DOCUMENT) {
          try {
            if (owner(info)?.files?.offer(channel)) return;
          } catch (error) {
            logFailure(error);
          }
        }
        reject(channel);
      }
    },
  };
  const id = "@mellownext.local/web-policy;1";
  Components.manager
    .QueryInterface(Ci.nsIComponentRegistrar)
    .registerFactory(
      Components.ID("{63b558db-8f81-47ac-900f-3b4e542b02ae}"),
      "Mellow Navigation",
      id,
      handler,
    );
  for (const category of ["content-policy", "net-channel-event-sinks"]) {
    Services.catMan.addCategoryEntry(category, id, id, false, true);
  }
  for (const topic of [
    "http-on-modify-request",
    "http-on-examine-response",
    "http-on-examine-cached-response",
    "http-on-examine-merged-response",
  ]) {
    Services.obs.addObserver(handler, topic);
  }
}

function guardTabs(protection) {
  gBrowser.tabContainer.addEventListener("TabOpen", (event) => {
    const tab = event.target;
    if (tab.linkedBrowser === browser || protection.creating) return;
    tab.linkedBrowser?.stop();
    queueMicrotask(() => {
      if (tab.isConnected)
        gBrowser.removeTab(tab, { animate: false, skipPermitUnload: true });
      emit("Refused");
    });
  });
}
