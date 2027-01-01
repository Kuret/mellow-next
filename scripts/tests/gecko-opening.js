"use strict";

// Accept the actual Open message produced by the Rust host. Give the
// page an immediately ready process but hold the window's initial load.
const assert = require("node:assert/strict");
const vm = require("node:vm");
const { source, spares } = require("./gecko-window.js");

async function check(command) {
  const { spare, opened, settle } = spares({ slow: true });
  const loads = [];
  const receive = vm.runInNewContext(
    source + "\nprofileController(null, new Map(), null, null, spare)",
    {
      spare, window: {}, socket: {}, closed: false, inspectable: false,
      nativeWayland: false, textureHandshake: false,
      guardTabs() {}, web: () => true, quit: assert.fail, logFailure: assert.fail,
      Services: {
        prefs: { setBoolPref() {} },
        scriptloader: { loadSubScript() {} },
      },
      ChromeUtils: {
        importESModule: () => ({
          bindView(child, view) {
            view.ready(child, (message) => {
              if (message.Web) loads.push(message.Web.Load);
            });
          },
        }),
      },
    },
  );
  receive(command);
  await settle();
  assert.deepEqual(loads, [], "the page started before about:blank finished");
  opened[0].ends();
  await settle();
  assert.deepEqual(loads, [command.Open.url]);
}

check(JSON.parse(process.argv[2])).catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
