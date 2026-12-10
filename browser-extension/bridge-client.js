// Shared by the popup and the extension service worker. Pairing lasts for this browser session.
const UfdBridge = {
  validCode(code) { return /^[a-f0-9]{32}$/.test(code); },

  address(value) {
    try {
      const url = new URL(value);
      const allowed = ["https:", "http:", "magnet:", "ipfs:"];
      return allowed.includes(url.protocol) && !url.username && !url.password &&
        new TextEncoder().encode(url.href).length <= 8192 ? url.href : null;
    } catch { return null; }
  },

  async post(route, body, code) {
    if (!this.validCode(code)) throw new Error("请从 UFD 的「设置 → 组件与连接」复制本机配对码。");
    let response;
    try {
      response = await fetch(`http://127.0.0.1:47321/v1/${route}`, {
        method: "POST", credentials: "omit", redirect: "error", referrerPolicy: "no-referrer",
        headers: { "X-UFD-Token": code, "Content-Type": ["page-assets", "snapshot", "visual-page"].includes(route) ? "application/json" : "text/plain" },
        body, signal: AbortSignal.timeout(4000),
      });
    } catch { throw new Error("未连接到 UFD。请打开桌面端并开始本机配对。"); }
    if (response.status !== 202) throw new Error("UFD 未接受请求，请核对配对码、桌面版本，或稍后重试。");
  },
};
