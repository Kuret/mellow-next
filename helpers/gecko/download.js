// Firefox keeps the original response, cookies and network policy. A
// download never makes a second HTTP request or sees the user's file path.
async function installDownloads(owners) {
  const transfers = new Map();
  // ProfD may be persistent. All temporary files must share the host's
  // disposable root, even when the profile lives on a different volume.
  const directory = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile);
  directory.initWithPath(Services.env.get("MELLOW_HOST_HOME"));
  Services.env.set("MELLOW_HOST_HOME", "");
  if (manager) directory.append("transfers");
  if (!directory.isDirectory()) throw new Error("Missing transfer directory.");
  Services.prefs.setIntPref("browser.download.folderList", 2);
  Services.prefs.setStringPref("browser.download.dir", directory.path);
  function launch(launcher) {
    try {
      const context = BrowsingContext.get(launcher.browsingContextId);
      const owner =
        context &&
        context.top === context &&
        owners.get(context.embedderElement);
      if (owner?.files?.launch(launcher)) return;
    } catch (error) {
      logFailure(error);
    }
    launcher.cancel(Cr.NS_BINDING_ABORTED);
  }
  const factory = {
    QueryInterface: ChromeUtils.generateQI(["nsIFactory"]),
    createInstance(iid) {
      return {
        QueryInterface: ChromeUtils.generateQI(["nsIHelperAppLauncherDialog"]),
        show: launch,
        promptForSaveToFileAsync: launch,
      }.QueryInterface(iid);
    },
  };
  Components.manager
    .QueryInterface(Ci.nsIComponentRegistrar)
    .registerFactory(
      Components.ID("{3151a8da-610c-46c9-bc4c-f3a1fec241eb}"),
      "Mellow local file prompt",
      "@mozilla.org/helperapplauncherdialog;1",
      factory,
    );
  if (manager) {
    const { Downloads } = ChromeUtils.importESModule(
      "resource://gre/modules/Downloads.sys.mjs",
    );
    const list = await Downloads.getList(Downloads.ALL);
    function changed(item) {
      const path = item.target.path;
      const owner = transfers.get(path);
      if (owner) owner(item);
      if (item.stopped && (item.error || item.succeeded || item.canceled)) {
        list.remove(item).catch(logFailure);
      }
    }
    await list.addView({
      onDownloadAdded: changed,
      onDownloadChanged: changed,
    });
  }
  return { directory, transfers };
}

function downloadController({ directory, transfers }) {
  const limit = 512 * 1024 * 1024;
  let next = 0;
  let pending = null;
  let frozen = false;
  function cancel(reason) {
    const item = pending;
    if (!item) return;
    pending = null;
    transfers.delete(item.file.path);
    if (!item.accepted) {
      try {
        item.channel.cancel(Cr.NS_BINDING_ABORTED);
      } finally {
        item.channel.resume();
      }
    } else if (item.download) {
      item.download
        .cancel()
        .then(() => item.download.removePartialData())
        .catch(logFailure);
    } else {
      try {
        item.channel.cancel(Cr.NS_BINDING_ABORTED);
      } catch {
        /* Already detached. */
      }
    }
    if (reason) emit({ Download: { Failed: { id: item.id, reason } } });
  }

  window.addEventListener("unload", () => cancel(), { once: true });
  function changed(download) {
    const item = pending;
    if (!item || item.file.path !== download.target.path) return;
    item.download = download;
    const received = download.currentBytes;
    if (received > limit || download.totalBytes > limit) {
      cancel("TooLarge");
    } else if (download.succeeded) {
      let size;
      try {
        size = item.file.fileSize;
      } catch {
        cancel("Interrupted");
        return;
      }
      if (size > limit) {
        cancel("TooLarge");
        return;
      }
      pending = null;
      transfers.delete(item.file.path);
      emit({ Download: { Complete: { id: item.id, received: size } } });
    } else if (download.error || download.canceled) {
      cancel("Interrupted");
    } else if (received > item.bytes && Date.now() - item.last >= 150) {
      item.last = Date.now();
      item.bytes = received;
      emit({ Download: { Progress: { id: item.id, received } } });
    }
  }

  return {
    offer(channel) {
      if (pending?.channel === channel) return true;
      if (
        pending ||
        frozen ||
        closed ||
        channel.requestMethod !== "GET" ||
        channel.responseStatus !== 200 ||
        !web(channel.URI.spec) ||
        channel.contentLength > limit ||
        next >= 0xffffffff
      )
        return false;
      const id = ++next;
      const file = directory.clone();
      file.append(attached.id + "-" + id + ".pending");
      const url = channel.URI.spec;
      let name = "";
      try {
        name = channel.contentDispositionFilename;
      } catch {
        /* Use the URL below. */
      }
      if (!name) name = channel.URI.QueryInterface(Ci.nsIURL).fileName;
      const bytes = channel.contentLength >= 0 ? channel.contentLength : null;
      channel.suspend();
      pending = {
        channel,
        file,
        id,
        url,
        last: Date.now(),
        accepted: false,
        bytes: 0,
      };
      emit({
        Download: {
          Offer: {
            id,
            url,
            name: (name || "").slice(0, 240).toWellFormed(),
            bytes,
          },
        },
      });
      return true;
    },
    launch(launcher) {
      const item = pending;
      if (
        !item?.accepted ||
        launcher.source.spec !== item.url ||
        transfers.has(item.file.path)
      )
        return false;
      transfers.set(item.file.path, changed);
      launcher.saveDestinationAvailable(item.file, true);
      return true;
    },
    answer(command) {
      if (!pending) return;
      if (pending.id === command.Cancel) cancel();
      else if (pending.id === command.Accept && !pending.accepted) {
        if (frozen) return cancel("Expired");
        pending.accepted = true;
        pending.last = Date.now();
        pending.channel.resume();
      }
    },
    freeze(value) {
      frozen = value;
      if (frozen && !pending?.accepted) cancel("Expired");
    },
    check() {
      if (pending && Date.now() - pending.last > 90000) cancel("Expired");
    },
  };
}
