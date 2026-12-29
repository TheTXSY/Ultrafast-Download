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
      :host::backdrop { pointer-events:none; background:transparent; }
      #surface, #outlines { position:fixed; inset:0; }
      #surface { pointer-events:auto; cursor:crosshair; user-select:none; touch-action:none; }
      #surface[hidden], [hidden] { display:none; }
      #outlines { pointer-events:none; }
      #frame, #area, #pending, #hover, .outline {
        box-sizing:border-box; position:absolute; border:1.5px solid #b3efe9; border-radius:8px;
        background:#83dbcf32; box-shadow:0 0 0 1px #163a3a9c,inset 0 0 0 1px #ffffff4f;
      }
      #frame { border-color:#dbfffa; background:#8cdccc36; box-shadow:0 0 0 1px #183e40b0,0 0 0 200vmax #112d333b; }
      #frame:not([data-size]) { background:#e4fff3; border-color:#33655c; border-radius:50%; box-shadow:0 0 0 3px #c9eee066; }
      #frame[data-size]::after { content:attr(data-size); position:absolute; left:4px; top:4px;
        padding:2px 7px; color:#fffef4; background:#274c47ed; border-radius:8px;
        white-space:nowrap; font:12px/1.5 system-ui,sans-serif; font-variant-numeric:tabular-nums; }
      #area { border:2px dashed #e0fffb; background:#bde9e412; box-shadow:0 0 0 1px #163a3ac4,inset 0 0 0 1px #163a3a88; }
      #hover { border-color:#d0f9ee; background:#bef9ec18; }
      #hover[data-label]::after {content:attr(data-label); position:absolute; left:5px; top:5px;
        border-radius:12px; padding:4px 10px; color:#e8fff7; background:#173e3ddd; font:600 12px/16px system-ui;}
      #quality { max-width:140px; padding:6px 8px; background:#e2efea; color:#1a504b; border:0; border-radius:13px; font:inherit; }
      #pending { border:2px solid #c6e6ff; background:#94ccff18; box-shadow:0 0 0 1px #183e55c4,inset 0 0 0 1px #183e5588; }
      #pending::after { content:"…"; position:absolute; top:5px; right:5px; padding:0 6px 4px;
        background:#234b61; color:#effaff; font:bold 14px/15px system-ui; border-radius:11px; }
      #hover:not([hidden]), #pending:not([hidden]) { animation:ufd-outline 120ms ease-out; }
      @keyframes ufd-outline { from { opacity:.35; } }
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
      #media[hidden], #group-pick[hidden] { display:none; }
      #group-pick {
        pointer-events:auto; position:fixed; max-width:min(86vw,300px); padding:6px 14px;
        white-space:nowrap; overflow:hidden; text-overflow:ellipsis; border-radius:24px;
        background:#f3fffbf2; border:1px solid #ffffffd9; color:#19584f;
        font:600 13px/1.35 system-ui,sans-serif; box-shadow:0 3px 16px #12292636,inset 0 -1px 1px #19584f15;
        backdrop-filter:blur(14px); animation:ufd-enter 170ms cubic-bezier(.2,.75,.24,1) both;
      }
      #group-pick:hover { background:#dffff7; }
      #hover { transition:left 95ms ease-out,top 95ms ease-out,width 95ms ease-out,height 95ms ease-out; }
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
  const hover = make("div", "hover", outlines, {hidden:""});
  const marks = make("div", "marks", outlines);
  const pendingBox = make("div", "pending", outlines, {hidden:""});
  make("div", "area", outlines, {hidden:""});
  const frame = make("div", "frame", outlines, {hidden:""});
  const dock = make("div", "dock", root, {role:"toolbar", "aria-label":tr("pickerTitle", "UFD 网页框选")});
  const media = make("div", "media", dock, {role:"group", "aria-label":tr("videoSaveMode", "视频保存方式"), hidden:""});
  make("span", "media-title", media, {}, tr("video", "视频"));
  button(media, "original", tr("fullVideo", "完整视频"), {"aria-pressed":"true"});
  button(media, "original-audio", tr("originalAudio", "原声"), {"aria-pressed":"false"});
  button(media, "clip", tr("videoClip", "截取片段"), {"aria-pressed":"false", title:tr("clipInUfd", "在 UFD 中选择片段起止时间")});
  const quality = make("select","quality",media,{"aria-label":tr("flowQuality","画质"),hidden:""});
  const modes = make("div", "switch", dock);
  button(modes, "browse", tr("browse", "浏览"), {"aria-pressed":"false"});
  button(modes, "select", tr("selectArea", "框选"), {"aria-pressed":"true"});
  const smartButton = button(dock,"smart",tr("flowSmart","智能框选"),{"aria-pressed":"true"});
  let smart = true;
  const status = make("span", "status", dock, {role:"status"}, tr("dragBox", "在页面拖出选框"));
  button(dock, "clear", tr("clear", "清空"));
  if (!embedded) {
    button(dock, "send", tr("sendToUfd", "发送到 UFD"), {title:tr("sendSelection", "把当前可见画面和素材发送到配对的 UFD")});
    button(dock, "quit", "×", {"aria-label":tr("quitSelection", "退出框选"), title:tr("quitShortcut", "退出框选 (Esc)")});
  }

  const get = id => root.getElementById(id);
  const groupPick = button(root, "group-pick", "", {hidden:""});
  let companions = [];
  const selected = new Map();
  let located;
  const formats = new Map();
  const formatIds = ["original", "original-audio", "clip"];
  const lifetime = new AbortController();
  const options = {signal: lifetime.signal};
  const limit = 96;
  const regionLimit = 240;
  let drag, tick, scrollTimer, mediaFocus, area, browsing = false, sending = false;
  let scan, nativeMedia, pending, watcher;
  // A maximum z-index still sits below native dialogs and fullscreen players.
  function mount() {
    const modal = CSS.supports("selector(:modal)") && document.querySelector("dialog:modal");
    const parent = modal || document.fullscreenElement || document.documentElement;
    if (host.parentNode !== parent) {
      parent.append(host);
      if (scan) scheduleRefresh();
    }
    if (host.showPopover && !host.matches(":popover-open")) {
      host.popover = "manual";
      try { host.showPopover(); } catch { host.removeAttribute("popover"); }
    }
  }
  document.addEventListener("fullscreenchange", mount, options);
  for (const event of ["toggle", "close"]) {
    document.addEventListener(event, e => {
      if (e.target.localName === "dialog") mount();
    }, {...options, capture:true});
  }
  function close() {
    lifetime.abort();
    waitForSource();
    cancelAnimationFrame(tick);
    clearTimeout(scrollTimer);
    host.remove();
    delete globalThis.ufdClosePicker;
  }
  globalThis.ufdClosePicker = close;

  function scanViewport(focus) {
    const width = innerWidth, height = innerHeight;
    const sidecars = new WeakMap();
    const rects = new WeakMap(), priority = [], others = [], targets = [];
    const scope = host.parentElement;
    function inScope(element) {
      if (scope === document.documentElement) return true;
      // Do not select a second player behind a dialog or fullscreen surface.
      for (let node = element; node;) {
        if (scope.contains(node)) return true;
        const tree = node.getRootNode();
        node = tree.nodeType === Node.DOCUMENT_FRAGMENT_NODE ? tree.host : node.ownerDocument.defaultView?.frameElement;
      }
      return false;
    }
    function boxesFor(element) {
      let boxes = rects.get(element);
      if (!boxes) {
        boxes = [];
        if (inScope(element) && (!element.checkVisibility || element.checkVisibility({opacityProperty:true, visibilityProperty:true}))) {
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
      return boxes;
    }
    const page = collectPageAssets((element, asset) => {
      const boxes = boxesFor(element);
      if (asset) for (const rect of boxes) {
        const group = located === asset.url || selected.has(asset.url) || focus?.(rect) || pending?.element === element ? priority : others;
        if (group.length < regionLimit) group.push({element, asset, url:asset.url, ...rect});
      }
      return boxes.length > 0;
    }, nativeMedia, (element, kind) => {
      for (const rect of boxesFor(element)) {
        if (targets.length < regionLimit) targets.push({element, kind, ...rect});
      }
    }, undefined, (owner,item) => {
      if (!sidecars.has(owner)) sidecars.set(owner, []);
      sidecars.get(owner).push(item);
    }, smart);
    // Keep the outline pinned to the chosen rendition on scroll or resize.
    for (const r of priority.concat(others)) {
      if (!isPlayer(r) || selected.has(r.url)) continue;
      const picked = sidecars.get(r.element)?.find(a => ["video","playlist"].includes(a.kind) && selected.has(a.url));
      if (picked) {
        sidecars.get(r.element).push(r.asset);
        r.asset = picked;
        r.url = picked.url;
      }
    }
    const regions = priority.concat(others).slice(0, regionLimit);
    const assets = new Map(regions.map(r => [r.url, r.asset]));
    page.assets = [...assets.values()];
    const linked = new Set(regions.filter(r => r.asset.kind !== "image").map(r => r.element));
    return {page, assets, width, height, regions, sidecars, targets:targets.filter(t => !linked.has(t.element))};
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
  function isPlayer(rect) {
    return rect.asset ? ["video", "audio", "playlist"].includes(rect.asset.kind)
      : ["video", "audio"].includes(rect.kind);
  }
  function choose(asset) {
    if (selected.size >= limit && !selected.has(asset.url)) return false;
    selected.set(asset.url, asset);
    if (["video", "playlist"].includes(asset.kind)) mediaFocus = asset.url;
    return true;
  }
  // Only observe the actual boxed player, never poll the page for a likely URL.
  function waitForSource(target) {
    watcher?.disconnect();
    watcher = undefined;
    if (pending) {
      pending.element.removeEventListener("loadedmetadata", retrySource);
      pending.element.removeEventListener("loadstart", retrySource);
    }
    pending = target;
    if (!target || !isPlayer(target)) return;
    const {element} = target;
    element.addEventListener("loadedmetadata", retrySource);
    element.addEventListener("loadstart", retrySource);
    watcher = new MutationObserver(retrySource);
    watcher.observe(element, {subtree:true, childList:true, attributes:true,
      attributeFilter:["src","data-src","data-hls","data-dash","data-manifest","data-video-url","data-audio-url","data-hls-url","data-dash-url","data-manifest-url"]});
  }
  function retrySource() {
    if (pending && !drag && !sending) scheduleRefresh();
  }
  function resolvePending() {
    if (!pending) return;
    if (!pending.element.isConnected) { waitForSource(); return; }
    const matches = scan.regions.filter(r => r.element === pending.element && isPlayer(r));
    if (matches.length === 1 && choose(matches[0].asset)) waitForSource();
  }
  function refresh() {
    hover.hidden = true;
    if (browsing && !selected.size && !pending) {
      scan = undefined;
      marks.replaceChildren();
      pendingBox.hidden = true;
      delete pendingBox.dataset.kind;
      return;
    }
    scan = scanViewport();
    resolvePending();
    paint();
  }
  function paint(confirmed) {
    const target = pending && scan.targets.find(t => t.element === pending.element);
    pendingBox.hidden = !target || browsing;
    if (target) {
      pendingBox.dataset.kind = target.kind;
      place(pendingBox, target);
    } else delete pendingBox.dataset.kind;
    const outlines = scan.regions.filter(r => selected.has(r.url) || located === r.url).map(rect => {
      const node = document.createElement("div");
      node.className = located === rect.url || confirmed?.has(rect.url) ? "outline confirmed" : "outline";
      place(node, rect);
      return node;
    });
    marks.replaceChildren(...outlines);
  }
  // Offer only directly associated sidecars or visible siblings in a declared
  // gallery. Never silently add a page-wide suggestion to the user's basket.
  function offerGroup(hit) {
    groupPick.hidden = true;
    companions = [];
    if (!hit?.asset || !selected.has(hit.url) || browsing || innerWidth < 220) return;
    const pictures = hit.asset.kind === "image";
    const selector = "[data-gallery], .gallery, [role=list], [class*=gallery i], [class*=album i]";
    const group = pictures && hit.element.closest(selector);
    const candidates = group ? scan.regions.filter(r => r.asset.kind === "image" &&
        r.element.closest(selector) === group).map(r => r.asset) : (scan.sidecars.get(hit.element) || []).filter(a => !["video","playlist"].includes(a.kind));
    const unique = new Map(candidates.filter(a => !selected.has(a.url)).map(a => [a.url,a]));
    companions = [...unique.values()];
    if (!companions.length || companions.length + selected.size > limit) return;
    groupPick.textContent = pictures ? tr("selectAlbum", "同组图片 +{0}", companions.length)
      : tr("selectSidecars", "字幕与封面 +{0}", companions.length);
    groupPick.title = companions.slice(0, 6).map(item => item.name || new URL(item.url).pathname.split("/").pop()).join("\n");
    groupPick.hidden = false;
    const w = groupPick.offsetWidth, h = groupPick.offsetHeight;
    const y = hit.y >= h + 14 ? hit.y - h - 6 : hit.y + hit.height + 6;
    const x = Math.max(8, Math.min(innerWidth - w - 8, hit.x + (hit.width-w)/2));
    const bottom = Math.min(innerHeight, dock.getBoundingClientRect().top);
    if (y + h >= bottom - 4) { groupPick.hidden = true; return; }
    Object.assign(groupPick.style, {left:x + "px", top:y + "px"});
  }
  groupPick.addEventListener("click", event => {
    if (!event.isTrusted || groupPick.hidden || sending || browsing) return;
    const picked = new Set();
    for (const asset of companions) if (choose(asset)) picked.add(asset.url);
    paint(picked);
    report();
  }, options);
  let versions = [];
  function showVersions(asset) {
    const hit = scan?.regions.find(r => r.url === asset.url);
    const others = (hit && scan.sidecars.get(hit.element)) || [];
    versions = [...new Map([asset,...others].filter(a => ["video","playlist"].includes(a.kind))
      .map(a => [a.url,a])).values()];
    quality.hidden = versions.length < 2;
    if (quality.hidden) return;
    quality.replaceChildren(...versions.map((a,i) => {
      const option = document.createElement("option");
      option.textContent = a.context?.detail || new URL(a.url).pathname.split("/").pop() || String(i+1);
      option.value = String(i);
      return option;
    }));
  }
  quality.addEventListener("change", event => {
    if (!event.isTrusted || sending || browsing || !selected.has(mediaFocus)) return;
    const next = versions[quality.selectedIndex];
    if (!next || next.url === mediaFocus) return;
    const format = formats.get(mediaFocus);
    selected.delete(mediaFocus);
    formats.delete(mediaFocus);
    choose(next);
    if (format) formats.set(next.url,format);
    refresh();
    report();
  },options);
  smartButton.addEventListener("click",event => {
    if (!event.isTrusted || sending) return;
    smart = !smart;
    smartButton.setAttribute("aria-pressed",smart);
    smartButton.textContent = smart ? tr("flowSmart","智能框选") : tr("flowAll","全部");
    refresh();
    report();
  },options);
  function report(message, error = false) {
    groupPick.hidden = true;
    companions = [];
    if (embedded) globalThis.ufdLivePicker?.signal?.();
    if (!message && pending && !browsing)
      message = isPlayer(pending) ? tr("playerPending", "已框住播放器，暂未确定来源。可先播放或查看素材列表")
        : tr("surfaceSelected", "已框住画面，未找到可直接下载的文件");
    status.textContent = message || (selected.size ? tr("selectedCount", "已选 {0} 项", selected.size) : area ? tr("areaSelected", "已圈出画面") : browsing ? tr("scrollAndPlay", "可滚动和播放网页") : tr("dragBox", "在页面拖出选框"));
    status.toggleAttribute("data-error", error);
    get("clear").disabled = selected.size === 0 && !area && !pending;
    get("area").hidden = !area || browsing;
    if (area) place(get("area"), {x:area.x*innerWidth, y:area.y*innerHeight, width:area.width*innerWidth, height:area.height*innerHeight});
    const asset = !pending && selected.get(mediaFocus);
    get("media").hidden = !asset;
    if (asset) {
      showVersions(asset);
      const title = asset.name || tr("selectedVideo", "选中视频");
      get("media-title").textContent = title;
      get("media-title").title = title;
      for (const id of formatIds) get(id).setAttribute("aria-pressed", (formats.get(mediaFocus) || "original") === id);
    }
  }
  function cancelDrag() {
    if (drag && surface.hasPointerCapture(drag.id)) surface.releasePointerCapture(drag.id);
    drag = undefined;
    frame.hidden = true;
    delete frame.dataset.size;
  }
  function scheduleRefresh(event) {
    groupPick.hidden = true;
    if (sending || drag) return;
    if (event) {
      // Invalidate a fixed crop only when its contents could have moved.
      const scroller = event.target;
      const viewport = scroller === document || scroller === window;
      if (area && (viewport || (scroller.getBoundingClientRect && overlaps(scroller.getBoundingClientRect(), {
        x:area.x*innerWidth, y:area.y*innerHeight, width:area.width*innerWidth, height:area.height*innerHeight
      })))) {
        area = undefined;
        report();
      }
      if (browsing && !selected.size && !pending) return;
      // Wait for scrolling to settle instead of crawling on every scroll frame.
      if (viewport) hover.hidden = true;
      clearTimeout(scrollTimer);
      scrollTimer = setTimeout(scheduleRefresh, 90);
      return;
    }
    if (tick) return;
    tick = requestAnimationFrame(() => {
      tick = 0;
      if (drag || sending) return;
      const waiting = pending;
      refresh();
      if (waiting !== pending) report();
    });
  }
  function mode(browse) {
    cancelDrag();
    browsing = browse;
    mount();
    surface.hidden = smartButton.hidden = browse;
    get("browse").setAttribute("aria-pressed", browse);
    get("select").setAttribute("aria-pressed", !browse);
    refresh();
    report();
  }
  function dragged(event) {
    const x = Math.max(0, Math.min(innerWidth, event.clientX));
    const y = Math.max(0, Math.min(innerHeight, event.clientY));
    return {x:Math.min(x, drag.x), y:Math.min(y, drag.y), width:Math.abs(x-drag.x), height:Math.abs(y-drag.y)};
  }
  const contains = (r, x, y) => r.x <= x && x < r.x+r.width && r.y <= y && y < r.y+r.height;
  const overlaps = (r, b) => r.x < b.x+b.width && b.x < r.x+r.width && r.y < b.y+b.height && b.y < r.y+r.height;
  function pick(box, click) {
    const x = box.x + box.width/2, y = box.y + box.height/2;
    const hits = scan.regions.concat(scan.targets).filter(r => click ? contains(r, x, y) : overlaps(r, box));
    const smallest = items => items.reduce((best, r) => !best || r.width*r.height < best.width*best.height ? r : best, null);
    // A player often has a cover image, an overlay canvas and many tiny buttons.
    // A box centred inside one player picks that player, not the overlaid graphics.
    const players = hits.filter(isPlayer);
    const player = smallest(players.filter(r => contains(r, x, y)));
    const inside = r => r && box.width <= r.width*1.25 && box.height <= r.height*1.25;
    if (player && (click || (players.length === 1 && inside(player)))) return [player];
    const opaque = smallest(hits.filter(r => r.kind === "iframe" && contains(r, x, y)));
    if (inside(opaque)) return [opaque];
    if (click) {
      const hit = smallest(hits);
      return hit ? [hit] : [];
    }
    if (!smart) return hits;
    const relevant = hits.filter(r => {
      if (isPlayer(r) || r.asset?.kind === "file") return true;
      if (r.asset?.kind === "image" && (Math.min(r.width,r.height) < 22 ||
          r.element.closest?.('[aria-hidden="true"],[role="presentation"],[role="none"],button'))) return false;
      const w = Math.min(r.x+r.width,box.x+box.width) - Math.max(r.x,box.x);
      const h = Math.min(r.y+r.height,box.y+box.height) - Math.max(r.y,box.y);
      return w*h >= .25 * Math.min(r.width*r.height,box.width*box.height);
    });
    return relevant.length ? relevant : hits;
  }
  const capture = {...options, capture:true};
  // The closed shadow tree retargets both toolbar and surface events to host.
  const onSurface = event => event.target === host && root.elementFromPoint(event.clientX, event.clientY) === surface;
  window.addEventListener("pointerdown", event => {
    if (browsing || sending || !event.isTrusted || !event.isPrimary || event.button !== 0 ||
        !onSurface(event)) return;
    event.preventDefault();
    event.stopPropagation();
    hover.hidden = true;
    try { surface.setPointerCapture(event.pointerId); } catch { /* Keep tracking in the window. */ }
    groupPick.hidden = true;
    drag = {id:event.pointerId, x:event.clientX, y:event.clientY};
    delete frame.dataset.size;
    place(frame, {x:drag.x-4, y:drag.y-4, width:8, height:8});
    frame.hidden = false;
  }, capture);
  window.addEventListener("pointermove", event => {
    if (browsing || sending || !event.isTrusted || !event.isPrimary) return;
    if (!drag) {
      const [hit] = scan && !event.buttons && onSurface(event)
        ? pick({x:event.clientX, y:event.clientY, width:0, height:0}, true) : [];
      hover.hidden = !hit || selected.has(hit.url) || hit.element === pending?.element;
      if (!hover.hidden) {
        place(hover, hit);
        const image = hit.asset?.kind === "image" && hit.element.localName === "img";
        if (image && smart && hit.width > 92 && hit.height > 42 && hit.url !== hit.element.currentSrc)
          hover.dataset.label = tr("flowOriginal","原图");
        else delete hover.dataset.label;
      }
      return;
    }
    if (drag.id !== event.pointerId) return;
    event.stopPropagation();
    if (!(event.buttons & 1)) { cancelDrag(); return; }
    const box = dragged(event);
    if (Math.max(box.width, box.height) < 5) {
      delete frame.dataset.size;
      place(frame, {x:drag.x-4, y:drag.y-4, width:8, height:8});
      return;
    }
    const n = scan && new Set(pick(box,false).map(hit => hit.url).filter(Boolean)).size;
    frame.dataset.size = Math.round(box.width) + " × " + Math.round(box.height) +
      (n ? "   ·   " + n + " " + tr("flowCount","项") : "");
    place(frame, box);
    frame.hidden = false;
  }, capture);
  window.addEventListener("pointerup", event => {
    if (!drag || drag.id !== event.pointerId || !event.isTrusted || !event.isPrimary) return;
    event.stopPropagation();
    const box = dragged(event);
    cancelDrag();
    const click = Math.max(box.width, box.height) < 5;
    if (box.width >= 5 && box.height >= 5) area = normalized(box, innerWidth, innerHeight);
    // Use the current layout at release. Never block the first drag frame on a crawl.
    waitForSource();
    report();
    scan = scanViewport(r => click ? contains(r, box.x, box.y) : overlaps(r, box));
    const hits = pick(box, click);
    const waiting = hits.find(r => !r.url && isPlayer(r)) || (hits.some(r => r.url) ? undefined : hits[0]);
    if (waiting) {
      if (click) area = normalized(waiting, scan.width, scan.height);
      waitForSource(waiting);
    }
    const affected = new Set(hits.map(r => r.url).filter(Boolean));
    let full = false;
    for (const url of affected) {
      located = undefined;
      if (selected.has(url)) {
        if (click) {
          selected.delete(url);
          formats.delete(url);
          if (mediaFocus === url)
            mediaFocus = [...selected.values()].findLast(asset => ["video", "playlist"].includes(asset.kind))?.url;
        }
      } else if (!choose(scan.assets.get(url))) full = true;
    }
    paint(affected);
    report(full ? tr("selectionLimit", "已选满 {0} 项", limit) : undefined);
    if (!full && !waiting && hits.length === 1) offerGroup(hits[0]);
  }, capture);
  // WebView2 can release capture between the press and the first move.
  // Continue in the window across toolbar edges, until a real cancellation.
  window.addEventListener("pointercancel", event => {
    if (drag?.id === event.pointerId) cancelDrag();
  }, capture);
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
    scan = scanViewport();
    if (pending) { resolvePending(); paint(); report(); }
    const {page, width, height, regions} = scan;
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
    // Only a dirty bit crosses this isolated-world binding. No form data or page messages.
    let dirtyTimer, lastSignal = 0, enabled = true;
    function signal() {
      if (!enabled || dirtyTimer || typeof globalThis.ufdAssetsChanged !== "function") return;
      dirtyTimer = setTimeout(() => {
        dirtyTimer = undefined;
        if (!enabled) return;
        lastSignal = performance.now();
        globalThis.ufdAssetsChanged("");
      }, Math.max(240, 1100 - (performance.now() - lastSignal)));
    }
    const sources = ["data-video-url","data-audio-url","data-hls","data-dash","data-manifest",
      "data-hls-url","data-dash-url","data-manifest-url","data-download-url","data-download",
      "data-attachment-url","data-file-url","data-image-url","data-subtitle-url","data-file",
      "data-href","data-url","data-original","data-original-src","data-lazy-src","data-src","data-srcset","data-lazy-srcset","data-poster","data-quality",
      ...((globalThis.ufdSiteRules ?? []).some(rule => rule.attribute.startsWith("json:"))
        ? ["data-setup","data-jwplayer","data-sources","data-player-config","data-plyr-config"] : []),
      ...(globalThis.ufdSiteRules ?? []).map(rule => rule.attribute).filter(a => a.startsWith("data-"))];
    const candidates = ["img","video","audio","source","track","picture","a[href]","area[href]",
      "iframe","object","embed","link[as]","model-viewer","video-js","amp-video","amp-audio","mux-player","media-player",
      ...sources.map(name => "[" + name + "]")].join(",");
    // Keep a bounded set of the most recently changed elements. Only their current
    // URLs are used on the next scan, so a recycled feed row cannot keep a stale URL.
    const recent = new Set();
    function touch(node) {
      if (node.nodeType !== 1 || node === host) return false;
      recent.delete(node);
      recent.add(node);
      if (recent.size > 32) recent.delete(recent.values().next().value);
      return true;
    }
    const changes = new MutationObserver(records => {
      if (!enabled) return;
      let dirty = records.length > 64;
      for (let i = Math.max(0, records.length - 64); i < records.length; ++i) {
        const r = records[i];
        if (r.type === "attributes") {
          if (r.attributeName.startsWith("data-") || r.target.matches(candidates) || r.target.localName === "a")
            dirty = touch(r.target) || dirty;
          continue;
        }
        for (const nodes of [r.addedNodes, r.removedNodes]) {
          if (nodes.length > 32) dirty = true;
          for (let j = Math.max(0, nodes.length - 32); j < nodes.length; ++j) {
            const node = nodes[j];
            if (node.nodeType !== 1 || node === host) continue;
            if (node.matches(candidates)) {
              if (node.isConnected) touch(node);
              dirty = true;
            } else if (!dirty && node.querySelector(candidates)) dirty = true;
          }
        }
      }
      if (dirty) signal();
    });
    function observe(value) {
      enabled = value;
      changes.disconnect();
      if (!enabled) recent.clear();
      if (enabled) {
        changes.observe(document, {subtree:true, childList:true,
          attributeFilter:["src","href","poster","srcset","imagesrcset","download","data","data-filename","type",...sources]});
        signal();
      }
    }
    for (const event of ["loadedmetadata","play","scrollend","pageshow","popstate"])
      document.addEventListener(event, signal, {capture:true, signal:lifetime.signal});
    observe(true);
    globalThis.ufdLivePicker = {
      read,
      // Explicit local export only. Never add article text to live(), read()
      // or any other observer/extension message.
      selectionText() {
        if (!area || browsing || sending || !document.body) return "";
        const rect = {x:area.x*innerWidth,y:area.y*innerHeight,width:area.width*innerWidth,height:area.height*innerHeight};
        const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        const range = new Range(), lines = [];
        let length = 0, visited = 0, probes = 0, last;
        for (let node; ++visited <= 12000 && (node = walk.nextNode());) {
          const el = node.parentElement;
          if (!el || el.isContentEditable || !node.length || el.closest(
            "input,textarea,form,select,button,script,style,noscript,template,[hidden],[aria-hidden=true],[role=textbox]")) continue;
          if (!overlaps(el.getBoundingClientRect(), rect) ||
              el.checkVisibility && !el.checkVisibility({opacityProperty:true,visibilityProperty:true})) continue;
          range.selectNodeContents(node);
          if (![...range.getClientRects()].some(r => overlaps(r,rect))) continue;
          const parent = el.closest("p,li,h1,h2,h3,h4,h5,h6,blockquote,div,pre,section,article,tr") || el;
          let line = "";
          for (const m of node.data.matchAll(/[a-zA-Z0-9_]+|\s+|./gu)) {
            if (++probes > 28000) return "";
            if (/^\s/u.test(m[0])) { if (line) line += " "; continue; }
            range.setStart(node,m.index);
            range.setEnd(node,m.index+m[0].length);
            const box = range.getBoundingClientRect();
            const x = box.x+box.width/2, y = box.y+box.height/2;
            if (box.width <= 0 || box.height <= 0 || !contains(rect,x,y)) continue;
            // Ignore our own overlay and skip text behind another page element.
            const hit = document.elementsFromPoint(x,y).find(item => item !== host);
            if (hit === el) line += m[0];
          }
          if (!line.trim()) continue;
          length += line.length+1;
          if (length > 24000) return "";
          if (last === parent) lines[lines.length-1] += " " + line.trim();
          else lines.push(line.trim());
          last = parent;
        }
        return lines.join("\n");
      },
      signal, observe,
      live(additional = []) {
        for (const node of recent) if (!node.isConnected) recent.delete(node);
        const updated = new Map();
        const page = collectPageAssets(undefined, nativeMedia, undefined, (element, item) => {
          if (recent.has(element) && updated.size < 32 && !updated.has(item.url)) updated.set(item.url, item);
        });
        const unique = new Map();
        let bytes = 53000;
        for (const item of [...selected.values(), ...additional, ...updated.values(), ...page.assets]) {
          if (unique.size === limit) break;
          if (unique.has(item.url)) continue;
          const size = 3 * JSON.stringify(item).length + 1;
          if (size > bytes) continue;
          bytes -= size;
          unique.set(item.url, item);
        }
        page.assets = [...unique.values()];
        return {page, selected:page.assets.flatMap((item, i) => selected.has(item.url) ? [i] : [])};
      },
      toggle(asset, value) {
        if (!value) {
          selected.delete(asset.url);
          formats.delete(asset.url);
          if (mediaFocus === asset.url) mediaFocus = undefined;
        } else if (!choose(asset)) return false;
        refresh();
        report();
        return true;
      },
      resetPage() {
        recent.clear();
        located = nativeMedia = area = mediaFocus = undefined;
        waitForSource();
        selected.clear();
        formats.clear();
        refresh();
        report();
      },
      locate(url) {
        let match;
        collectPageAssets((element, asset) => {
          if (!match && asset?.url === url && element.getClientRects().length) match = element;
          return !!match;
        }, nativeMedia);
        if (!match) return false;
        located = url;
        match.scrollIntoView({block:"center", inline:"nearest",
          behavior:host.hasAttribute("data-ufd-still") ? "instant" : "smooth"});
        mode(false);
        refresh();
        return true;
      },
      sync(items, fallback) {
        located = undefined;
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
  }
  mode(embedded);
  for (const [id, action] of Object.entries({
    browse: () => mode(true), select: () => mode(false), quit: close,
    clear: () => { located = undefined; waitForSource(); selected.clear(); formats.clear(); area = undefined; mediaFocus = undefined; refresh(); report(); },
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
})();
