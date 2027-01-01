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
        // A data: redirect fails CORS on the replacement channel. Answer the
        // suspended HTTP request directly so the extension URL stays private.
        async replace(request, resource) {
          const match = /^data:([a-z0-9.+/-]+);base64,([A-Za-z0-9+/=]*)$/i.exec(
            resource,
          );
          if (!match) throw Error("resource");
          const { ChannelWrapper, atob, URL } =
            Cu.getGlobalForObject(extension);
          const wrapper = ChannelWrapper.getRegisteredChannel(
            request,
            extension.policy,
            context.xulBrowser.frameLoader.remoteTab,
          );
          if (!wrapper?.canModify) throw Error("channel");
          const kind = Ci.nsIContentPolicy;
          const info = wrapper.loadInfo;
          if (
            ![
              kind.TYPE_SCRIPT,
              kind.TYPE_XMLHTTPREQUEST,
              kind.TYPE_FETCH,
            ].includes(info.externalContentPolicyType) ||
            [
              kind.TYPE_INTERNAL_SERVICE_WORKER,
              kind.TYPE_INTERNAL_WORKER_IMPORT_SCRIPTS,
              kind.TYPE_INTERNAL_WORKER_STATIC_MODULE,
            ].includes(info.internalContentPolicyType)
          )
            throw Error("type");
          const channel = wrapper.channel.QueryInterface(
            Ci.nsIHttpChannelInternal,
          );
          const response = Cc[
            "@mozilla.org/network/replaced-http-response;1"
          ].createInstance(Ci.nsIReplacedHttpResponse);
          response.responseStatus = 200;
          response.responseStatusText = "OK";
          response.responseBody = atob(match[2]);
          const header = (name, value) =>
            response.setResponseHeader(name, value, false);
          header("Content-Type", match[1]);
          header("Cache-Control", "no-store");
          const origin = wrapper.getRequestHeader("Origin");
          if (
            origin &&
            (origin === "null" || new URL(origin).origin === origin)
          ) {
            header("Vary", "Origin");
            header("Access-Control-Allow-Origin", origin);
            header("Access-Control-Allow-Credentials", "true");
          }
          channel.setResponseOverride(response);
          return true;
        },
        async read(base) {
          const library = base === "library";
          if (!library && !/^[a-f0-9]{64}$/.test(base)) throw Error("digest");
          const name = library
            ? "MELLOW_BLOCKING_LIBRARY"
            : "MELLOW_BLOCKING_DIR";
          let path = Services.env.get(name);
          // nsLocalFileWin rejects a single forward slash, including in
          // PathUtils.isAbsolute. Rust paths may contain both separators.
          if (Services.appinfo.OS === "WINNT")
            path = path.replaceAll("/", "\\");
          try {
            if (!PathUtils.isAbsolute(path)) throw Error("path");
            if (!library) path = PathUtils.join(path, base + ".rules");
            const bytes = await IOUtils.read(path, {
              maxBytes: 128 * 1024 * 1024,
            });
            return bytes.buffer;
          } catch (error) {
            // Extension errors lose their details across the process boundary.
            // Keep the path in chrome, including when tracing is enabled.
            return {
              failure:
                name +
                " " +
                (error.name === "Error" ? error.message : error.name),
            };
          }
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
