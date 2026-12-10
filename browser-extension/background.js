importScripts("bridge-client.js");

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({
    id: "ufd-download", title: ufdMessage("downloadWithUfd"), contexts: ["page", "link", "image", "video", "audio"],
    documentUrlPatterns: ["https://*/*", "http://*/*"],
  });
});

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "ufd-download") sendDownload(info, tab).catch(console.error);
});

chrome.runtime.onMessage.addListener((message, sender, reply) => {
  if (message?.type !== "ufd-visual-page") return;
  sendVisualPage(message, sender).then(
    () => reply({ok:true}), error => reply({error:error.message})
  );
  return true;
});

async function sendVisualPage({page, regions, selected, formats, area, width, height}, sender) {
  function pageAddress(value) {
    const url = new URL(value);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) return null;
    url.hash = "";
    return url.href;
  }
  const address = pageAddress(sender.url);
  const tabId = sender.tab?.id, windowId = sender.tab?.windowId;
  if (sender.id !== chrome.runtime.id || sender.frameId !== 0 || tabId == null || windowId == null ||
      !address || address !== pageAddress(page?.url) || !Array.isArray(page.assets) || page.assets.length > 96 ||
      !Array.isArray(regions) || regions.length > 240 || !Array.isArray(selected) || selected.length > 96 ||
      !Array.isArray(formats) || formats.length > selected.length ||
      !Number.isInteger(width) || !Number.isInteger(height) || width < 1 || height < 1) {
    throw new Error(ufdMessage("pageChanged"));
  }
  const {ufdPairingCode = ""} = await chrome.storage.session.get("ufdPairingCode");
  if (!UfdBridge.validCode(ufdPairingCode)) throw new Error(ufdMessage("pairWithUfd"));
  let changed = false;
  const switched = info => { if (info.windowId === windowId && info.tabId !== tabId) changed = true; };
  const updated = (id, change) => { if (id === tabId && (change.status === "loading" || change.url)) changed = true; };
  async function ensureActive() {
    const [tab] = await chrome.tabs.query({active:true, windowId});
    if (changed || tab?.id !== tabId || tab?.url !== sender.url || tab?.pendingUrl)
      throw new Error(ufdMessage("keepTabActive"));
  }
  chrome.tabs.onActivated.addListener(switched);
  chrome.tabs.onUpdated.addListener(updated);
  let screenshot;
  try {
    await ensureActive();
    screenshot = await chrome.tabs.captureVisibleTab(windowId, {format:"png"});
    await ensureActive();
  } finally {
    chrome.tabs.onActivated.removeListener(switched);
    chrome.tabs.onUpdated.removeListener(updated);
  }
  const bitmap = await createImageBitmap(await (await fetch(screenshot)).blob());
  let image;
  try {
    if (Math.abs(bitmap.width/bitmap.height - width/height) > (width/height) * .02)
      throw new Error(ufdMessage("viewportChanged"));
    const scale = Math.min(1, 1440/bitmap.width, 1000/bitmap.height);
    width = Math.max(1, Math.round(bitmap.width*scale));
    height = Math.max(1, Math.round(bitmap.height*scale));
    const canvas = new OffscreenCanvas(width, height);
    canvas.getContext("2d", {alpha:false}).drawImage(bitmap, 0, 0, width, height);
    let jpeg = await canvas.convertToBlob({type:"image/jpeg", quality:.90});
    if (jpeg.size > 1024*1024)
      jpeg = await canvas.convertToBlob({type:"image/jpeg", quality:.80});
    if (jpeg.size > 1024*1024) throw new Error(ufdMessage("captureTooLarge"));
    const bytes = new Uint8Array(await jpeg.arrayBuffer());
    let binary = "";
    for (let offset = 0; offset < bytes.length; offset += 8192)
      binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
    image = btoa(binary);
  } finally { bitmap.close(); }
  await UfdBridge.post("visual-page", JSON.stringify({page, regions, selected, formats, area, image, width, height}), ufdPairingCode);
}

async function sendDownload(info, tab) {
  const target = info.mediaType ? info.srcUrl : info.linkUrl;
  const url = UfdBridge.address(target || info.pageUrl) ||
    (target?.startsWith("blob:") ? UfdBridge.address(info.pageUrl) : null);
  const tabId = tab?.id;
  if (tabId == null) return;
  let message, failed = false;
  try {
    if (!url) throw new Error(ufdMessage("notDirectDownload"));
    const { ufdPairingCode = "" } = await chrome.storage.session.get("ufdPairingCode");
    await UfdBridge.post("download", url, ufdPairingCode);
    message = ufdMessage("openDesktop");
  } catch (error) { failed = true; message = error.message; }
  await chrome.storage.session.set({ ufdLastStatus: message });
  await chrome.action.setTitle({ tabId, title: message });
  await chrome.action.setBadgeBackgroundColor({ tabId, color: failed ? "#865536" : "#27675e" });
  await chrome.action.setBadgeText({ tabId, text: failed ? "!" : "✓" });
  if (failed && chrome.action.openPopup) await chrome.action.openPopup().catch(() => {});
}
