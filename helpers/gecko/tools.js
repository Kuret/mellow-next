// Only a directly requested, tab-scoped toolbox. Start with both the parent
// process debugger and remote debugging locked off, even in artifact builds.
function localToolsEnabled() {
  const available = env.get("MELLOW_INSPECTABLE") === "1";
  env.set("MELLOW_INSPECTABLE", "");
  const defaults = Services.prefs.getDefaultBranch("");
  for (const pref of [
    "devtools.chrome.enabled",
    "devtools.debugger.remote-enabled",
    // Firefox responsive mode replaces the tab's browsing context. Mellow
    // must keep its session, input and policy bound to the original browser.
    "devtools.command-button-responsive.enabled",
    "devtools.command-button-screenshot.enabled",
  ]) {
    defaults.setBoolPref(pref, false);
    Services.prefs.lockPref(pref);
  }
  return available;
}

function developerTools(view) {
  let live = null;
  let queue = Promise.resolve();
  let frozen = false;
  let presenting = false;
  let desired = 0;
  let dragging = false;
  let handle = false;
  const tab = gBrowser.getTabForBrowser(browser);
  const notify = (id, result) => emit({ Inspector: [id, result] });

  function clear(instance) {
    if (live !== instance) return;
    live = null;
    dragging = handle = false;
    view.tools(null);
    notify(instance.id, "Closed");
  }

  async function close() {
    if (!live) return;
    const instance = live;
    clear(instance);
    await instance.toolbox.destroy();
  }

  function eligible(id) {
    return (
      inspectable &&
      id === desired &&
      !frozen &&
      view.active === browser &&
      tab === gBrowser.selectedTab &&
      web(browser.currentURI?.spec)
    );
  }

  async function element(at) {
    const source = browser.browsingContext.currentWindowGlobal;
    const point = view.contentPoint(...at);
    const reference = await source
      .getActor("Mellow")
      .sendQuery("InspectTarget", point);
    return source === browser.browsingContext.currentWindowGlobal
      ? reference
      : null;
  }

  async function open(id, at) {
    if (!eligible(id)) {
      notify(id, "Unavailable");
      return;
    }
    const { DevToolsShim } = ChromeUtils.importESModule(
      "chrome://devtools-startup/content/DevToolsShim.sys.mjs",
    );
    const reference = at && (await element(at));
    if ((at && !reference) || !eligible(id)) {
      if (live?.id !== id) notify(id, "Unavailable");
      return;
    }
    if (live?.id === id) {
      if (reference) await DevToolsShim.inspectNode(tab, reference);
      return;
    }
    await close();
    if (!eligible(id)) return;
    const toolbox = await DevToolsShim.showToolboxForTab(tab, {
      toolId: "inspector",
      hostType: "bottom",
      raise: false,
      ...(reference
        ? {
            toolOptions: {
              defaultStartupNodeDomReference: reference,
              defaultStartupNodeSelectionReason: "browser-context-menu",
            },
          }
        : {}),
    });
    if (!toolbox) {
      notify(id, "Unavailable");
      return;
    }
    const current = { id, toolbox, focused: false, keys: new WeakMap() };
    live = current;
    toolbox.once("destroy", () => {
      if (live !== current) return;
      clear(current);
      // A user click on Firefox's own close button can start teardown
      // before the shell's next request to reopen.
      const destroyed = toolbox.once("destroyed");
      schedule(() => destroyed);
    });
    if (!eligible(id)) {
      await close();
      return;
    }
    // No separate Firefox window or alternate document may become our
    // input target. This is the toolbox belonging to this specific tab.
    toolbox.component.setDockOptionsEnabled(false);
    const frame = document.querySelector(".devtools-toolbox-iframe");
    if (
      frame?.contentWindow !== toolbox.win ||
      frame.currentURI?.spec !== "about:devtools-toolbox"
    ) {
      notify(id, "Unavailable");
      await close();
      return;
    }
    current.frame = frame;
    view.tools(frame);
    if (presenting) view.tools(null);
    browser.focus();
    notify(id, "Ready");
  }

  function schedule(f, id) {
    queue = queue.then(f).catch(async () => {
      if (id) notify(id, "Unavailable");
      await close().catch(() => {});
    });
  }

  function retire() {
    desired = 0;
    schedule(close);
  }

  return {
    command([id, action]) {
      if (action === "Close") {
        if (desired === id) retire();
      } else if (action.Open) {
        desired = id;
        schedule(() => open(id, action.Open.at), id);
      }
    },
    // Only the document owns the display in DOM fullscreen. Keep the
    // toolbox attached so the debugger, console and divider all survive.
    present(active) {
      if (presenting === active) return;
      presenting = active;
      if (!live?.frame) return;
      if (active) {
        this.leave();
        if (live.focused) {
          live.focused = false;
          notify(live.id, { Focused: false });
        }
        view.tools(null);
      } else if (eligible(live.id)) {
        view.tools(live.frame, true);
      }
    },
    suspend(value) {
      frozen = value;
      if (frozen) retire();
    },
    close: retire,
    get focused() {
      return !!live?.focused;
    },
    keys(action) {
      if (!live?.focused) return false;
      const frame = view.toolbox;
      const win = Services.focus.focusedWindow;
      if (
        frame &&
        frame === document.activeElement &&
        frame.contentWindow === live.toolbox.win &&
        frame.currentURI?.spec === "about:devtools-toolbox" &&
        win?.browsingContext?.top === frame.browsingContext &&
        win.document.nodePrincipal.isSystemPrincipal
      ) {
        if (!live.keys.has(win)) {
          const { keyboard } = ChromeUtils.importESModule(
            "chrome://browser/content/MellowChild.sys.mjs",
          );
          live.keys.set(win, keyboard(win));
        }
        live.keys.get(win)(action);
      }
      // Never reroute a keystroke for a closing toolbox to the web page.
      return true;
    },
    motion(y, buttons) {
      const frame = view.toolbox;
      if (!live || !frame) return false;
      const top = frame.getBoundingClientRect().top;
      if (dragging) {
        view.toolsHeight(window.innerHeight - y);
        return true;
      }
      const over = !buttons && Math.abs(y - top) <= 3;
      if (over !== handle) {
        handle = over;
        emit({ Cursor: over ? "Vertical" : "Default" });
      }
      return handle;
    },
    click(y, { button, down }) {
      const frame = view.toolbox;
      if (!live || !frame) return false;
      if (button === "Left" && (dragging || (down && handle))) {
        dragging = down;
        return true;
      }
      if (down) {
        const next = y >= frame.getBoundingClientRect().top;
        if (live.focused !== next) {
          live.focused = next;
          notify(live.id, { Focused: next });
        }
      }
      return false;
    },
    leave() {
      if (handle) emit({ Cursor: "Default" });
      handle = dragging = false;
    },
  };
}
