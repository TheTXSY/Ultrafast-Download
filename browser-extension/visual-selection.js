// Runs only when the user chooses the picker in the extension popup.
(() => {
  const embedded = globalThis.ufdEmbeddedPicker === true;
  const tr = (key, fallback, count) => (embedded
    ? globalThis.ufdPickerMessages?.[key]?.message || fallback
    : globalThis.chrome?.i18n?.getMessage(key) || fallback
  ).replace("{0}", count ?? "");
  globalThis.ufdClosePicker?.();
  const host = document.createElement("div");
  host.style.cssText = "all:initial!important;position:fixed!important;inset:0!important;z-index:2147483647!important;pointer-events:none!important";
  host.toggleAttribute("data-ufd-still", embedded && globalThis.ufdReducedMotion === true);
  const root = host.attachShadow({mode: "closed"});
  const style = new CSSStyleSheet();
  style.replaceSync(`
      :host { color-scheme: light; }
      #surface, #outlines { position:fixed; inset:0; }
      #surface { pointer-events:auto; cursor:crosshair; user-select:none; touch-action:none; }
      #surface[hidden], [hidden] { display:none; }
      #outlines { pointer-events:none; }
      #frame, #area, .outline {
        box-sizing:border-box; position:absolute; border:1.5px solid #b3efe9; border-radius:8px;
        background:#83dbcf32; box-shadow:0 0 0 1px #163a3a9c,inset 0 0 0 1px #ffffff4f;
      }
      #frame { border-color:#dbfffa; background:#8cdccc36; box-shadow:0 0 0 1px #183e40b0,0 0 0 200vmax #112d333b; }
      #frame:not([data-size]) { background:#e4fff3; border-color:#33655c; border-radius:50%; box-shadow:0 0 0 3px #c9eee066; }
      #frame[data-size]::after { content:attr(data-size); position:absolute; left:4px; top:4px;
        padding:2px 7px; color:#fffef4; background:#274c47ed; border-radius:8px;
        white-space:nowrap; font:12px/1.5 system-ui,sans-serif; font-variant-numeric:tabular-nums; }
      #area { border-style:dashed; background:transparent; box-shadow:0 0 0 1px #183e4070; }
      .outline::before { content:""; position:absolute; top:4px; right:4px; width:20px; height:20px; border-radius:50%; background:#254e4e; }
      .outline::after { content:""; position:absolute; top:9px; right:9px; width:8px; height:4px; border:solid #e1fbf6; border-width:0 0 1.5px 1.5px; transform:rotate(-45deg); }
      #dock {
        position:fixed; inset:auto 12px 16px; margin-inline:auto; width:max-content; max-width:calc(100vw - 24px);
        pointer-events:auto; box-sizing:border-box; display:flex; align-items:center; flex-wrap:wrap; justify-content:center;
        gap:7px; padding:6px; border:1px solid #e2eee8; border-radius:25px;
        background:#f5faf6f2; box-shadow:0 9px 30px #122f3840,inset 0 1px 0 white;
        backdrop-filter:blur(18px) saturate(125%);
        color:#203739; font:13px/1.4 "Segoe UI","PingFang SC","Noto Sans SC","Microsoft YaHei UI",system-ui,sans-serif;
        animation:ufd-enter 220ms cubic-bezier(.2,.75,.24,1) both;
      }
      @keyframes ufd-enter { from { opacity:0; transform:translateY(7px); } }
      #switch { display:flex; gap:2px; border-radius:20px; padding:3px; background:#e2ece7; box-shadow:inset 0 1px 3px #20483924; }
      button {
        border:1px solid transparent; border-radius:16px; padding:0 11px; min-height:34px; font:inherit; cursor:pointer;
        color:inherit; background:transparent; touch-action:manipulation;
        transition:background 150ms ease, box-shadow 150ms ease, transform 150ms cubic-bezier(.2,.75,.24,1);
      }
      button:hover { background:#ffffffa8; }
      button:active { transform:scale(.96); }
      button:focus-visible { outline:2px solid #487f83; outline-offset:1px; }
      button[aria-pressed=true] { background:#fefffc; color:#155c50; border-color:#d7e5df; box-shadow:0 1px 3px #24474f18; }
      #send { background:#206d63; color:#f6fdfc; box-shadow:inset 0 1px 0 #ffffff2b; }
      #send:hover { background:#2d7870; }
      #quit { padding:0; min-width:34px; font-size:21px; line-height:1; }
      #clear:disabled { opacity:.42; cursor:default; background:transparent; }
      #status { margin:0 4px; font-variant-numeric:tabular-nums; max-width:min(72vw,350px); overflow-wrap:anywhere; }
      #status[data-error] { color:#803e26; }
      #media { flex-basis:100%; display:flex; align-items:center; justify-content:center; flex-wrap:wrap; gap:4px; padding:4px 2px 0; border-bottom:1px solid #3355591e; }
      #media[hidden] { display:none; }
      #media-title { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; max-width:15ch; margin-inline:4px; }
      @media (max-width:520px) { #status { order:-1; text-align:center; flex-basis:100%; max-width:none; } }
      #media:not([hidden]) { animation:ufd-enter 180ms cubic-bezier(.2,.75,.24,1) both; }
      .outline.confirmed::before { animation:ufd-confirm 200ms cubic-bezier(.16,.8,.3,1) both; }
      @keyframes ufd-confirm { from { transform:scale(.7); } 70% { transform:scale(1.07); } }
      :host([data-ufd-still]) *, :host([data-ufd-still]) *::before, :host([data-ufd-still]) *::after {
        animation:none!important; transition:none!important;
      }
      @media (prefers-reduced-motion:reduce) { *, *::before, *::after { animation:none!important; transition:none!important; } }
  `);
  root.adoptedStyleSheets = [style];
  function make(tag, id, parent, attributes = {}, text = "") {
    const node = document.createElement(tag);
    node.id = id;
    for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
    if (text) node.textContent = text;
    parent.append(node);
    return node;
  }
  const button = (parent, id, title, attributes) => make("button", id, parent, {type:"button", ...attributes}, title);
  const surface = make("div", "surface", root, {"aria-hidden":"true"});
  const outlines = make("div", "outlines", root, {"aria-hidden":"true"});
  const marks = make("div", "marks", outlines);
  make("div", "area", outlines, {hidden:""});
  const frame = make("div", "frame", outlines, {hidden:""});
  const dock = make("div", "dock", root, {role:"toolbar", "aria-label":tr("pickerTitle", "UFD 网页框选")});
  const media = make("div", "media", dock, {role:"group", "aria-label":tr("videoSaveMode", "视频保存方式"), hidden:""});
  make("span", "media-title", media, {}, tr("video", "视频"));
  button(media, "original", tr("fullVideo", "完整视频"), {"aria-pressed":"true"});
  button(media, "original-audio", tr("originalAudio", "原声"), {"aria-pressed":"false"});
  button(media, "clip", tr("videoClip", "截取片段"), {"aria-pressed":"false", title:tr("clipInUfd", "在 UFD 中选择片段起止时间")});
  const modes = make("div", "switch", dock);
  button(modes, "browse", tr("browse", "浏览"), {"aria-pressed":"false"});
  button(modes, "select", tr("selectArea", "框选"), {"aria-pressed":"true"});
  const status = make("span", "status", dock, {role:"status"}, tr("dragBox", "在页面拖出选框"));
  button(dock, "clear", tr("clear", "清空"));
  if (!embedded) {
    button(dock, "send", tr("sendToUfd", "发送到 UFD"), {title:tr("sendSelection", "把当前可见画面和素材发送到配对的 UFD")});
    button(dock, "quit", "×", {"aria-label":tr("quitSelection", "退出框选"), title:tr("quitShortcut", "退出框选 (Esc)")});
  }
  document.documentElement.append(host);

  const get = id => root.getElementById(id);
  const selected = new Map();
  const formats = new Map();
  const formatIds = ["original", "original-audio", "clip"];
  const lifetime = new AbortController();
  const options = {signal: lifetime.signal};
  const limit = 96;
  const regionLimit = 240;
  let drag, tick, mediaFocus, area, browsing = false, sending = false;
  let scan, nativeMedia;
  function close() {
    lifetime.abort();
    cancelAnimationFrame(tick);
    host.remove();
    delete globalThis.ufdClosePicker;
  }
  globalThis.ufdClosePicker = close;

  function scanViewport() {
    const width = innerWidth, height = innerHeight;
    const rects = new WeakMap(), regions = [];
    const page = collectPageAssets((element, url) => {
      let boxes = rects.get(element);
      if (!boxes) {
        boxes = [];
        if (!element.checkVisibility || element.checkVisibility({opacityProperty:true, visibilityProperty:true})) {
          for (const rect of Array.from(element.getClientRects()).slice(0, 8)) {
            const bounds = pageRect(rect, element.ownerDocument.defaultView);
            if (!bounds) continue;
            const x = Math.max(0, bounds.left), y = Math.max(0, bounds.top);
            const w = Math.min(width, bounds.right) - x, h = Math.min(height, bounds.bottom) - y;
            if (w >= 3 && h >= 3) boxes.push({x, y, width:w, height:h});
          }
        }
        rects.set(element, boxes);
      }
      if (url) for (const rect of boxes) {
          if (regions.length === regionLimit) break;
          regions.push({url, ...rect});
        }
      return boxes.length > 0;
    }, nativeMedia);
    const assets = new Map(page.assets.map(asset => [asset.url, asset]));
    return {page, assets, width, height, regions:regions.filter(r => assets.has(r.url))};
  }

  function pageRect(rect, view) {
    let {left, top, right, bottom} = rect;
    while (view && view !== window) {
      const frame = view.frameElement;
      if (!frame || !frame.offsetWidth || !frame.offsetHeight) return null;
      const viewport = frame.getBoundingClientRect();
      const sx = viewport.width/frame.offsetWidth, sy = viewport.height/frame.offsetHeight;
      left = viewport.left + (Math.max(left, 0) + frame.clientLeft)*sx;
      top = viewport.top + (Math.max(top, 0) + frame.clientTop)*sy;
      right = viewport.left + (Math.min(right, view.innerWidth) + frame.clientLeft)*sx;
      bottom = viewport.top + (Math.min(bottom, view.innerHeight) + frame.clientTop)*sy;
      view = frame.ownerDocument.defaultView;
    }
    return view ? {left, top, right, bottom} : null;
  }
  const normalized = (r, width, height) => ({x:r.x/width, y:r.y/height, width:r.width/width, height:r.height/height});
  function place(element, {x, y, width, height}) {
    Object.assign(element.style, {left: x + "px", top: y + "px", width: width + "px", height: height + "px"});
  }
  function refresh(confirmed) {
    scan = scanViewport();
    const outlines = scan.regions.filter(r => selected.has(r.url)).map(rect => {
      const node = document.createElement("div");
      node.className = confirmed?.has(rect.url) ? "outline confirmed" : "outline";
      place(node, rect);
      return node;
    });
    marks.replaceChildren(...outlines);
  }
  function report(message, error = false) {
    status.textContent = message || (selected.size ? tr("selectedCount", "已选 {0} 项", selected.size) : area ? tr("areaSelected", "已圈出画面") : browsing ? tr("scrollAndPlay", "可滚动和播放网页") : tr("dragBox", "在页面拖出选框"));
    status.toggleAttribute("data-error", error);
    get("clear").disabled = selected.size === 0 && !area;
    get("area").hidden = !area || browsing;
    if (area) place(get("area"), {x:area.x*innerWidth, y:area.y*innerHeight, width:area.width*innerWidth, height:area.height*innerHeight});
    const asset = selected.get(mediaFocus);
    get("media").hidden = !asset;
    if (asset) {
      const title = asset.name || tr("selectedVideo", "选中视频");
      get("media-title").textContent = title;
      get("media-title").title = title;
      for (const id of formatIds) get(id).setAttribute("aria-pressed", (formats.get(mediaFocus) || "original") === id);
    }
  }
  function cancelDrag() {
    drag = undefined;
    frame.hidden = true;
    delete frame.dataset.size;
  }
  function scheduleRefresh() {
    cancelDrag();
    if (area) { area = undefined; report(); }
    if (!sending && selected.size && !tick) {
      tick = requestAnimationFrame(() => { tick = 0; refresh(); });
    }
  }
  function mode(browse) {
    cancelDrag();
    browsing = browse;
    surface.hidden = browse;
    get("browse").setAttribute("aria-pressed", browse);
    get("select").setAttribute("aria-pressed", !browse);
    refresh();
    report();
  }
  function dragged(event) {
    const x = Math.max(0, Math.min(scan.width, event.clientX));
    const y = Math.max(0, Math.min(scan.height, event.clientY));
    return {x:Math.min(x, drag.x), y:Math.min(y, drag.y), width:Math.abs(x-drag.x), height:Math.abs(y-drag.y)};
  }
  const contains = (r, x, y) => r.x <= x && x < r.x+r.width && r.y <= y && y < r.y+r.height;
  const overlaps = (r, b) => r.x < b.x+b.width && b.x < r.x+r.width && r.y < b.y+b.height && b.y < r.y+r.height;
  surface.addEventListener("pointerdown", event => {
    if (!event.isTrusted || !event.isPrimary || event.button !== 0 || sending) return;
    refresh();
    event.preventDefault();
    surface.setPointerCapture(event.pointerId);
    drag = {id:event.pointerId, x:event.clientX, y:event.clientY};
    place(frame, {x:drag.x-4, y:drag.y-4, width:8, height:8});
    frame.hidden = false;
  });
  surface.addEventListener("pointermove", event => {
    if (!drag || drag.id !== event.pointerId || !event.isTrusted || !event.isPrimary) return;
    if (!(event.buttons & 1)) { cancelDrag(); return; }
    const box = dragged(event);
    if (Math.max(box.width, box.height) < 5) {
      delete frame.dataset.size;
      place(frame, {x:drag.x-4, y:drag.y-4, width:8, height:8});
      return;
    }
    frame.dataset.size = Math.round(box.width) + " × " + Math.round(box.height);
    place(frame, box);
    frame.hidden = false;
  });
  surface.addEventListener("pointerup", event => {
    if (!drag || drag.id !== event.pointerId || !event.isTrusted || !event.isPrimary) return;
    const box = dragged(event);
    const click = Math.max(box.width, box.height) < 5;
    if (!click && box.width >= 5 && box.height >= 5)
      area = normalized(box, scan.width, scan.height);
    const hits = click
      ? scan.regions.filter(r => contains(r, event.clientX, event.clientY)).reduce((best, r) => !best || r.width*r.height < best.width*best.height ? r : best, null)
      : scan.regions.filter(r => overlaps(r, box));
    let full = false;
    const affected = new Set((click ? (hits ? [hits] : []) : hits).map(r => r.url));
    for (const url of affected) {
      if (selected.has(url)) {
        if (click) {
          selected.delete(url);
          formats.delete(url);
          if (mediaFocus === url)
            mediaFocus = [...selected.values()].findLast(asset => ["video", "playlist"].includes(asset.kind))?.url;
        }
      } else if (selected.size < limit) {
        const asset = scan.assets.get(url);
        selected.set(url, asset);
        if (["video", "playlist"].includes(asset.kind)) mediaFocus = url;
      } else full = true;
    }
    cancelDrag();
    refresh(affected);
    report(full ? tr("selectionLimit", "已选满 {0} 项", limit) : undefined);
  });
  // WebView2 can release mouse capture between the press and the first move
  // even while the pointer stays over the full-viewport selection surface.
  surface.addEventListener("lostpointercapture", event => {
    if (drag?.id === event.pointerId && event.pointerType !== "mouse") cancelDrag();
  });
  surface.addEventListener("pointerleave", event => {
    if (drag?.id === event.pointerId && !surface.hasPointerCapture(event.pointerId)) cancelDrag();
  });
  surface.addEventListener("pointercancel", event => {
    if (drag?.id === event.pointerId) cancelDrag();
  });
  window.addEventListener("blur", cancelDrag, options);
  window.addEventListener("scroll", scheduleRefresh, {...options, capture:true, passive:true});
  window.addEventListener("resize", scheduleRefresh, options);
  window.addEventListener("keydown", event => {
    if (event.key === "Escape" && event.isTrusted && !sending) {
      event.preventDefault();
      if (drag) cancelDrag();
      else if (embedded) mode(true);
      else close();
    }
  }, {...options, capture:true});
  for (const id of formatIds) {
    get(id).addEventListener("click", event => {
      if (!event.isTrusted || sending || !selected.has(mediaFocus)) return;
      if (id === "original") formats.delete(mediaFocus);
      else formats.set(mediaFocus, id);
      report(id === "clip" ? tr("clipTimes", "到 UFD 后可设定起止时间") : undefined);
    });
  }
  function read(additional = []) {
    const {page, width, height, regions} = scanViewport();
    const kept = new Map();
    let remaining = 53_000;
    for (const asset of [...selected.values(), ...additional, ...page.assets, ...collectPageAssets().assets]) {
      if (kept.has(asset.url)) continue;
      const size = JSON.stringify(asset).length * 3 + 1;
      if (kept.size === limit || size > remaining) continue;
      kept.set(asset.url, {asset, index:kept.size});
      remaining -= size;
    }
    if ([...selected.keys()].some(url => !kept.has(url)))
      throw new Error(tr("selectionTooLarge", "所选素材的链接太长，请减少选择后重试。"));
    page.assets = [...kept.values()].map(({asset}) => asset);
    return {
      page, width, height, area,
      regions:regions.filter(r => kept.has(r.url)).map(r => ({
        index:kept.get(r.url).index, ...normalized(r, width, height)
      })),
      selected:[...selected.keys()].map(url => kept.get(url).index),
      formats:[...formats].map(([url, kind]) => ({index:kept.get(url).index, kind}))
    };
  }
  if (embedded) {
    globalThis.ufdLivePicker = {
      read,
      sync(items, fallback) {
        nativeMedia = fallback;
        selected.clear();
        formats.clear();
        mediaFocus = undefined;
        for (const {asset, format} of items.slice(0, limit)) {
          selected.set(asset.url, asset);
          if (["video", "playlist"].includes(asset.kind)) {
            mediaFocus = asset.url;
            if (formatIds.includes(format) && format !== "original") formats.set(asset.url, format);
          }
        }
        refresh();
        report();
      },
      setReducedMotion(value) { host.toggleAttribute("data-ufd-still", value === true); },
      setVisible(visible) {
        if (visible) host.style.removeProperty("visibility");
        else host.style.setProperty("visibility", "hidden", "important");
      }
    };
    mode(true);
  }
  for (const [id, action] of Object.entries({
    browse: () => mode(true), select: () => mode(false), quit: close,
    clear: () => { selected.clear(); formats.clear(); area = undefined; mediaFocus = undefined; refresh(); report(); },
    send: async () => {
      sending = true;
      cancelDrag();
      host.style.setProperty("visibility", "hidden", "important");
      try {
        const painted = () => new Promise(resolve => requestAnimationFrame(resolve));
        await Promise.race([
          (async () => { await painted(); await painted(); })(),
          new Promise((_, reject) => setTimeout(() => reject(new Error(tr("keepPageVisible", "请保持当前网页可见，再发送一次。"))), 800))
        ]);
        const result = await chrome.runtime.sendMessage({type:"ufd-visual-page", ...read()});
        if (!result?.ok) throw new Error(result?.error || tr("sendFailed", "发送失败，请重试。"));
        close();
      } catch (error) {
        host.style.removeProperty("visibility");
        report(error.message, true);
      } finally { sending = false; }
    }
  })) {
    get(id)?.addEventListener("click", event => { if (event.isTrusted && !sending) action(); });
  }
  report();
})();
