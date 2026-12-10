const el = id => document.getElementById(id);
const buttons = [...document.querySelectorAll("button")];
let busy = false;

async function activeTab() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  return tab;
}

async function fill() {
  const [tab, stored] = await Promise.all([activeTab(), chrome.storage.session.get(["ufdPairingCode", "ufdLastStatus"])]);
  if (tab?.url && /^https?:\/\//i.test(tab.url)) el("link").value = tab.url;
  el("token").value = stored.ufdPairingCode || "";
  el("pairing").open = !stored.ufdPairingCode;
  el("status").textContent = stored.ufdLastStatus || "";
  if (tab?.id != null) await chrome.action.setBadgeText({tabId: tab.id, text: ""});
}

async function act(action) {
  if (busy) return;
  busy = true;
  buttons.forEach(b => b.disabled = true);
  try {
    const code = el("token").value.trim();
    if (!UfdBridge.validCode(code)) {el("pairing").open = true; throw new Error("请粘贴 UFD 设置里的本机配对码。");}
    let message;
    if (action === "pair") {
      message = "已记住配对码。右键网页链接，选择「用 UFD 下载」即可。";
    } else if (action === "visual") {
      const tab = await activeTab();
      if (tab?.id == null || !/^https?:\/\//i.test(tab.url || "")) throw new Error("请先打开要框选的网页。");
      await chrome.storage.session.set({ufdPairingCode: code});
      await chrome.scripting.executeScript({target: {tabId: tab.id}, files: ["page-assets.js", "visual-selection.js"]});
      window.close();
      return;
    } else if (action === "scan" || action === "snapshot") {
      const tab = await activeTab();
      if (tab?.id == null || !/^https?:\/\//i.test(tab.url || "")) throw new Error("请先打开要识别的网页。");
      const snapshot = action === "snapshot";
      const [frame] = await chrome.scripting.executeScript({target: {tabId: tab.id}, func: snapshot ? captureRenderedPage : collectPageAssets});
      if (!frame?.result) throw new Error("浏览器无法读取这个页面。");
      const body = JSON.stringify(frame.result);
      if (new TextEncoder().encode(body).length > (snapshot ? 2097152 : 65536)) throw new Error("当前页面超过容量限制。");
      await UfdBridge.post(snapshot ? "snapshot" : "page-assets", body, code);
      message = snapshot ? "UFD 已收到快照，保存位置会显示在桌面端。" : "UFD 已收到网页素材，可在桌面端选择。";
    } else {
      const url = UfdBridge.address(el("link").value.trim());
      if (!url) throw new Error("请输入可用的完整链接。");
      await UfdBridge.post(action === "download" ? "download" : "import", url, code);
      message = action === "download" ? "UFD 已接收，文件直链将开始下载，网页将显示素材选择。" : "链接已出现在 UFD 的输入框。";
    }
    await chrome.storage.session.set({ufdPairingCode: code, ufdLastStatus: message});
    el("pairing").open = false;
    el("status").textContent = message;
  } catch (error) {el("status").textContent = error.message;}
  finally {busy = false; buttons.forEach(b => b.disabled = false);}
}

for (const id of ["download", "pair", "scan", "snapshot", "send", "visual"]) el(id).addEventListener("click", () => act(id));
fill().catch(() => {el("pairing").open = true; el("status").textContent = "请手动粘贴链接和配对码。";});
