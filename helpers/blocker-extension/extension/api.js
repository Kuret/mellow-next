// The one privileged boundary. Only the built-in background page gets this
// API. Neither the file name nor an extension id comes from web content.
this.mellow = class extends ExtensionAPI {
  getAPI(context) {
    const { extension } = context;
    if (
      extension.id !== "blocker@mellownext.app" ||
      !extension.isPrivileged ||
      !extension.addonData.builtIn
    )
      throw Error("built-in");
    return {
      mellow: {
        async read(base) {
          const env = Services.env;
          let path;
          if (base === "library") path = env.get("MELLOW_BLOCKING_LIBRARY");
          else {
            if (!/^[a-f0-9]{64}$/.test(base)) throw Error("digest");
            const dir = env.get("MELLOW_BLOCKING_DIR");
            if (!PathUtils.isAbsolute(dir)) throw Error("directory");
            path = PathUtils.join(dir, base + ".rules");
          }
          if (!PathUtils.isAbsolute(path)) throw Error("path");
          const bytes = await IOUtils.read(path, {
            maxBytes: 128 * 1024 * 1024,
          });
          return bytes.buffer;
        },
        async context(tab) {
          const view = extension.tabManager.get(tab);
          const win = view.browser.documentGlobal;
          return {
            tabId: tab,
            session: win.name,
            private: view.incognito,
            blank: view.browser.currentURI?.spec === "about:blank",
            context: win.moduleManager.settings.unsafeSessionContextId ?? "",
          };
        },
        async report(tab, event) {
          extension.mellow?.report?.(tab, event);
        },
        onCommand: new ExtensionCommon.EventManager({
          context,
          name: "mellow.onCommand",
          register: (fire) => {
            const channel = { send: (command) => fire.async(command) };
            extension.mellow = channel;
            return () => {
              if (extension.mellow === channel) {
                delete extension.mellow;
                channel.disconnect?.();
              }
            };
          },
        }).api(),
      },
    };
  }
};
