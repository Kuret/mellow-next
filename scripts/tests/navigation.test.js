"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = name => fs.readFileSync(path.resolve(__dirname,
  "../../android/app/src/main/assets/navigation", name), "utf8");

function background() {
  const events = {};
  const register = name => ({addListener(fn) { events[name] = fn; }});
  const browser = {
    runtime: {id: "local", onMessage: register("ask")},
    tabs: {onRemoved: register("close")},
    webRequest: {onBeforeRequest: register("start"), onErrorOccurred: register("error")},
  };
  vm.runInNewContext(source("requests.js"), {browser});
  return events;
}
const nav = {url: "https://one.test/a", tabId: 7, frameId: 0, requestId: "first", method: "GET"};
const sender = {id: "local", tab: {id: 7}, url: nav.url, frameId: 0};

test("a top-level GET only authorizes its own active tab", async () => {
  const {start,ask,error,close} = background();
  assert.equal(await ask("method",sender),false);
  start(nav);
  assert.equal(await ask("method",{...sender,url:nav.url+"#part"}),true);
  for(const other of [{tab: {id: 8}}, {tab:{id:7,incognito:true}}, {frameId:2}, {id:"other"}, {url: nav.url+"?new"}]) {
    assert.ok(!(await ask("method",{...sender,...other})));
  }
  assert.ok(!(await ask("write",sender)));
  error({...nav,requestId:"stale"});
  assert.ok(await ask("method",sender));
  error(nav);
  assert.ok(!(await ask("method",sender)));
  start(nav);
  close(7);
  assert.ok(!(await ask("method",sender)));
});

test("a redirected POST stays local until a separate GET", async () => {
  const {start,ask}=background();
  start({...nav,method:"POST"});
  assert.equal(await ask("method",sender),false);
  start(nav);
  assert.equal(await ask("method",sender),false);
  start({...nav,requestId:"next"});
  assert.equal(await ask("method",sender),true);
});

test("the content script only reports a method or a trusted edit", async () => {
  const sent=[];
  const events={};
  const window={addEventListener(key,fn){events[key]=fn;}};
  window.top=window;
  const browser={runtime:{
    sendNativeMessage: async (target,event) => sent.push([target,event]),
    sendMessage: async () => true,
  }};
  vm.runInNewContext(source("document.js"),{browser,window});
  await new Promise(resolve=>setImmediate(resolve));
  events.input({isTrusted:false,value:"sensitive"});
  events.input({isTrusted:true,value:"sensitive"});
  events.change({isTrusted:true});
  assert.deepEqual(sent,[["mellow_navigation","get"],["mellow_navigation","edited"]]);
});
