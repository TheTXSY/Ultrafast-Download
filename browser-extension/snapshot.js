function captureRenderedPage() {
  const archived = document.implementation.createHTMLDocument(document.title);
  const omit = new Set(["script", "iframe", "frame", "object", "embed", "svg", "math", "template", "base", "meta", "input", "textarea", "select", "option", "noscript"]);
  const attrs = new Set(["id", "class", "title", "lang", "dir", "role", "style", "alt", "width", "height", "colspan", "rowspan", "open", "hidden", "controls", "kind", "srclang", "label", "download", "rel", "media", "type"]);
  let left = 1_500_000;
  let nodes = 0;

  function charge(text) {
    left -= text.length;
    if (left < 0) throw new Error(chrome.i18n.getMessage("snapshotTooLarge"));
    return text;
  }
  function url(raw) {
    if (!raw) return null;
    try {
      const parsed = new URL(raw, document.baseURI);
      return /^https?:$/.test(parsed.protocol) && !parsed.username && !parsed.password && parsed.href.length <= 8192 ? parsed.href : null;
    } catch { return null; }
  }
  function appendSheets(root, target) {
    for (const sheet of root.adoptedStyleSheets || []) {
      const style = archived.createElement("style");
      for (const rule of sheet.cssRules) style.append(charge(rule.cssText), "\n");
      target.append(style);
    }
  }
  function clone(node, depth) {
    if (++nodes > 30000 || depth > 128) throw new Error(chrome.i18n.getMessage("snapshotTooComplex"));
    if (node.nodeType === Node.TEXT_NODE) return archived.createTextNode(charge(node.data));
    if (node.nodeType !== Node.ELEMENT_NODE || omit.has(node.localName) || node.namespaceURI !== "http://www.w3.org/1999/xhtml") return null;
    const tag = node.localName;
    if (tag === "link" && !node.relList.contains("stylesheet")) return null;
    const copy = archived.createElement(tag);
    for (const attr of node.attributes) {
      if (attrs.has(attr.name) || attr.name.startsWith("aria-")) {
        copy.setAttribute(attr.name, charge(attr.value));
      }
    }
    for (const name of ["href", "src", "poster"]) {
      const raw = name === "src" ? node.currentSrc || node.getAttribute(name) : node.getAttribute(name);
      const address = name === "href" && raw?.startsWith("#") ? raw : url(raw);
      if (address) copy.setAttribute(name, charge(address));
    }
    if (tag === "style" && node.sheet) {
      for (const rule of node.sheet.cssRules) copy.append(charge(rule.cssText), "\n");
      return copy;
    }
    if (tag === "picture" && node.querySelector("img")?.currentSrc) {
      const image = clone(node.querySelector("img"), depth + 1);
      if (image) copy.append(image);
      return copy;
    }
    const children = tag === "slot" ? node.assignedNodes({flatten: true}) : (node.shadowRoot || node).childNodes;
    for (const child of children.length ? children : node.childNodes) {
      const item = clone(child, depth + 1);
      if (item) copy.append(item);
    }
    if (node.shadowRoot) appendSheets(node.shadowRoot, copy);
    return copy;
  }

  for (const node of document.head.querySelectorAll("style,link[rel~=stylesheet]")) {
    const copy = clone(node, 0);
    if (copy) archived.head.append(copy);
  }
  appendSheets(document, archived.head);
  const body = document.body && clone(document.body, 0);
  if (!body) throw new Error(chrome.i18n.getMessage("pageNotLoaded"));
  archived.body.replaceWith(body);
  return {url: location.href, html: "<!doctype html>\n" + archived.documentElement.outerHTML};
}
