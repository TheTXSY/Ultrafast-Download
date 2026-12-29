/* Load the shipped popup in a disposable Chromium profile and click Download.
 * The test harness supplies its own desktop pairing code over stdin. */
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { setTimeout: delay } = require("node:timers/promises");
const [browserPath, extensionPath, outputDirectory, address, snapshotPage] = process.argv.slice(2);
const visual = snapshotPage === "--visual";
const code = fs.readFileSync(0, "utf8").trim();
if (!/^[a-f0-9]{32}$/.test(code)) throw new Error("Expected test desktop pairing code on stdin.");
const profile = fs.mkdtempSync(path.join(outputDirectory, "extension-profile-"));
const unpacked = snapshotPage && !visual ? fs.mkdtempSync(path.join(outputDirectory, "extension-fixture-")) : extensionPath;
if (snapshotPage && !visual) {
  fs.cpSync(extensionPath, unpacked, {recursive: true});
  const manifest = path.join(unpacked, "manifest.json");
  const data = JSON.parse(fs.readFileSync(manifest, "utf8"));
  data.host_permissions.push("http://127.0.0.1/*");
  fs.writeFileSync(manifest, JSON.stringify(data));
}
const browser = spawn(browserPath, ["--headless=new", "--no-first-run", "--no-default-browser-check",
  "--disable-background-networking", "--disable-sync", "--remote-debugging-pipe",
  "--enable-unsafe-extension-debugging", "--user-data-dir=" + profile, "about:blank"],
  {windowsHide: true, stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"]});

let seq = 0, buffer = "";
const pending = new Map();
function call(method, params = {}, sessionId) {
  return new Promise((resolve, reject) => {
    const id = ++seq;
    const timer = setTimeout(() => { pending.delete(id); reject(new Error(method + " timed out")); }, 8000);
    pending.set(id, packet => {
      clearTimeout(timer);
      if (packet.error) reject(new Error(method + ": " + packet.error.message));
      else resolve(packet.result);
    });
    browser.stdio[3].write(JSON.stringify({id, method, params, sessionId}) + "\0");
  });
}
browser.stdio[4].setEncoding("utf8");
browser.stdio[4].on("data", chunk => {
  buffer += chunk;
  let end;
  while ((end = buffer.indexOf("\0")) >= 0) {
    const packet = JSON.parse(buffer.slice(0, end));
    buffer = buffer.slice(end + 1);
    pending.get(packet.id)?.(packet);
    pending.delete(packet.id);
  }
});
(async () => {
  try {
    const {id} = await call("Extensions.loadUnpacked", {path: path.resolve(unpacked)});
    if (visual) {
      await visualSelection(id);
      return;
    }
    const {targetId} = await call("Target.createTarget", {url: "chrome-extension://" + id + "/popup.html"});
    const {sessionId} = await call("Target.attachToTarget", {targetId, flatten: true});
    async function evaluate(expression) {
      const response = await call("Runtime.evaluate", {expression, returnByValue: true, awaitPromise: true}, sessionId);
      if (response.exceptionDetails) throw new Error("Extension popup script failed");
      return response.result.value;
    }
    let ready = false;
    for (let i = 0; i < 50 && !ready; i++) {
      ready = await evaluate('document.readyState === "complete" && !!document.getElementById("download") && typeof act === "function"');
      if (!ready) await delay(100);
    }
    if (!ready) throw new Error("Extension popup did not load");
    const label = await evaluate("document.getElementById('download').textContent");
    if (label !== await evaluate("chrome.i18n.getMessage('downloadWithUfd')") || !label)
      throw new Error("The popup did not load its localized Download button.");
    await evaluate("document.getElementById('link').value=" + JSON.stringify(address) +
      ";document.getElementById('token').value=" + JSON.stringify(code) +
      ";document.getElementById('download').click();void 0");
    for (let i = 0; i < 65; i++) {
      if (!await evaluate("busy")) break;
      await delay(100);
    }
    const status = await evaluate("document.getElementById('status').textContent");
    if (status !== await evaluate("chrome.i18n.getMessage('downloadReceived')") || !status)
      throw new Error("Extension did not complete handoff: " + status);
    console.log("PASS packaged browser popup handed a file URL to the paired desktop");
    if (snapshotPage) {
      const page = await call("Target.createTarget", {url: snapshotPage});
      const attached = await call("Target.attachToTarget", {targetId: page.targetId, flatten: true});
      let rendered = false;
      for (let i = 0; i < 60 && !rendered; i++) {
        const state = await call("Runtime.evaluate", {expression: "Boolean(document.querySelector('dynamic-card')?.shadowRoot?.querySelector('p'))", returnByValue: true}, attached.sessionId);
        rendered = state.result.value;
        if (!rendered) await delay(100);
      }
      if (!rendered) throw new Error("Dynamic fixture failed to render");
      await evaluate(`activeTab = async () => (await chrome.tabs.query({})).find(t => t.url === ${JSON.stringify(snapshotPage)}); document.getElementById('snapshot').click(); void 0`);
      for (let i = 0; i < 65 && await evaluate("busy"); i++) await delay(100);
      const ready = await evaluate("document.getElementById('status').textContent");
      if (ready !== await evaluate("chrome.i18n.getMessage('snapshotReceived')") || !ready)
        throw new Error("Rendered page did not reach UFD: " + ready);
      console.log("PASS Chromium extension captured an asynchronous, open-shadow DOM with the snapshot button");
      const downloads = path.join(outputDirectory, "Downloads", "网页快照");
      let local;
      for (let i = 0; i < 60 && !local; i++) {
        if (fs.existsSync(downloads)) {
          for (const name of fs.readdirSync(downloads)) {
            const folder = path.join(downloads, name);
            if (!fs.existsSync(path.join(folder, "index.html"))) continue;
            const document = fs.readdirSync(folder).find(file => /^page-.*\.html$/.test(file));
            if (document) { local = path.join(folder, document); break; }
          }
        }
        if (!local) await delay(100);
      }
      if (!local) throw new Error("UFD did not publish the offline file");
      const replay = await call("Target.createTarget", {url: "about:blank"});
      const offline = (await call("Target.attachToTarget", {targetId: replay.targetId, flatten: true})).sessionId;
      await call("Network.enable", {}, offline);
      await call("Network.setBlockedURLs", {urls: ["http://*", "https://*"]}, offline);
      await call("Page.navigate", {url: pathToFileURL(local).href}, offline);
      let works = false;
      for (let i = 0; i < 50 && !works; i++) {
        const state = await call("Runtime.evaluate", {expression: `(() => {
          const image = document.querySelector('img');
          return image?.naturalWidth === 1 && document.querySelector('details')?.open &&
            document.querySelector('.demo')?.textContent.includes('Notes for the presentation');
        })()`, returnByValue: true}, offline);
        works = state.result.value;
        if (!works) await delay(100);
      }
      if (!works) throw new Error("Saved page failed to display its text and image with the network blocked");
      console.log("PASS archived content and local image displayed in Chromium with network URLs blocked");
    }
  } finally {
    try { await call("Browser.close"); } catch { browser.kill(); }
  }
})().catch(error => {console.error(error.message); process.exitCode = 1;});

async function visualSelection(id) {
  async function until(read, description) {
    for (let i = 0; i < 65; i++) {
      const value = await read();
      if (value) return value;
      await delay(100);
    }
    throw new Error("Timed out waiting for " + description);
  }
  function findNode(node, id) {
    if (node.attributes?.some((attribute, i) => i % 2 === 0 && attribute === "id" && node.attributes[i+1] === id)) return node;
    for (const child of [...(node.children || []), ...(node.shadowRoots || [])]) {
      const found = findNode(child, id);
      if (found) return found;
    }
  }
  const {targetId} = await call("Target.createTarget", {url:address, forTab:true});
  const page = await until(async () => (await call("Target.getTargets")).targetInfos
    .find(target => target.type === "page" && target.url === address), "visual fixture page");
  const {sessionId} = await call("Target.attachToTarget", {targetId:page.targetId, flatten:true});
  await until(async () => (await call("Runtime.evaluate", {
    expression:"Boolean(document.querySelector('article')?.shadowRoot?.querySelector('video') && document.querySelector('iframe')?.contentDocument?.querySelector('a'))",
    returnByValue:true
  }, sessionId)).result.value, "dynamic video and same-origin iframe");
  await call("Target.activateTarget", {targetId:page.targetId});
  await call("Extensions.triggerAction", {id, targetId});
  const popup = await until(async () => (await call("Target.getTargets")).targetInfos
    .find(target => target.url === "chrome-extension://" + id + "/popup.html"), "the real extension action popup");
  const {sessionId: popupId} = await call("Target.attachToTarget", {targetId:popup.targetId, flatten:true});
  await until(async () => (await call("Runtime.evaluate", {
    expression:"Boolean(document.getElementById('visual') && typeof act === 'function' && document.getElementById('pairing')?.open)",
    returnByValue:true
  }, popupId)).result.value, "paired visual picker action");
  await call("Runtime.evaluate", {expression:`document.getElementById('token').value=${JSON.stringify(code)}; document.getElementById('visual').click()`}, popupId).catch(() => {});

  const document = async () => (await call("DOM.getDocument", {depth:-1, pierce:true}, sessionId)).root;
  const node = async name => findNode(await document(), name);
  await until(() => node("surface"), "the website selection layer");
  const mouse = (type, x, y, buttons) =>
    call("Input.dispatchMouseEvent", {type, x, y, buttons, button:type === "mouseMoved" ? "none" : "left", clickCount:1}, sessionId);
  async function drag(x1, y1, x2, y2) {
    await mouse("mousePressed", x1, y1, 1);
    await mouse("mouseMoved", x2, y2, 1);
    await mouse("mouseReleased", x2, y2, 0);
  }
  async function click(name) {
    const {backendNodeId} = await node(name);
    const {model} = await call("DOM.getBoxModel", {backendNodeId}, sessionId);
    const [left, top, , , right, bottom] = model.content;
    const x = (left+right)/2, y = (top+bottom)/2;
    await mouse("mousePressed", x, y, 1);
    await mouse("mouseReleased", x, y, 0);
  }
  async function visible(name) {
    const element = await node(name);
    return element && !element.attributes.includes("hidden");
  }
  const evaluate = async expression => {
    const {result, exceptionDetails} = await call("Runtime.evaluate", {expression, returnByValue:true}, sessionId);
    if (exceptionDetails) throw new Error("Fixture setup: " + (exceptionDetails.exception?.description || exceptionDetails.text));
    return result.value;
  };
  await mouse("mouseMoved", 410, 225, 0);
  if (!await visible("hover")) throw new Error("Hover ignored a canvas without a source.");
  await drag(437, 252, 390, 202);
  if (!await visible("pending") || !(await node("pending")).attributes.includes("canvas") ||
      !await visible("area") || (await node("marks")).childNodeCount)
    throw new Error("Reverse canvas drag failed to show an area independently of downloads.");
  await click("clear");
  if (await visible("area") || await visible("pending")) throw new Error("Clear kept the old area.");
  await evaluate('(' + (() => {
    const wrapper = document.createElement("div");
    wrapper.id = "late";
    wrapper.dataset.videoUrl = "/mounted.mp4";
    wrapper.style.cssText = "position:fixed;left:535px;top:158px;width:156px;height:85px";
    const player = document.createElement("video");
    player.width = 156;
    player.height = 85;
    wrapper.append(player);
    document.body.append(wrapper);
  }).toString() + ')()');
  await drag(543, 163, 680, 232);
  if (!await visible("media") || (await node("marks")).childNodeCount !== 1)
    throw new Error("A dynamically inserted player lost its wrapper's video.");
  await click("clear");
  await evaluate('document.getElementById("late").remove()');
  await evaluate('(' + (() => {
    const frame = document.createElement("iframe");
    frame.id = "opaque";
    frame.setAttribute("sandbox", "");
    frame.style.left = "535px";
    frame.style.top = "158px";
    document.body.append(frame);
  }).toString() + ')()');
  await drag(545, 165, 650, 214);
  if (!await visible("pending") || !(await node("pending")).attributes.includes("iframe") ||
      !await visible("area") || (await node("marks")).childNodeCount)
    throw new Error("An opaque embed lost its outline or produced a guessed file.");
  await click("clear");
  await evaluate('document.getElementById("opaque").remove()');
  // A large region includes the original photo, skips its decoration, and
  // offers the visible preview and icon in manual mode.
  await evaluate(`(() => {
    const box = document.createElement("div");
    box.id = "flow";
    box.style.cssText = "position:fixed;left:541px;top:167px;display:flex";
    for (const [src,w,h] of [["/art.svg",134,72],["/dot.svg",14,14]]) {
      const img = document.createElement("img");
      img.src = src;
      img.style.cssText = "width:"+w+"px;height:"+h+"px";
      if (w > 100) img.dataset.original = "/full.svg";
      box.append(img);
    }
    document.body.append(box);
  })()`);
  await drag(537, 154, 712, 264);
  if ((await node("marks")).childNodeCount !== 1) throw new Error("Smart selection included decorations.");
  await click("clear");
  await click("smart");
  await drag(537, 154, 712, 264);
  if ((await node("marks")).childNodeCount !== 2) throw new Error("Manual selection did not recover a small image.");
  await click("clear");
  await click("smart");
  await evaluate(`(() => {
    const video = document.createElement("video");
    video.preload = "none"; video.width = 138; video.height = 80;
    for (const name of ["sd","hd"]) {
      const src = document.createElement("source");
      src.src = "/" + name + ".mp4";
      src.setAttribute("label", name);
      video.append(src);
    }
    document.getElementById("flow").replaceChildren(video);
  })()`);
  await drag(555, 176, 656, 223);
  if (!await visible("quality") || (await node("quality")).childNodeCount !== 2)
    throw new Error("The boxed player did not expose its two qualities.");
  await click("clear");
  await evaluate('document.getElementById("flow").remove()');
  await drag(22, 54, 322, 338);
  const pressed = async name => (await node(name))?.attributes?.join(" ").includes("aria-pressed true");
  if (!await pressed("original")) throw new Error("The video did not reveal its format choices.");
  await click("original-audio");
  if (!await pressed("original-audio")) throw new Error("The video choice did not update.");
  await drag(359, 52, 498, 128);
  await drag(359, 188, 523, 293);
  await click("send");
  await until(async () => {
    const status = await node("status");
    if (status?.attributes?.includes("data-error"))
      throw new Error("Visual handoff failed: " + status.children?.[0]?.nodeValue);
    return !status;
  }, "the activeTab capture and local handoff");
  console.log("PASS packaged Chromium extension boxed rendered media and sent a clean viewport using activeTab");

  // Run the shared picker in its embedded mode on this disposable page too.
  const js = name => fs.readFileSync(path.join(extensionPath, name), "utf8");
  await evaluate("globalThis.ufdEmbeddedPicker=true;\n" + js("page-assets.js") + "\n" + js("visual-selection.js") + "\nvoid 0");
  await evaluate(`(() => {
    const block = document.createElement("div");
    block.style.cssText = "position:fixed;left:530px;top:145px;width:193px;z-index:100;background:white;color:black;font:14px/18px sans-serif";
    for (const [tag, value, css] of [["div","Flow test 你好",""],["form","private field",""],
        ["div","hidden words","opacity:0"],["div","covered",""],["div","outside","margin-top:55px"]]) {
      const part = document.createElement(tag);
      part.textContent = value;
      part.style.cssText = css;
      block.append(part);
    }
    const cover = document.createElement("span");
    cover.style.cssText = "position:absolute;top:54px;left:0;width:100%;height:18px;background:gray";
    block.append(cover);
    document.body.append(block);
  })()`);
  await click("select");
  await drag(525, 139, 724, 248);
  const text = await evaluate("globalThis.ufdLivePicker.selectionText()");
  if (text !== "Flow test 你好") throw new Error("Unexpected boxed text: " + JSON.stringify(text));
  console.log("PASS boxed passage excludes form, hidden, covered and out-of-box text");
}
