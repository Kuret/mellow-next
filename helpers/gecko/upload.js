// FilePickerParent asks for nsIFile entries in the chrome process. Keep
// its native IPC, file access checks and DOM File construction. No web
// input, filename hint or accept filter supplies a filesystem path.
function installFilePicker(owners) {
  const picker = Ci.nsIFilePicker;
  const factory = {
    QueryInterface: ChromeUtils.generateQI(["nsIFactory"]),
    createInstance(iid) {
      return {
        QueryInterface: ChromeUtils.generateQI(["nsIFilePicker"]),
        init(context, _title, mode) {
          this.context = context;
          this.document = context?.currentWindowGlobal;
          this.mode = mode;
        },
        appendFilter() {},
        appendRawFilter() {},
        appendFilters() {},
        filterIndex: 0,
        get file() {
          return this.selection?.[0] ?? null;
        },
        get files() {
          return (this.selection ?? []).values();
        },
        open(callback) {
          const context = this.context;
          const owner = context && owners.get(context.top?.embedderElement);
          const finish = (files) => {
            this.selection = files;
            Services.tm.dispatchToMainThread(() => {
              callback.done(
                files.length ? picker.returnOK : picker.returnCancel,
              );
            });
          };
          try {
            if (
              owner?.uploads &&
              context.isContent &&
              !context.parent &&
              this.document?.isCurrentGlobal &&
              context.currentWindowGlobal === this.document &&
              [picker.modeOpen, picker.modeOpenMultiple].includes(this.mode) &&
              owner.uploads.offer(
                this.document,
                this.mode === picker.modeOpenMultiple,
                finish,
              )
            )
              return;
          } catch (error) {
            logFailure(error);
          }
          owner?.emit("Refused");
          finish([]);
        },
      }.QueryInterface(iid);
    },
  };
  Components.manager
    .QueryInterface(Ci.nsIComponentRegistrar)
    .registerFactory(
      Components.ID("{cdabb10f-37d1-4623-9c75-c31f41204097}"),
      "Mellow file selection",
      "@mozilla.org/filepicker;1",
      factory,
    );
}

function fileChooser(view, directory, edited) {
  let next = 0,
    hidden = false,
    active = null,
    gesture = 0;
  function principal(doc) {
    if (
      closed ||
      hidden ||
      view.active !== browser ||
      !doc?.isCurrentGlobal ||
      browser.browsingContext?.currentWindowGlobal !== doc
    )
      return null;
    const source = doc.documentURI?.spec;
    const identity = doc.documentPrincipal;
    if (
      !web(source) ||
      !identity?.isContentPrincipal ||
      new URL(source).origin !== identity.originNoSuffix ||
      identity.originNoSuffix.length > 300
    )
      return null;
    return identity.originNoSuffix;
  }
  function selected({ id, multiple }, names) {
    if (
      !Array.isArray(names) ||
      !names.length ||
      names.length > (multiple ? 16 : 1)
    )
      return [];
    const root = directory.clone();
    root.append(attached.id + "-" + id + ".upload");
    if (root.isSymlink() || !root.isDirectory()) return [];
    return names.map((name, index) => {
      if (
        typeof name !== "string" ||
        !name ||
        encode.encode(name).length > 200 ||
        name.startsWith(".") ||
        name.endsWith(".") ||
        name.trim() !== name ||
        /[\x00-\x1f\x7f-\x9f\\/:?*"<>|\u061c\u200b\u200e\u200f\u2028-\u202e\u2066-\u2069\ufeff]/u.test(
          name,
        )
      )
        throw new Error("Invalid file name.");
      const file = root.clone();
      file.append(String(index));
      if (file.isSymlink() || !file.isDirectory())
        throw new Error("Invalid file slot.");
      file.append(name);
      if (file.isSymlink() || !file.isFile())
        throw new Error("Unreadable selection.");
      return file;
    });
  }
  function finish(names) {
    if (!active) return;
    const pending = active;
    active = null;
    clearTimeout(pending.timer);
    let files = [];
    try {
      if (
        names?.length &&
        principal(pending.document) === pending.origin &&
        pending.document.documentURI.spec === pending.page &&
        performance.now() < pending.until
      ) {
        files = selected(pending, names);
      }
    } catch (error) {
      logFailure(error);
    }
    emit({
      Upload: { Closed: { id: pending.id, selected: files.length > 0 } },
    });
    if (files.length) edited(pending.document);
    pending.callback(files);
  }
  function cancel() {
    gesture = 0;
    finish([]);
  }
  return {
    input() {
      if (!hidden && !active && view.active === browser)
        gesture = performance.now() + 3000;
    },
    offer(document, multiple, callback) {
      const origin = principal(document);
      if (
        !origin ||
        active ||
        gesture <= performance.now() ||
        next >= 0xffffffff
      )
        return false;
      gesture = 0;
      const id = ++next;
      active = {
        id,
        origin,
        document,
        multiple,
        callback,
        page: document.documentURI.spec,
        until: performance.now() + 180000,
        timer: setTimeout(cancel, 180000),
      };
      emit({ Upload: { Show: { id, origin, multiple } } });
      return true;
    },
    answer({ id, names }) {
      if (active?.id === id) finish(names);
    },
    cancel,
    freeze(suspended) {
      hidden = suspended;
      if (suspended) cancel();
    },
  };
}
