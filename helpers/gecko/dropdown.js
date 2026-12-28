// Firefox expects system scale in browser chrome. A shared Mellow profile
// emulates each monitor with a different zoom on each window. SelectParent
// already includes that scale in both the screen rect and the option fonts.
// Remove it once, before Gecko positions or clips the native widget.
function installDropdownScale(owners) {
  const { SelectParentHelper: helper } = ChromeUtils.importESModule(
    "moz-src:///toolkit/actors/SelectParent.sys.mjs",
  );
  const { populate, open } = helper;
  helper.populate = function (menu, items, styles, index, zoom, ...rest) {
    const win = menu.ownerDocument.defaultView;
    const target = win?.gBrowser?.selectedBrowser;
    if (owners.has(target)) {
      // Updates pass the previous popup zoom back into populate. Derive
      // the scale from the live browser to avoid dividing it twice.
      zoom = target.browsingContext.fullZoom / win.browsingContext.fullZoom;
    }
    return populate.call(this, menu, items, styles, index, zoom, ...rest);
  };
  helper.open = function (target, menu, rect, ...rest) {
    if (owners.has(target)) {
      const scale = menu.ownerDocument.defaultView.browsingContext.fullZoom;
      if (scale !== 1) {
        rect = {
          left: rect.left / scale,
          top: rect.top / scale,
          width: rect.width / scale,
          height: rect.height / scale,
        };
      }
    }
    return open.call(this, target, menu, rect, ...rest);
  };
}

// Gecko displays HTML select menus in a separate native popup. Its bounds
// and buttons live in browser chrome, outside the page's paint surface.
// Mirror only the browser's own select list. Do not capture other windows or
// turn a content-supplied name into a chrome command.
function dropdown(wake) {
  let popup = null;
  let hover = null;
  let pressed = null;
  let search = "";
  let typed = 0;
  let swallow = false;

  function reset() {
    popup = hover = pressed = null;
    search = "";
    wake();
  }
  function hide() {
    if (!popup) return;
    const menu = popup;
    reset();
    menu.hidePopup();
  }
  function current() {
    return (
      popup &&
      popup.state === "open" &&
      popup.isConnected &&
      popup === document.getElementById("ContentSelectDropdownPopup")
    );
  }
  window.addEventListener(
    "popupshown",
    (event) => {
      const menu = event.target;
      if (
        !event.isTrusted ||
        menu.ownerDocument !== document ||
        menu.id !== "ContentSelectDropdownPopup" ||
        menu.localName !== "menupopup" ||
        menu.parentElement !== document.getElementById("ContentSelectDropdown")
      )
        return;
      popup = menu;
      hover = menu.parentElement.selectedItem;
      pressed = null;
      search = "";
      wake();
    },
    true,
  );
  window.addEventListener(
    "popuphidden",
    (event) => {
      if (event.target === popup) reset();
    },
    true,
  );
  function enabled(item) {
    return (
      item?.parentElement === popup &&
      item.localName === "menuitem" &&
      item.hasAttribute("value") &&
      !item.disabled &&
      !item.hidden
    );
  }
  function activate(item) {
    if (!current() || !enabled(item)) return;
    try {
      popup.activateItem(item);
    } catch {
      // The control or the option could have disappeared mid-gesture.
      hide();
    }
  }
  function hit(x, y) {
    const box = popup.getBoundingClientRect();
    if (x < box.left || x >= box.right || y < box.top || y >= box.bottom)
      return null;
    for (const item of popup.children) {
      if (!enabled(item)) continue;
      const rect = item.getBoundingClientRect();
      if (y >= rect.top && y < rect.bottom) return item;
      if (rect.top > y) break;
    }
    return null;
  }
  function keyboard(code, text) {
    if (code === 27 || code === 9) return hide();
    if (code === 13 || code === 32) return activate(hover);
    const items = popup.getMenuItems().filter(enabled);
    if (!items.length) return;
    const at = items.indexOf(hover);
    let next;
    if (code === 36) next = items[0];
    else if (code === 35) next = items[items.length - 1];
    else if (code === 38 || code === 40 || code === 33 || code === 34) {
      const by = code === 38 ? -1 : code === 40 ? 1 : code === 33 ? -7 : 7;
      next = items[Math.max(0, Math.min(items.length - 1, at + by))];
    } else if (text) {
      const now = performance.now();
      search = (
        (now - typed < 650 ? search : "") + text.toLocaleLowerCase()
      ).slice(0, 100);
      typed = now;
      next = items.find((item) =>
        item.label.toLocaleLowerCase().startsWith(search),
      );
    }
    if (next) {
      hover = next;
      next.scrollIntoView({ block: "nearest", behavior: "instant" });
      wake();
    }
  }

  return {
    hide,
    get visible() {
      return Boolean(current());
    },
    motion(x, y) {
      if (!current()) return false;
      hover = hit(x, y);
      return true;
    },
    scroll(dy) {
      if (!current()) return false;
      popup.scrollBox.scrollbox.scrollTop += dy;
      hover = null;
      return true;
    },
    control(action, x, y) {
      if (swallow && action.Click && !action.Click.down) {
        swallow = false;
        return true;
      }
      if (!current()) return false;
      if (action.Click) {
        const { button, down } = action.Click;
        const item = hit(x, y);
        if (down) {
          if (button === "Left" && item) pressed = item;
          else {
            const rect = popup.getBoundingClientRect();
            if (
              button !== "Left" ||
              x < rect.left ||
              x >= rect.right ||
              y < rect.top ||
              y >= rect.bottom
            ) {
              swallow = true;
              hide();
            }
          }
        } else {
          if (pressed && pressed === item) activate(item);
          pressed = null;
        }
      } else if (action.Key) {
        if (action.Key.down) keyboard(action.Key.code, action.Key.text);
      } else if (action.Text) keyboard(0, action.Text);
      else if (action.Focus === false) hide();
      else if (action.Focus !== true && action !== "Leave") {
        hide();
        return false;
      }
      return true;
    },
    paint(ctx, density) {
      if (!current()) return;
      const rect = popup.getBoundingClientRect();
      ctx.save();
      ctx.scale(density, density);
      ctx.fillStyle = "#fcfcfd";
      ctx.shadowColor = "#1a1d2940";
      ctx.shadowBlur = 10;
      ctx.shadowOffsetY = 3;
      ctx.beginPath();
      ctx.roundRect(rect.left, rect.top, rect.width, rect.height, 6);
      ctx.fill();
      ctx.shadowColor = "transparent";
      ctx.strokeStyle = "#babec7";
      ctx.stroke();
      ctx.clip();
      ctx.textBaseline = "middle";
      for (const item of popup.children) {
        if (item.hidden) continue;
        const row = item.getBoundingClientRect();
        if (row.bottom <= rect.top || !row.height) continue;
        if (row.top >= rect.bottom) break;
        if (item.localName === "menuseparator") {
          ctx.fillStyle = "#babec7";
          ctx.fillRect(rect.x + 6, row.y + row.height / 2, rect.width - 12, 1);
          continue;
        }
        const highlight = hover === item && enabled(item);
        if (highlight || item.selected) {
          ctx.fillStyle = highlight ? "#4568bb" : "#e5ecff";
          ctx.fillRect(rect.x, row.top, rect.width, row.height);
        }
        ctx.fillStyle = highlight
          ? "#ffffff"
          : enabled(item)
            ? "#1c2132"
            : "#777c88";
        const size = Math.min(24, Math.max(11, row.height * 0.52));
        ctx.font = size + "px sans-serif";
        ctx.fillText(
          (item.getAttribute("label") || "").slice(0, 512),
          rect.x + 10,
          row.top + row.height / 2,
          Math.max(1, rect.width - 20),
        );
      }
      ctx.restore();
    },
  };
}
