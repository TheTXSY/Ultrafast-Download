document.documentElement.lang = ufdMessage("uiLocale");
for (const element of document.querySelectorAll("[data-i18n]"))
  element.textContent = ufdMessage(element.dataset.i18n);
for (const element of document.querySelectorAll("[data-placeholder]"))
  element.placeholder = ufdMessage(element.dataset.placeholder);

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
  const trigger = el(action);
  const status = el("status");
  trigger.setAttribute("aria-busy", "true");
  status.removeAttribute("data-error");
  status.textContent = "";
  buttons.forEach(b => b.disabled = true);
  try {
    const code = el("token").value.trim();
    if (!UfdBridge.validCode(code)) {
      el("pairing").open = true;
      el("token").focus();
      throw new Error(ufdMessage("pastePairingCode"));
    }
    let message;
    if (action === "pair") {
      message = ufdMessage("pairingSaved");
    } else if (action === "visual") {
      const tab = await activeTab();
      if (tab?.id == null || !/^https?:\/\//i.test(tab.url || "")) throw new Error(ufdMessage("openPageToSelect"));
      await chrome.storage.session.set({ufdPairingCode: code});
      await chrome.scripting.executeScript({target: {tabId: tab.id}, files: ["page-assets.js", "visual-selection.js"]});
      window.close();
      return;
    } else if (action === "scan" || action === "snapshot") {
      const tab = await activeTab();
      if (tab?.id == null || !/^https?:\/\//i.test(tab.url || "")) throw new Error(ufdMessage("openPageToScan"));
      const snapshot = action === "snapshot";
      const [frame] = await chrome.scripting.executeScript({target: {tabId: tab.id}, func: snapshot ? captureRenderedPage : collectPageAssets});
      if (!frame?.result) throw new Error(ufdMessage("pageUnreadable"));
      const body = JSON.stringify(frame.result);
      if (new TextEncoder().encode(body).length > (snapshot ? 2097152 : 65536)) throw new Error(ufdMessage("pageTooLarge"));
      await UfdBridge.post(snapshot ? "snapshot" : "page-assets", body, code);
      message = snapshot ? ufdMessage("snapshotReceived") : ufdMessage("assetsReceived");
    } else {
      const url = UfdBridge.address(el("link").value.trim());
      if (!url) throw new Error(ufdMessage("enterLink"));
      await UfdBridge.post(action === "download" ? "download" : "import", url, code);
      message = action === "download" ? ufdMessage("downloadReceived") : ufdMessage("linkImported");
    }
    await chrome.storage.session.set({ufdPairingCode: code, ufdLastStatus: message});
    el("pairing").open = false;
    status.textContent = message;
  } catch (error) {
    status.setAttribute("data-error", "");
    status.textContent = error.message;
  } finally {
    busy = false;
    trigger.removeAttribute("aria-busy");
    buttons.forEach(b => b.disabled = false);
  }
}

for (const id of ["download", "pair", "scan", "snapshot", "send", "visual"]) el(id).addEventListener("click", () => act(id));
for (const [field, action] of [["token", "pair"], ["link", "download"]]) {
  el(field).addEventListener("keydown", e => {
    if (e.key === "Enter" && !e.isComposing && !e.repeat) {
      e.preventDefault();
      el(action).click();
    }
  });
}
fill().catch(() => {
  el("pairing").open = true;
  el("status").setAttribute("data-error", "");
  el("status").textContent = ufdMessage("pasteLinkAndCode");
});
