// Chrome runs this function in the active tab's isolated world.
function collectPageAssets(visual, nativeMedia, target, prioritize, attach, original = true) {
  const assets = new Map();
  // Keep the picker and Rust discovery suffixes in sync (checked in formats.rs).
  const kinds = {
    playlist: /\.(m3u8|mpd)$/i,
    video: /\.(3g2|3gp|3gpp|3gpp2|asf|av1|avi|divx|dv|f4v|flv|h264|h265|h266|hevc|ivf|m2p|m2t|m2ts|m2v|m4v|mjpeg|mjpg|mk3d|mkv|mov|mp4|mpe|mpeg|mpegts|mpg|mpv|mts|mxf|nut|ogm|ogv|qt|rm|rmvb|ts|vob|vvc|webm|wmv|y4m)$/i,
    audio: /\.(aac|aacp|aax|ac3|ac4|adts|aif|aifc|aiff|alac|amr|ape|au|awb|bwf|caf|dff|dsf|dts|dtsma|eac3|flac|it|m4a|m4b|m4p|m4r|mid|midi|mka|mod|mp1|mp2|mp3|mp4a|mpc|oga|ogg|oma|opus|ra|rf64|s3m|snd|spx|tak|tta|voc|wav|weba|wma|wv|xm)$/i,
    image: /\.(apng|arw|avif|avifs|bmp|cr2|cr3|cur|dds|dng|exr|gif|hdr|heic|heif|hif|icns|ico|j2k|jfif|jp2|jpe|jpeg|jpg|jph|jxl|jxr|nef|nrw|orf|pam|pbm|pcx|pef|pgm|png|pnm|ppm|qoi|raf|rw2|sr2|srw|svg|svgz|tga|tif|tiff|webp|x3f|xbm|xpm)$/i,
    file: /\.(ass|bcc|dfxp|itt|json3|lrc|mks|sami|sbv|scc|smi|srt|ssa|sub|sup|ttml|vtt|webvtt|azw|azw3|bib|cbr|cbz|chm|djvu|doc|docm|docx|dot|dotx|eml|enex|epub|fb2|ics|key|kfx|markdown|md|mm|mobi|msg|numbers|odf|odg|odp|ods|odt|one|opml|oxps|pages|pdf|pot|potx|pps|ppsx|ppt|pptm|pptx|ps|rst|rtf|tex|txt|vcf|xls|xlsb|xlsm|xlsx|xltx|xmind|xps|bdf|eot|fnt|fon|otc|otf|pcf|pfa|pfb|pfm|ttc|ttf|woff|woff2|3dm|3ds|3mf|abc|abr|aep|afdesign|afphoto|afpub|ai|ase|aseprite|basis|blend|c4d|cdr|clip|cube|dae|drawio|drp|dwg|dxf|eps|fbx|fcpxml|fig|glb|gltf|godot|idml|ifc|iges|igs|indd|kra|ktx|ktx2|las|laz|lottie|lut|ma|max|mb|mogrt|mtl|obj|ply|procreate|prproj|psb|psd|psdt|riv|rvt|sketch|skp|ora|spine|step|stl|stp|unitypackage|usd|usda|usdc|usdz|vdb|vsd|vsdx|xcf|xd|ztl|caffemodel|ckpt|ggml|gguf|keras|mlmodel|mlmodelc|mlpackage|model|msgpack|onnx|params|pb|pt|pth|safetensors|tflite|arff|arrow|avro|csv|db|dbf|dta|feather|fits|geojson|gpx|h5|hdf5|json|jsonl|kml|kmz|log|mat|mbtiles|mol|nc|ndjson|ndx|npy|npz|orc|parquet|pcap|pickle|pkl|proto|rdata|rds|sav|sdf|shp|sql|sqlite|sqlite3|toml|topojson|tsv|xml|yaml|yml|7z|ace|arj|br|bz|bz2|cab|cpio|ear|gz|img|iso|jar|lz|lz4|lzma|lzo|ova|ovf|qcow2|rar|tar|tarball|tbz2|tgz|torrent|txz|tzst|vhd|vhdx|vmdk|war|xz|zip|zst|zstd|aab|apk|apks|appimage|appx|appxbundle|crx|deb|dll|dmg|dylib|exe|flatpak|flatpakref|ipa|msi|msix|msixbundle|msp|nupkg|pkg|rpm|snap|so|vsix|wasm|whl|xapk|xpi|asc|bash|bat|c|cc|cmd|cpp|cs|css|dart|diff|go|h|hpp|ipynb|java|js|jsx|kt|less|lua|md5|mjs|patch|pl|ps1|py|r|rb|rs|sass|scala|scss|sh|sha1|sha256|sha512|sig|swift|tsx|vue|bin|dat|m4s|raw)$/i,
  };
  let remaining = 53_000;
  const roots = [document];
  const renderable = [];
  const documents = new Set(roots);
  let visited = 0;
  for (const root of roots) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let element; visited < 18_000 && roots.length < 64 && (element = walker.nextNode()); visited++) {
      if (element.shadowRoot) roots.push(element.shadowRoot);
      if (element.localName === "iframe" && element.contentDocument && !documents.has(element.contentDocument)) {
        documents.add(element.contentDocument);
        roots.push(element.contentDocument);
      }
      if (visual && renderable.length < 4000 && element instanceof (element.ownerDocument.defaultView?.HTMLElement ?? HTMLElement))
        renderable.push(element);
    }
    if (visited === 18_000 || roots.length === 64) break;
  }
  function* elements(selector, limit) {
    for (const root of roots) {
      for (const element of root.querySelectorAll(selector)) {
        if (limit-- === 0) return;
        yield element;
      }
    }
  }
  function address(raw, base) {
    if (!raw || raw.length > 8192) return null;
    try {
      const url = new URL(raw, base);
      if (!/^https?:$/.test(url.protocol) || url.username || url.password || url.href.length > 8192) return null;
      // Signed media URLs may be valid, but never forward explicit login responses.
      if (url.search) {
        const keys = new Set(Array.from(url.searchParams.keys(), key => key.toLowerCase()));
        if ((keys.has("code") && keys.has("state")) || ["access_token", "id_token", "refresh_token",
            "oauth_verifier", "samlresponse", "password", "authorization"].some(key => keys.has(key))) return null;
      }
      url.hash = "";
      return url;
    } catch { return null; }
  }
  function mimeKind(type) {
    const mime = type?.split(";", 1)[0].trim().toLowerCase();
    if (["application/vnd.apple.mpegurl", "application/x-mpegurl", "application/mpegurl",
      "audio/mpegurl", "audio/x-mpegurl", "application/dash+xml", "video/vnd.mpeg.dash.mpd"].includes(mime)) return "playlist";
    if (mime?.startsWith("video/")) return "video";
    if (mime?.startsWith("audio/")) return "audio";
    if (mime?.startsWith("image/")) return "image";
    if (/^(?:font\/|model\/|application\/(?:pdf|zip|gzip|x-tar|x-7z-compressed|msword|x-subrip|ttml\+xml|epub\+zip|vnd\.(?:ms-|openxmlformats-|oasis\.opendocument|apache\.parquet))|text\/(?:csv|vtt|markdown|tab-separated-values|calendar))/.test(mime)) return "file";
  }
  function add(raw, hint, name, element, mark = true) {
    const variant = element?.localName === "source" && ["video", "playlist"].includes(hint);
    const sidecar = visual && !mark && attach && (variant || element?.localName === "track" ||
      (element?.localName === "video" && hint === "image"));
    if (visual && (!element || !mark && !sidecar)) return false;
    const url = address(raw, element?.baseURI || document.baseURI);
    if (!url) return false;
    const identify = path => Object.keys(kinds).find(kind => kinds[kind].test(path));
    let detected = identify(url.pathname);
    if (!detected && url.search) {
      const file = ["filename","file_name","download","attachment","file"]
        .map(key => url.searchParams.get(key)).find(s => s && s.length <= 255 && !/[\\/?#]/.test(s) && identify(s));
      if (file) { detected = identify(file); name ||= file; }
    }
    const kind = detected === "playlist" || hint === "playlist" ? "playlist"
      : hint === "audio" && detected === "video" ? "audio" : detected === "file" ? hint ?? detected : detected ?? hint;
    if (!kind) return false;
    const item = { url: url.href, kind, name: name?.slice(0, 240) };
    const owner = element?.closest?.(playerSelector);
    const player = owner && playerIds.get(owner);
    const region = element?.closest?.("[class*=recommend i], [class*=related i], [data-section=recommended i]");
    const episode = element?.closest?.("[class*=episode i], [class*=collection i], [class*=playlist i]");
    const role = region ? "related" : element?.localName === "track" ? "subtitles"
      : kind === "image" && owner ? "cover" : episode ? "collection"
      : kind === "audio" ? "audio" : player && (kind === "video" || kind === "playlist")
        ? owner === primary ? "main" : "collection" : null;
    if (role) {
      const detail = ["label","srclang","data-quality","res","size","data-res","data-height"]
        .map(key => element?.getAttribute?.(key)).find(Boolean)?.slice(0, 48);
      item.context = {role, player, detail};
    }
    // Hit testing has a separate rectangle budget. The picker applies the
    // transfer limits only after it knows what the user actually selected.
    if (sidecar) { if (owner) attach(owner, item); return false; }
    if (visual) return visual(element, item);
    if (element && prioritize) prioritize(element, item);
    if (assets.has(url.href)) return true;
    if (assets.size >= 96) return false;
    // Allow three UTF-8 bytes per code unit after JSON escaping.
    const size = JSON.stringify(item).length * 3 + 1;
    if (size > remaining) return false;
    remaining -= size;
    assets.set(url.href, item);
    return true;
  }

  const players = [...elements("video, audio", 200)];
  const custom = [...elements("video-js,amp-video,amp-audio,mux-player,media-player", 200)];
  const playerSelector = "video,audio,video-js,amp-video,amp-audio,mux-player,media-player";
  const playerIds = new Map([...players,...custom].map((p, i) => [p, i + 1]));
  let primary, best = -Infinity;
  for (const p of playerIds.keys()) {
    if (p.localName.endsWith("audio") || p.closest?.("[class*=recommend i],[class*=related i],[class*=episode i],[class*=collection i],[class*=playlist i]")) continue;
    const width = Number(p.getAttribute("width"));
    const score = (p.closest?.("article,main") ? 5 : 0) - (p.closest?.("aside,nav,footer") ? 8 : 0)
      + (p.hasAttribute("controls") ? 3 : 0) + (p.hasAttribute("poster") ? 1 : 0)
      - (p.hidden || p.getAttribute("aria-hidden") === "true" ? 16 : 0)
      - (p.hasAttribute("muted") && p.hasAttribute("loop") ? 4 : 0)
      + (width >= 640 ? 3 : width > 0 && width <= 240 ? -5 : 0);
    if (score > best) { best = score; primary = p; }
  }
  // Only the trusted host sets these in WebView2's isolated world.
  const packs = globalThis.ufdSiteRules ?? [];
  if (packs.length) {
    const data = new Map(), fields = new Map();
    const matches = (rule, node) => {
      const hostname = node.ownerDocument.location.hostname;
      return rule.host === "*" || rule.host === hostname || hostname.endsWith("." + rule.host);
    };
    for (const rule of packs) {
      if (/^data-[a-z0-9-]{1,43}$/.test(rule.attribute)) data.set(rule.attribute, rule);
      else if (/^(json|meta|link):[a-zA-Z0-9_.:-]{1,64}$/.test(rule.attribute)) fields.set(rule.attribute, rule);
    }
    function offer(element, rule, raw) {
      if (!rule || !matches(rule, element) || typeof raw !== "string" || raw.length > 8192) return;
      const value = raw.trim();
      if (!/[/.]/.test(value) || /^[#?]/.test(value) || /[\\{}\x00-\x1f]/.test(value)) return;
      const url = address(value, element.baseURI);
      if (!url || Array.from(url.searchParams.keys()).some(k => /^(code|password|authorization)$/i.test(k))) return;
      add(url.href, rule.kind, element.getAttribute("aria-label") || undefined, element);
    }
    if (data.size) {
      const selector = [...data.keys()].map(key => "[" + key + "]").join(",");
      for (const element of elements(selector, 1024))
        for (const attr of element.getAttributeNames())
          if (data.has(attr)) offer(element, data.get(attr), element.getAttribute(attr));
    }
    // Invisible metadata belongs in Live assets, not in the geometric hit test.
    if (!visual && fields.size) {
      for (const node of elements("meta[content],link[rel][href]", 512)) {
        const link = node.localName === "link";
        const value = link ? node.getAttribute("rel") : node.getAttribute("name") || node.getAttribute("property");
        if (!value || value.length > 256) continue;
        for (const k of value.toLowerCase().split(/\s+/))
          offer(node, fields.get((link ? "link:" : "meta:") + k), node.getAttribute(link ? "href" : "content"));
      }
      let budget = 32768, bytes = 1024 * 1024;
      const protectedConfig = obj => obj && typeof obj === "object" &&
        ["drm","drmInfo","licenseUrl","keySystem","keySystems","keySystemOptions","protection","protectionData","contentProtection","isPrivate","requiresAuth"]
          .some(k => obj[k] != null && obj[k] !== false);
      function scan(node, obj, depth) {
        if (depth > 48 || !obj || typeof obj !== "object" || protectedConfig(obj)) return;
        for (const key of Object.keys(obj)) {
          if (--budget < 0) return;
          const rule = fields.get("json:" + key);
          if (rule && Array.isArray(obj[key])) {
            for (const value of obj[key].slice(0, 64)) offer(node, rule, value);
          } else offer(node, rule, obj[key]);
          scan(node, obj[key], depth + 1);
        }
      }
      const attrs = ["data-setup","data-jwplayer","data-sources","data-player-config","data-plyr-config"];
      const selector = ['script[type^="application/json" i]', 'script[type^="application/ld+json" i]', ...attrs.map(a => "["+a+"]")].join(",");
      for (const node of elements(selector, 48)) {
        if (budget <= 0 || bytes <= 0) break;
        const inputs = attrs.map(a => node.getAttribute(a));
        if (node.localName === "script" && /^application\/(ld\+)?json\s*(;|$)/i.test(node.type))
          inputs.push(node.textContent);
        const configs = [];
        for (const text of inputs) {
          if (!text || text.length > 512 * 1024 || text.length > bytes) continue;
          bytes -= text.length;
          try { configs.push(JSON.parse(text.replace(/^\uFEFF/, ""))); } catch { /* ignore this field */ }
        }
        if (!configs.some(protectedConfig)) for (const config of configs) scan(node, config, 0);
      }
    }
  }
  const observed = new Map();
  let timingBudget = 2400;
  for (const doc of documents) {
    if (!timingBudget) break;
    const manifests = new Set();
    const timing = doc.defaultView?.performance.getEntriesByType("resource") || [];
    const recent = timing.slice(-Math.min(timingBudget, doc === document ? 1000 : 200));
    timingBudget -= recent.length;
    for (const entry of recent) {
      const url = address(entry.name, doc.baseURI);
      if (url && (mimeKind(entry.contentType) === "playlist" || kinds.playlist.test(url.pathname))) {
        manifests.add(url.href);
        // Keep an extra observation so a crowded document never appears to have one unique stream.
        if (manifests.size === 32) break;
      }
    }
    observed.set(doc, manifests);
  }
  // Geometry is independent of whether the player exposes a usable URL.
  const declarations = [
    ["data-hls", "playlist"], ["data-dash", "playlist"], ["data-manifest", "playlist"],
    ["data-hls-url", "playlist"], ["data-dash-url", "playlist"], ["data-manifest-url", "playlist"],
    ["data-video-url", "video"], ["data-audio-url", "audio"]
  ];
  const declaredSelector = declarations.map(([key]) => "[" + key + "]").join(",");
  function declaredMedia(source, element, name, kind) {
    let found = false;
    for (const [attribute, hint] of declarations) {
      if (kind && hint !== "playlist" && hint !== kind) continue;
      const raw = source.getAttribute(attribute)?.trim();
      if (!raw || /^(?:true|false|null|undefined|auto|[01]|#.*)$/i.test(raw)) continue;
      if (add(raw, hint, name, element, !found)) found = true;
    }
    return found;
  }
  const unresolved = new Map();
  const counts = new Map();
  const sourceAttrs = ["src","data-src","data-lazy-src","data-original"];
  function alternatives(element, kind, name, readable) {
    for (const source of Array.from(element.querySelectorAll("source")).slice(0, 20)) {
      for (const attr of sourceAttrs) {
        const raw = source.getAttribute(attr);
        if (!raw) continue;
        // In visual mode a <source> has no geometry. Attach it to its rendered player.
        const added = add(raw, mimeKind(source.type) ?? kind, name, visual && !readable ? element : source, !readable);
        readable ||= added;
      }
    }
    for (const track of Array.from(element.querySelectorAll("track")).slice(0, 20)) {
      for (const attr of sourceAttrs) {
        const raw = track.getAttribute(attr);
        if (raw) add(raw, "file", track.label || undefined, track, false);
      }
    }
  }
  for (const element of players) {
    const doc = element.ownerDocument;
    counts.set(doc, (counts.get(doc) ?? 0) + 1);
    const kind = element.localName;
    target?.(element, kind);
    const name = element.getAttribute("aria-label") || element.title || undefined;
    const current = address(element.currentSrc, element.baseURI);
    let readable = add(current?.href, observed.get(doc)?.has(current?.href) ? "playlist" : kind, name, element);
    for (const attribute of sourceAttrs) {
      const added = add(element.getAttribute(attribute), kind, name, element, !readable);
      readable ||= added;
    }
    if (!readable || !visual) readable = declaredMedia(element, element, name, kind) || readable;
    alternatives(element, kind, name, readable);
    add(element.getAttribute("data-poster"), "image", undefined, element, false);
    if (!readable && !element.mediaKeys) {
      const wrapper = element.parentElement?.closest(declaredSelector);
      if (wrapper && wrapper.querySelectorAll("video,audio").length === 1)
        readable = declaredMedia(wrapper, element, name, kind);
    }
    if (!readable && !element.mediaKeys && (element.currentSrc || element.src).startsWith("blob:"))
      unresolved.set(doc, {element, name});
  }
  for (const [doc, manifests] of observed) {
    const player = counts.get(doc) === 1 && manifests.size === 1 ? unresolved.get(doc) : undefined;
    for (const url of manifests)
      add(url, "playlist", player?.name, player?.element);
  }
  const mainPlayer = unresolved.get(document)?.element;
  if ((visual || prioritize) && nativeMedia && mainPlayer?.localName === "video" &&
      counts.get(document) === 1 && observed.get(document)?.size === 0)
    add(nativeMedia.url, nativeMedia.kind, nativeMedia.name, mainPlayer);
  const cover = document.querySelector("meta[property='og:image'], meta[property='og:image:secure_url']");
  add(cover?.content, "image");
  for (const preload of Array.from(document.querySelectorAll("link[rel~=preload][href][as]")).slice(0, 150)) {
    if (["image", "audio", "video"].includes(preload.as)) add(preload.href, preload.as);
    if (["font", "document"].includes(preload.as)) add(preload.href, "file");
  }
  for (const element of elements(declaredSelector, 250)) {
    if (element.matches("video,audio,source") || element.querySelector("video,audio")) continue;
    declaredMedia(element, element, element.getAttribute("aria-label") || element.title || undefined);
  }
  const attributes = ["data-download-url", "data-attachment-url", "data-download", "data-file-url",
    "data-image-url", "data-subtitle-url", "data-file", "data-href", "data-url"];
  for (const element of elements(attributes.map(a => "[" + a + "]").join(","), 500)) {
    for (const name of attributes) {
      const raw = element.getAttribute(name)?.trim();
      if (!raw || /^(?:true|false|null|undefined|auto|[01]|#.*)$/i.test(raw)) continue;
      if (!name.endsWith("-url") && !/[/.?]/.test(raw)) continue;
      const hint = name === "data-image-url" ? "image" : ["data-file","data-href","data-url"].includes(name) ? undefined : "file";
      add(raw, hint, element.getAttribute("data-filename") || element.getAttribute("aria-label") || undefined, element);
    }
  }
  for (const player of custom) {
    const kind = player.localName === "amp-audio" ? "audio" : "video";
    let shown = false;
    for (const attr of sourceAttrs) {
      const added = add(player.getAttribute(attr), kind, undefined, player, !shown);
      shown ||= added;
    }
    alternatives(player, kind, undefined, shown);
    for (const attr of ["poster","data-poster"]) add(player.getAttribute(attr), "image", undefined, player, false);
  }
  for (const model of elements("model-viewer", 100)) {
    const shown = add(model.getAttribute("src"), "file", undefined, model);
    add(model.getAttribute("ios-src"), "file", undefined, model, !shown);
    add(model.getAttribute("poster"), "image", undefined, model, false);
  }
  for (const link of elements("link[rel~=icon],link[rel~=apple-touch-icon],link[rel~=mask-icon]", 50))
    add(link.href, "image");
  for (const embed of elements("object[data], embed[src]", 150)) {
    target?.(embed, "embed");
    add(embed.data || embed.src, mimeKind(embed.type), undefined, embed);
  }
  for (const frame of elements("iframe", 100)) {
    if (!frame.contentDocument) target?.(frame, "iframe");
    const shown = add(frame.getAttribute("src"), undefined, frame.title || undefined, frame);
    add(frame.getAttribute("data-src"), undefined, frame.title || undefined, frame, !shown);
  }
  if (target) {
    for (const canvas of elements("canvas", 300)) target(canvas, "canvas");
  }
  for (const anchor of elements("a[href], area[href]", 3000)) {
    const label = (anchor.getAttribute("aria-label") || anchor.getAttribute("title") || anchor.textContent).trim().slice(0, 120);
    const rel = anchor.getAttribute("rel")?.toLowerCase().split(/\s+/) ?? [];
    const explicit = anchor.hasAttribute("download") || rel.includes("download") || rel.includes("attachment") ||
      /^(?:(?:download|télécharger|téléchargement)\b|(?:下载|导出|保存)(?:附件|文件|文档|素材|原图|音频|视频|[\s：:。、]|$))/i.test(label);
    add(anchor.getAttribute("href"), mimeKind(anchor.getAttribute("type")) ?? (explicit ? "file" : undefined),
      anchor.getAttribute("download") || (explicit ? label : undefined), anchor);
  }
  for (const image of elements("img,input[type=image]", 1000)) {
    const name = image.alt || undefined;
    // Prefer the publisher's original or a larger candidate from this
    // exact image. Never guess a URL by stripping resize/signature fields.
    if (visual && original) {
      const linked = address(image.closest("a[href]")?.getAttribute("href"), image.baseURI);
      const candidates = [linked && kinds.image.test(linked.pathname) ? linked.href : null,
        ...["data-original-src","data-zoom-image","data-full-src","data-hires","data-large","data-original"]
          .map(key => image.getAttribute(key))];
      let best = 0, largest;
      for (const key of ["srcset","data-srcset","data-lazy-srcset"]) {
        const set = image.getAttribute(key) || "";
        if (set.length > 8192 || /data:/i.test(set)) continue;
        for (const m of set.matchAll(/(?:^|,)\s*([^\s,]+)\s+(\d+(?:\.\d+)?)([wx])\s*(?=,|$)/g)) {
          const score = Number(m[2]) * (m[3] === "w" ? 1 : Math.max(1,image.width));
          if (score > best && Number.isFinite(score)) { largest = m[1]; best = score; }
        }
      }
      candidates.push(largest);
      const preferred = candidates.map(raw => address(raw, image.baseURI)).find(url =>
        url && !kinds.file.test(url.pathname) && !kinds.video.test(url.pathname) &&
        !kinds.audio.test(url.pathname) && !kinds.playlist.test(url.pathname));
      if (preferred && add(preferred.href, "image", name, image)) continue;
    }
    let readable = add(image.currentSrc, "image", name, image);
    for (const key of ["src","data-src","data-original","data-original-src","data-lazy-src",
      "data-zoom-image","data-full-src","data-large","data-hires","data-actualsrc","data-lazy"]) {
      const raw = image.getAttribute(key);
      if (key === "data-lazy" && !/[/.]/.test(raw ?? "")) continue;
      readable = add(raw, "image", name, image, !readable) || readable;
    }
  }
  if (!visual) {
    for (const node of elements("img,picture source,link[rel~=preload][as=image][imagesrcset]", 1000)) {
      if (node.localName === "source") add(node.getAttribute("data-src"), "image", undefined, node);
      for (const key of ["srcset","data-srcset","data-lazy-srcset","imagesrcset"]) {
        let rest = node.getAttribute(key) || "";
        for (let n = 0; rest && n < 16; n++) {
          const m = rest.match(/^[,\s]*([^\s]+)/);
          if (!m) break;
          add(m[1].replace(/,+$/, ""), "image", undefined, node);
          rest = rest.slice(m[0].length);
          if (!m[1].endsWith(",")) {
            const next = rest.indexOf(",");
            rest = next < 0 ? "" : rest.slice(next + 1);
          }
        }
      }
    }
    // Resource Timing may contain API calls, scripts and private identifiers.
    // Include only declared visual resources and fonts, never arbitrary fetches.
    for (const doc of documents) {
      for (const entry of (doc.defaultView?.performance.getEntriesByType("resource") || []).slice(-500)) {
        if (entry.initiatorType !== "css") continue;
        const url = address(entry.name, doc.baseURI);
        if (url && (kinds.image.test(url.pathname) || /\.(?:woff2?|ttf|otf|ttc|otc|eot)$/i.test(url.pathname)))
          add(url.href);
      }
    }
  }
  for (const image of elements("svg image", 300))
    add(image.getAttribute("href") || image.getAttribute("xlink:href"), "image", undefined, image);
  for (const video of elements("video[poster]", 200)) {
    add(video.poster, "image", undefined, video, false);
  }
  for (const element of renderable) {
    if (!visual(element)) continue;
    const background = element.ownerDocument.defaultView.getComputedStyle(element).backgroundImage;
    for (const match of background.matchAll(/url\((?:"([^"]*)"|'([^']*)'|([^)]*))\)/g))
      add(match[1] ?? match[2] ?? match[3], "image", element.getAttribute("aria-label") || undefined, element);
  }
  const url = new URL(location.href);
  url.hash = "";
  return { url: url.href, title: document.title.slice(0, 180), assets: [...assets.values()] };
}
