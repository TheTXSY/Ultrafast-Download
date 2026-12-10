const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const folder = path.join(__dirname, "..", "browser-extension");
const pageUrl = "https://example.com/watch";
function worker(paired) {
  const requests = [], badges = [], storage = {};
  if (paired) storage.ufdPairingCode = "a".repeat(32);
  let menu, installed, clicked;
  const chrome = {
    runtime: { onInstalled: { addListener(fn) { installed = fn; } }, onMessage: { addListener() {} } },
    contextMenus: {
      create(value) { menu = value; },
      onClicked: { addListener(fn) { clicked = fn; } },
    },
    storage: { session: { async get() { return storage; }, async set(value) { Object.assign(storage, value); } } },
    action: {
      async setTitle() {}, async setBadgeBackgroundColor() {}, async setBadgeText(v) { badges.push(v.text); },
      async openPopup() {},
    },
  };
  const context = vm.createContext({ URL, AbortSignal, TextEncoder, chrome, console,
    importScripts(name) { vm.runInContext(fs.readFileSync(path.join(folder, name), "utf8"), context); },
    async fetch(url, init) { requests.push({url, ...init}); return {status: 202}; },
  });
  vm.runInContext(fs.readFileSync(path.join(folder, "background.js"), "utf8"), context);
  installed();
  return {requests, badges, menu, async click(info) {
    clicked({pageUrl, menuItemId: menu.id, ...info}, {id: 3});
    await new Promise(resolve => setImmediate(resolve));
  }};
}

test("right click routes a page, link, media element and blob player to the desktop", async () => {
  const w = worker(true);
  assert.equal(w.menu.title, "用 UFD 下载");
  for (const [info, expected] of [
    [{}, pageUrl],
    [{linkUrl: "https://example.com/slides.pdf"}, "https://example.com/slides.pdf"],
    [{mediaType: "audio", srcUrl: "https://example.com/music.ogg", linkUrl: pageUrl}, "https://example.com/music.ogg"],
    [{mediaType: "video", srcUrl: "blob:https://example.com/player"}, pageUrl],
  ]) {
    await w.click(info);
    const req = w.requests.at(-1);
    assert.equal(req.body, expected);
    assert.equal(req.url, "http://127.0.0.1:47321/v1/download");
    assert.equal(req.headers["X-UFD-Token"], "a".repeat(32));
    assert.equal(req.redirect, "error");
    assert.equal(req.credentials, "omit");
    assert.equal(w.badges.at(-1), "✓");
  }
});
test("unpaired and unsupported links produce actionable feedback without sending a request", async () => {
  for (const [paired, info] of [[false,{}], [true,{linkUrl:"file:///foo"}], [true,{linkUrl:"https://user:password@example.com/"}]]) {
    const w = worker(paired);
    await w.click(info);
    assert.equal(w.requests.length, 0);
    assert.equal(w.badges.at(-1), "!");
  }
});
