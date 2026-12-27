using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.VisualTree;
using Ufd.Desktop;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static void CloakTestWindow(Window window)
    {
        window.ShowActivated = false;
        window.ShowInTaskbar = false;
        var handle = window.TryGetPlatformHandle()?.Handle ?? 0;
        // A cloaked window can host a real child window without drawing on the user's desktop.
        int enabled = 1;
        if (handle == 0 || DwmSetWindowAttribute(handle, 13, ref enabled, sizeof(int)) != 0)
            throw new InvalidOperationException("Could not hide the native test window before opening it.");
    }

    private static async Task CheckLiveNative(Window window, string fixture, string data, bool checkStream, bool french, bool reopen)
    {
        var handle = window.TryGetPlatformHandle()!.Handle;
        Require(DwmGetWindowAttribute(handle, 14, out int cloaked, sizeof(int)) == 0 && cloaked != 0,
            "The native test window became visible.");
        using var resource = typeof(App).Assembly.GetManifestResourceStream("Ufd.Translations.json")!;
        var translations = JsonSerializer.Deserialize<Dictionary<string, string[]>>(resource)!;
        string Label(string source) => french && translations.TryGetValue(source, out var labels) ? labels[1] : source;
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.IsEffectivelyVisible &&
                (AutomationProperties.GetName(c) == Label(name) || c is Button b && Equals(b.Content, Label(name)))), name);
        async Task ClickButton(string name)
        {
            var button = await Find<Button>(name);
            await Until(() => button.IsEnabled ? button : null, name + " enabled");
            button.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            if (name == "素材列表")
                await Until(() => !window.FindControl<ContentControl>("LiveHost")!.IsVisible ? window : null,
                    "the confirmed asset list replacing the live drawer");
        }

        if (!reopen)
        {
            if (french)
                await ClickButton("Français");
            await ClickButton("我同意，开始使用");
            await ClickButton("插件");
            await ClickButton("识别扩展");
            await ClickButton("安装");
            await Find<Button>("停用");
            await ClickButton("网站适配");
            await ClickButton("安装");
            await Find<Button>("停用");
        }
        await ClickButton("设置");
        await ClickButton("外观与存储");
        (await Find<CheckBox>("减少动态效果")).IsChecked = true;
        await Until(() => !window.Classes.Contains("motion") ? window : null, "reduced desktop motion");
        await ClickButton("传输与安全");
        var options = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(e => e.IsEffectivelyVisible && Equals(e.Header, Label("扫描器与会话权限"))), "session permissions");
        options.IsExpanded = true;
        (await Find<CheckBox>("允许本次会话访问本地网络")).IsChecked = true;
        await ClickButton("下载");
        (await Find<TextBox>("资源链接")).Text = new Uri(new Uri(fixture), "live.html").AbsoluteUri;
        if (reopen)
            await ClickButton("内置网页");
        else
        {
            await ClickButton("识别链接");
            await ClickButton("图形化查找素材");
        }
        var native = await Find<Control>("UFD 实时网页");
        var web = await Until(() => native.GetType().GetProperty("Web")!.GetValue(native), "WebView2 controller", 25);
        var call = web.GetType().GetMethod("CallDevToolsProtocolMethodAsync", [typeof(string), typeof(string)])!;
        var evaluate = web.GetType().GetMethod("ExecuteScriptAsync", [typeof(string)])!;
        async Task<JsonNode?> Command(string method, object args) =>
            JsonNode.Parse(await (Task<string>)call.Invoke(web, [method, JsonSerializer.Serialize(args)])!);
        async Task<JsonNode?> Eval(string script) =>
            JsonNode.Parse(await (Task<string>)evaluate.Invoke(web, [script])!);
        async Task Wait(Func<Task<bool>> condition, string name)
        {
            for (int i = 0; i < 100; i++)
            {
                if (await condition())
                    return;
                await Task.Delay(75);
            }
            throw new TimeoutException("Timed out waiting for " + name);
        }
        if (reopen)
        {
            await Wait(() => Task.FromResult(((LiveWebControl)native).PickerReady), "remembered browser profile");
            Require((await Eval("document.cookie"))?.ToString() == "rememberTest=fixture", "Remembered cookie did not survive restarting UFD.");
            await ClickButton("HyperShield Web");
            await ClickButton("清除当前配置");
            await ClickButton("确认清除");
            await Wait(async () => (await Eval("document.cookie"))?.ToString() == "", "clearing remembered site cookies");
            await ClickButton("关闭网页");
            Console.WriteLine("PASS direct Web view, persistent cookie after a full app restart, and profile clearing.");
            return;
        }
        await Wait(async () => (await Eval("!!document.querySelector('[data-ufd-still]')"))?.GetValue<bool>() == true,
            "the embedded toolbar inheriting reduced motion");
        static JsonNode? FindNode(JsonNode? node, string name)
        {
            if (node == null)
                return null;
            if (node["attributes"] is JsonArray attributes)
                for (int i = 0; i + 1 < attributes.Count; i += 2)
                    if (attributes[i]?.ToString() == "id" && attributes[i+1]?.ToString() == name)
                        return node;
            foreach (var child in (node["children"]?.AsArray() ?? []).Concat(node["shadowRoots"]?.AsArray() ?? []))
                if (FindNode(child, name) is { } result)
                    return result;
            return null;
        }
        async Task<JsonNode?> Element(string name) =>
            FindNode((await Command("DOM.getDocument", new { depth = -1, pierce = true }))?["root"], name);
        async Task<string> Attribute(string name, string attribute)
        {
            var attributes = (await Element(name))?["attributes"]?.AsArray() ?? [];
            for (int i = 0; i + 1 < attributes.Count; i += 2)
                if (attributes[i]?.ToString() == attribute)
                    return attributes[i + 1]?.ToString() ?? "";
            return "";
        }
        async Task Mouse(string type, double x, double y, int buttons) =>
            await Command("Input.dispatchMouseEvent", new { type, x, y, buttons, button = type == "mouseMoved" ? "none" : "left", clickCount = 1 });
        async Task ClickElement(string name)
        {
            var node = await Element(name) ?? throw new IOException("Missing DOM control " + name);
            var box = (await Command("DOM.getBoxModel", new { backendNodeId = node["backendNodeId"]!.GetValue<int>() }))!["model"]!["content"]!;
            double x = (box[0]!.GetValue<double>() + box[4]!.GetValue<double>()) / 2;
            double y = (box[1]!.GetValue<double>() + box[5]!.GetValue<double>()) / 2;
            await Mouse("mousePressed", x, y, 1);
            await Mouse("mouseReleased", x, y, 0);
        }
        async Task Drag(JsonNode rect)
        {
            var left = rect["left"]!.GetValue<double>() + 2;
            var top = rect["top"]!.GetValue<double>() + 2;
            var right = rect["right"]!.GetValue<double>() - 2;
            var bottom = rect["bottom"]!.GetValue<double>() - 2;
            await Mouse("mousePressed", left, top, 1);
            await Mouse("mouseMoved", right, bottom, 1);
            await Mouse("mouseReleased", right, bottom, 0);
        }
        async Task SelectBoxMode()
        {
            await ClickElement("select");
            await Wait(async () => await Attribute("select", "aria-pressed") == "true", "entering box selection");
        }

        await Wait(async () => await Element("surface") != null && await Element("film") != null, "live DOM and picker");
        Require((await Eval("typeof window.ufdAssetsChanged + ':' + typeof window.ufdLivePicker"))?.ToString() ==
            "undefined:undefined", "The isolated picker leaked into the page.");
        int signals = 0;
        ((LiveWebControl)native).MaterialsChanged += () => signals++;
        await ClickButton("实时素材");
        await Eval("const lateFile=document.createElement('a'); lateFile.href='/added.pdf'; lateFile.textContent='added.pdf'; document.body.append(lateFile)");
        await Wait(() => Task.FromResult(signals > 0), "isolated live update signal");
        var lateAsset = await Find<CheckBox>("added.pdf");
        lateAsset.IsChecked = true;
        async Task<bool> PickedLateFile()
        {
            var packet = await ((LiveWebControl)native).PickerAsync("read()");
            return packet?["selected"]?.AsArray().Count == 1 &&
                packet["page"]!["assets"]![0]!["url"]!.ToString().EndsWith("/added.pdf");
        }
        await Wait(PickedLateFile, "live drawer selection synced to picker");
        var search = await Find<TextBox>("搜索实时素材");
        search.Text = "no-such-item";
        await Wait(() => Task.FromResult(!lateAsset.IsVisible), "filtering the live drawer");
        search.Text = "ADDED";
        await Wait(() => Task.FromResult(lateAsset.IsVisible && lateAsset.IsChecked == true),
            "restoring a filtered selection");
        search.Text = "";
        await Eval("lateFile.remove()");
        await Task.Delay(1300);
        Require(await PickedLateFile() && lateAsset.IsChecked == true, "A removed DOM node lost its explicit selection.");
        lateAsset.IsChecked = false;
        await Wait(async () => !await PickedLateFile(), "unchecking the live asset");
        double originalWidth = window.Width;
        window.Width = 590;
        await Wait(() => Task.FromResult(!native.IsEffectivelyVisible), "compact live drawer");
        await Eval("""
            const feedTest = document.createElement("section");
            const dynamic = document.createElement("button");
            feedTest.append(dynamic);
            for (let i=0; i<170; i++) {
              const a=document.createElement("a");
              a.href="/feed-" + i + ".pdf";
              feedTest.append(a);
            }
            document.body.append(feedTest);
            """);
        await Find<CheckBox>("feed-0.pdf");
        await Eval("""
            dynamic.setAttribute("data-download-url","/later.pdf");
            feedTest.children[170].href="/after-limit.pdf";
            const auth=document.createElement("a");
            auth.href="/callback.pdf?code=fixture&state=test";
            feedTest.append(auth);
            """);
        await Find<CheckBox>("later.pdf");
        await Find<CheckBox>("after-limit.pdf");
        await Eval("""
            const gallery=document.createElement("button");
            gallery.setAttribute("data-pswp-src","/gallery/original-from-patch");
            feedTest.append(gallery);
            """);
        await Find<CheckBox>("original-from-patch");
        Console.WriteLine("PASS installed gallery rule discovered a late extensionless image on a long page.");
        await Eval("""
            const nestedPlayer=document.createElement("video");
            nestedPlayer.setAttribute("data-stream-mp4","/video/rule-from-player.mp4");
            feedTest.append(nestedPlayer);
            """);
        await Find<CheckBox>("rule-from-player.mp4");
        await Eval("""
            const combo = document.createElement("section");
            combo.setAttribute("data-setup","{}");
            combo.setAttribute("data-player-config",JSON.stringify({mp4Url:"/video/second-config.mp4"}));
            feedTest.append(combo);
            """);
        await Find<CheckBox>("second-config.mp4");
        await Eval("""combo.setAttribute("data-player-config",JSON.stringify({mp4Url:"/video/updated-config.mp4"}))""");
        await Find<CheckBox>("updated-config.mp4");
        Console.WriteLine("PASS player rules on media elements, secondary JSON fields and in-place updates.");
        var snapshot = await ((LiveWebControl)native).ReadMaterialsAsync(true);
        Require(snapshot?["page"]?["assets"]?.AsArray().Count <= 96 &&
            !snapshot.ToJsonString().Contains("callback.pdf"), "Live handoff overflowed or exposed a sign-in return.");
        await Eval("feedTest.remove()");
        window.Width = originalWidth;
        await ClickButton("收起侧栏");
        await Wait(() => Task.FromResult(native.IsEffectivelyVisible && window.ClientSize.Width > 720), "expanded view");
        Require(!search.IsEffectivelyVisible && window.WindowState != WindowState.Minimized,
            "Closing the drawer did not return to the webpage.");
        Console.WriteLine("PASS isolated live discovery and two-way selection after DOM changes.");
        Require(await Attribute("dock", "aria-label") == (french ? "Sélection de page UFD" : "UFD 网页框选"),
            "The web picker did not use the desktop language.");
        await Command("Input.dispatchMouseEvent", new { type = "mouseWheel", x = 170, y = 150, deltaX = 0, deltaY = 670 });
        await Wait(async () => (await Eval("scrollY"))!.GetValue<int>() > 500, "native scrolling");
        await ClickElement("start-film");
        await Wait(async () => (await Eval("document.querySelector('#film').currentTime"))!.GetValue<double>() > .15, "actual media playback");
        var position = (await Eval("scrollY"))!.GetValue<int>();
        await SelectBoxMode();
        var item = (await Eval("document.querySelector('#film').getBoundingClientRect().toJSON()"))!;
        // A live comment feed can scroll several times during a single drag.
        await Eval("""
            (() => {
              const feed = document.createElement('div');
              feed.id = 'feed';
              feed.style.cssText = 'position:fixed;top:0;right:0;width:60px;height:60px;overflow:auto';
              feed.appendChild(document.createElement('div')).style.height = '1000px';
              document.body.append(feed);
            })()
            """);
        var read = native.GetType().GetMethod("PickerAsync")!;
        await Eval("""
            (() => {
                const track = document.createElement("track");
                track.id = "test-track"; track.kind = "subtitles"; track.src = "/lesson.vtt";
                document.getElementById("film").append(track);
            })()
            """);
        await Task.Delay(320);
        await Drag(item);
        await ClickElement("group-pick");
        var linkedTrack = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(linkedTrack?["selected"]?.AsArray().Count == 2 &&
            linkedTrack["selected"]!.AsArray().Any(i => linkedTrack["page"]!["assets"]![i!.GetValue<int>()]!["url"]!.ToString().EndsWith("/lesson.vtt")),
            "The player attachment control did not select exactly the matching caption.");
        await ClickElement("clear");
        await Eval("document.getElementById('test-track').remove()");
        Console.WriteLine("PASS explicit caption selection on an isolated WebView2 player.");
        var album = (await Eval("""
            (() => {
              const el = document.createElement('div');
              el.id='albumtest'; el.className='gallery';
              el.style.cssText='position:fixed;left:330px;top:80px;width:160px;height:55px;display:flex';
              for (let n=0;n<2;n++) {
                const tile = document.createElement('div');
                tile.style.cssText='width:70px;height:50px;background:#e0f3ef';
                tile.setAttribute('data-pswp-src','/album/image-'+n);
                el.append(tile);
              }
              document.body.append(el);
              return el.firstChild.getBoundingClientRect().toJSON();
            })()
            """))!;
        await Task.Delay(320);
        await Drag(album);
        await ClickElement("group-pick");
        var grouped = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(grouped?["selected"]?.AsArray().Count == 2 &&
            grouped["selected"]!.AsArray().All(i => grouped["page"]!["assets"]![i!.GetValue<int>()]!["url"]!.ToString().Contains("/album/image-")),
            "Group selection reached outside the gallery");
        await ClickElement("clear");
        await Eval("document.getElementById('albumtest').remove()");
        Console.WriteLine("PASS explicit visible gallery grouping with no cross-group additions.");
        // The transfer packet fits 96 assets, but viewport hit testing must
        // still find a file after hundreds of visible download links.
        var lateLink = (await Eval("""
            (() => {
              const panel = document.createElement('div');
              panel.id = 'crowded';
              document.body.append(panel);
              for (let i = 0; i < 280; ++i) {
                const link = document.createElement('a');
                link.href = '/entry-' + i + '.pdf';
                link.style.cssText = 'position:fixed;top:4px;left:2px;width:6px;height:6px';
                panel.append(link);
              }
              panel.lastChild.style.cssText = 'position:fixed;top:15px;left:350px;width:90px;height:42px';
              return panel.lastChild.getBoundingClientRect().toJSON();
            })()
            """))!;
        await Drag(lateLink);
        var crowded = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(crowded?["selected"]?.AsArray().Count == 1 && crowded["page"]!["assets"]!.AsArray().Count <= 96 &&
            crowded["page"]!["assets"]![0]!["url"]!.ToString().EndsWith("/entry-279.pdf") &&
            crowded["regions"]!.AsArray().Any(rect => rect?["index"]?.GetValue<int>() == 0),
            "A later asset lost its selection or outline at the transfer limit.");
        await ClickElement("clear");
        await Eval("document.getElementById('crowded').remove()");
        Console.WriteLine("PASS picking the last of 280 links while keeping the handoff bounded.");

        // A modal is above all normal z-index layers. Its poster and controls
        // should not count as the player, even before a source is assigned.
        var modal = (await Eval("""
            (() => {
              const dialog = document.createElement('dialog');
              const player = document.createElement('video');
              player.id = 'late-player';
              player.preload = 'none';
              const cover = document.createElement('a');
              cover.href = '/poster.jpg';
              cover.style.cssText = 'position:absolute;inset:16px';
              const controls = document.createElement('canvas');
              controls.style.cssText = 'position:absolute;inset:16px;width:280px;height:154px';
              dialog.append(player, cover, controls);
              document.body.append(dialog);
              dialog.showModal();
              return player.getBoundingClientRect().toJSON();
            })()
            """))!;
        await Wait(async () => (await Eval("!!document.querySelector('dialog [data-ufd-still]')"))?.GetValue<bool>() == true,
            "selection controls above the native page dialog");
        await Drag(modal);
        var unlinked = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(unlinked?["selected"]?.AsArray().Count == 0 && await Attribute("pending", "data-kind") == "video",
            "An unresolved player picked a cover or lost its outline.");
        var pendingNode = await Element("pending");
        var pendingBounds = (await Command("DOM.getBoxModel", new { backendNodeId = pendingNode!["backendNodeId"]!.GetValue<int>() }))!["model"]!;
        Require(pendingBounds["width"]!.GetValue<int>() == 280 && pendingBounds["height"]!.GetValue<int>() == 154,
            "The pending outline does not fit the player.");
        await Eval("document.getElementById('late-player').src = '/crawler-only.mp4'");
        await Wait(async () => await Attribute("pending", "data-kind") == "", "late source resolved on the boxed player");
        var linked = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(linked?["selected"]?.AsArray().Count == 1 &&
            linked["page"]!["assets"]![linked["selected"]![0]!.GetValue<int>()]!["url"]!.ToString().EndsWith("/crawler-only.mp4"),
            "A late player source selected another asset or required another drag.");
        await ClickElement("clear");
        await Eval("document.querySelector('dialog').close()");
        await Wait(async () => (await Eval("!!document.querySelector('html > [data-ufd-still]')"))?.GetValue<bool>() == true,
            "returning the picker to the main page");
        await Eval("document.querySelector('dialog').remove()");
        Console.WriteLine("PASS boxed modal player over poster and controls, then matched its late source without a second drag.");

        await Mouse("mousePressed", item["left"]!.GetValue<double>() + 6, item["top"]!.GetValue<double>() + 6, 1);
        await Mouse("mouseMoved", item["right"]!.GetValue<double>() - 8, item["bottom"]!.GetValue<double>() - 8, 1);
        await Wait(async () => await Attribute("frame", "data-size") != "", "a visible drag rectangle");
        await Eval("document.getElementById('feed').scrollTop = 65");
        await Task.Delay(120);
        Require((await Eval("document.getElementById('feed').scrollTop"))?.GetValue<int>() == 65, "The sidebar did not scroll.");
        Require(await Attribute("frame", "data-size") != "", "An auto-scrolling sidebar interrupted the player drag.");
        await Mouse("mouseReleased", item["right"]!.GetValue<double>() - 8, item["bottom"]!.GetValue<double>() - 8, 0);
        await Eval("document.getElementById('feed').scrollTop = 145");
        await Task.Delay(120);
        var selection = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
        Require(selection?["area"] != null, "A sidebar scroll erased the confirmed crop.");
        Console.WriteLine("PASS scrolling a separate panel preserves both the live drag and its crop.");
        Require(selection?["selected"]?.AsArray().Count == 1,
            $"Dragging the video at {item} did not select exactly one asset. Selected {selection?["selected"]}, area {selection?["area"]}, regions {selection?["regions"]}.");
        await ClickElement("clip");
        await ClickButton("素材列表");
        await Find<Button>("保存片段");
        Require(!Directory.Exists(Path.Combine(data, "Downloads")) ||
            !Directory.EnumerateFiles(Path.Combine(data, "Downloads")).Any(), "A clip downloaded before confirmation.");
        await ClickButton("关闭裁剪");
        Require((await Find<CheckBox>("Live preview")).IsChecked == true,
            "Closing In Focus lost the live video selection.");
        await ClickButton("图形化查找素材");
        await Wait(async () => await Attribute("clip", "aria-pressed") == "true" &&
            (await Eval("innerWidth > 400 && innerHeight > 150"))?.GetValue<bool>() == true,
            "live formats synced after returning from In Focus");
        await ClickElement("original-audio");
        await Wait(async () => await Attribute("original-audio", "aria-pressed") == "true", "switching the live picker to original audio");
        Console.WriteLine("PASS a single clip opens In Focus directly, returns to the same selection, and never auto-saves.");
        await ClickButton("素材列表");
        var film = await Find<CheckBox>("Live preview");
        var audio = await Find<Button>("原声");
        Require(film.IsChecked == true && audio.Classes.Contains("selected"),
            $"The live selection or video choice was lost. Checked {film.IsChecked}, audio {audio.Classes.Contains("selected")}.");
        var memoryTarget = web.GetType().GetProperty("MemoryUsageTargetLevel");
        Require(memoryTarget?.GetValue(web)?.ToString() == "Low", "Hidden web view kept its foreground memory target.");
        var slides = await Find<CheckBox>("slides.pdf");
        Require(slides.IsChecked == false, "A file outside the box was selected.");
        // Exercise the real action on a previously unselected, offscreen file.
        // Raising the menu action avoids opening a separate native popup window.
        var saveMenu = ((Grid)slides.Parent!).Children.OfType<Button>()
            .Select(button => button.Flyout).OfType<MainWindow.MaterialMenu>().Single();
        saveMenu.Prepare();
        var locate = saveMenu.ItemsSource!.Cast<MenuItem>()
            .Single(entry => Equals(entry.Header, Label("在网页中定位")));
        locate.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        await Wait(async () => (await Eval("scrollY"))!.GetValue<int>() < 25 &&
            await Attribute("select", "aria-pressed") == "true", "jump from file list to an offscreen element");
        await ClickButton("素材列表");
        slides = await Find<CheckBox>("slides.pdf");
        Require(slides.IsChecked == false && (await Find<CheckBox>("Live preview")).IsChecked == true,
            "Locating an item must not change selection.");
        Console.WriteLine("PASS list-to-page location without silently selecting the located file.");
        slides.IsChecked = true;
        await ClickButton("图形化查找素材");
        Require(memoryTarget?.GetValue(web)?.ToString() == "Normal", "Visible web view kept its low memory target.");
        Console.WriteLine("PASS hidden and restored WebView2 memory targets.");
        await Eval($"window.scrollTo(0, {position})");
        Require((await Eval("scrollY"))!.GetValue<int>() == position && ReferenceEquals(native.GetType().GetProperty("Web")!.GetValue(native), web),
            "Returning to the live webpage reloaded it.");
        await ClickElement("browse");
        await ClickElement("export-file");
        await Until(() => window.GetVisualDescendants().OfType<TextBlock>()
            .FirstOrDefault(label => label.IsEffectivelyVisible &&
                label.Text == Label("网页附件已找到，可在「素材列表」中选择。")), "attachment ready");
        await ClickButton("素材列表");
        var fileCheck = await Find<CheckBox>("slides.pdf");
        var movieCheck = await Find<CheckBox>("Live preview");
        Require(fileCheck.IsChecked == true && movieCheck.IsChecked == true, "The attachment action reset the existing selection.");
        var attachment = await Find<CheckBox>("meeting-notes.txt");
        var downloads = Path.Combine(data, "Downloads");
        var exported = Path.Combine(downloads, "meeting-notes.txt");
        Require(attachment.IsChecked == false && !File.Exists(exported), "The attachment was downloaded without confirmation.");
        (await Find<CheckBox>("slides.pdf")).IsChecked = false;
        (await Find<CheckBox>("Live preview")).IsChecked = false;
        attachment.IsChecked = true;
        await ClickButton("下载所选");
        await Until(() => File.Exists(exported) ? new object() : null, "Rust downloaded the website attachment");
        Console.WriteLine("PASS extensionless website attachment was confirmed in UFD, downloaded, and kept existing selections.");

        if (checkStream)
        {
            await ClickButton("图形化查找素材");
            (await Find<TextBox>("实时网页地址")).Text = new Uri(new Uri(fixture), "stream-host.html").AbsoluteUri;
            await ClickButton("打开");
            await Wait(async () => (await Eval("""
                Boolean(document.querySelector('iframe')?.contentDocument?.querySelector('video')?.currentTime > .15)
                """))?.GetValue<bool>() == true && await Element("surface") != null, "a MediaSource player in the iframe");
            await SelectBoxMode();
            var frameVideo = (await Eval("""
                (() => {
                    const frame = document.querySelector('iframe');
                    const outer = frame.getBoundingClientRect();
                    const video = frame.contentDocument.querySelector('video').getBoundingClientRect();
                    const x = outer.left + frame.clientLeft, y = outer.top + frame.clientTop;
                    return {left:x+video.left, top:y+video.top, right:x+video.right, bottom:y+video.bottom};
                })()
                """))!;
            await Drag(frameVideo);
            var stream = (await (Task<JsonNode?>)read.Invoke(native, ["read()"])!)!;
            var marked = stream["selected"]!.AsArray();
            Require(marked.Count == 1, $"The embedded player did not resolve to one stream: {stream}.");
            var asset = stream["page"]!["assets"]![marked[0]!.GetValue<int>()];
            Require(asset?["kind"]?.ToString() == "playlist" && asset["url"]?.ToString().EndsWith("/catalog/live") == true,
                "The boxed player did not resolve to the extensionless HLS endpoint.");
            await ClickButton("素材列表");
            Require((await Find<CheckBox>("Nested live stream")).IsChecked == true, "The iframe stream selection was lost.");
            Require(!window.GetVisualDescendants().OfType<CheckBox>().Any(box =>
                box.IsEffectivelyVisible && AutomationProperties.GetName(box) == "meeting-notes.txt"), "The previous page's attachment leaked into this page.");
            await ClickButton("下载所选");
            var output = Path.Combine(downloads, "Nested live stream.mp4");
            await Until(() => File.Exists(output) ? new object() : null, "native download of extensionless HLS");
            Console.WriteLine("PASS extensionless HLS linked to a boxed MediaSource video in a same-origin frame and saved natively.");

            await ClickButton("图形化查找素材");
            await ClickElement("clear");
            await Eval("(document.querySelector('iframe').contentWindow.fetch('/catalog/alternate').catch(() => {}), true)");
            await Wait(async () =>
            {
                var candidates = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
                return candidates?["page"]?["assets"]?.AsArray().Any(entry =>
                    entry?["url"]?.ToString().EndsWith("/catalog/alternate") == true) == true;
            }, "the second observed manifest");
            await Drag(frameVideo);
            var ambiguous = await (Task<JsonNode?>)read.Invoke(native, ["read()"])!;
            Require(ambiguous?["selected"]?.AsArray().Count == 0,
                "A player with two observed manifests was assigned an arbitrary stream.");
            Require(ambiguous?["area"] != null && await Attribute("pending", "data-kind") == "video",
                "An ambiguous player must have a visible outline without a guessed URL.");
            Console.WriteLine("PASS ambiguous streams keep a distinct box and remain selectable in the list without guessing.");
            await ClickButton("关闭网页");
        }
        else
        {
            await ClickButton("图形化查找素材");
            await ClickButton("关闭网页");
        }
        Require(native.GetType().GetProperty("Web")!.GetValue(native) == null, "Closing the page left its controller open.");
        await ClickButton("下载");
        (await Find<TextBox>("资源链接")).Text = new Uri(new Uri(fixture), "crawler-player.html").AbsoluteUri;
        await ClickButton("识别链接");
        await Find<CheckBox>("crawler-only.mp4");
        await ClickButton("图形化查找素材");
        native = await Find<Control>("UFD 实时网页");
        web = await Until(() => native.GetType().GetProperty("Web")!.GetValue(native), "new WebView2 controller", 25);
        await Wait(async () => await Element("surface") != null && await Element("crawler-player") != null, "crawler-backed player");
        await SelectBoxMode();
        var crawlerBox = (await Eval("document.querySelector('#crawler-player').getBoundingClientRect().toJSON()"))!;
        await Drag(crawlerBox);
        await ClickButton("素材列表");
        Require((await Find<CheckBox>("crawler-only.mp4")).IsChecked == true, "The boxed player lost the crawler asset.");
        await ClickButton("下载所选");
        await Until(() => File.Exists(Path.Combine(downloads, "crawler-only.mp4")) ? new object() : null, "crawler-backed download");
        Console.WriteLine("PASS native in-app WebView2, scrolling, playback, preserved media choices, and download from a crawler-backed selection.");
        await ClickButton("图形化查找素材");
        async Task BindBrowser()
        {
            native = await Find<Control>("UFD 实时网页");
            web = await Until(() => native.GetType().GetProperty("Web")!.GetValue(native), "profile controller", 25);
            await Wait(() => Task.FromResult(((LiveWebControl)native).PickerReady), "profile page ready");
        }
        async Task Switch(string mode)
        {
            await ClickButton("HyperShield Web");
            await ClickButton(mode);
            await BindBrowser();
        }
        await BindBrowser();
        var testRules = new WebFilters(JsonNode.Parse("""{"filters":[{"rules":[["metrics.example",2]]}]}"""));
        Require(testRules.Matches("a.METRICS.example.", 2) && !testRules.Matches("metrics.example", 1)
            && !testRules.Matches("notmetrics.example", 3), "Bad suffix boundary or strength.");
        var controller = (LiveWebControl)native;
        await Eval("history.pushState({}, '', '/return?code=fixture&state=test')");
        await Wait(() => Task.FromResult(controller.SigningIn), "detecting a login callback");
        Require(await controller.ReadMaterialsAsync(true) == null, "Login callback reached the asset reader.");
        await Eval("history.replaceState({}, '', '/catalog')");
        await Wait(() => Task.FromResult(!controller.SigningIn), "leaving a login callback");
        Require((await controller.PickerAsync("read()"))?["selected"]?.AsArray().Count == 0, "SPA route retained a stale selection.");
        controller.SetFilters(testRules);
        Require(controller.Filtering, "Web filter did not attach.");
        await Eval("const beacon=new Image(); beacon.src='http://metrics.example/pixel'; void 0");
        await Wait(() => Task.FromResult(controller.Blocked == 1), "actual WebView request interception");
        controller.PauseFiltering();
        Require(!controller.Filtering, "Pausing left request interception active.");
        await Eval("localStorage.setItem('ufd-mode','private')");
        await Switch("本次会话");
        Require(await Eval("localStorage.getItem('ufd-mode')") == null, "Private state escaped its profile.");
        await Wait(() => Task.FromResult(!Directory.EnumerateDirectories(Path.Combine(data, "web"), "run-*")
            .Any(dir => Directory.EnumerateDirectories(dir, "private-*").Any())), "cleanup after closing private views");
        await Eval("document.cookie='ufdTest=fixture; Path=/; Max-Age=120'; localStorage.setItem('ufd-mode','session')");
        Require((await Eval("document.cookie"))?.ToString() == "ufdTest=fixture", "The local site never set its cookie.");
        await Switch("保持登录");
        Require(await Eval("localStorage.getItem('ufd-mode')") == null, "Session state escaped its profile.");
        Require((await Eval("document.cookie"))?.ToString() == "", "Session cookie escaped its profile.");
        await Eval("document.cookie='rememberTest=fixture; Path=/; Max-Age=120'; localStorage.setItem('ufd-mode','remember')");
        await Switch("本次会话");
        Require((await Eval("localStorage.getItem('ufd-mode')"))?.ToString() == "session", "Session data was lost on reopen.");
        await Wait(async () => (await Eval("document.cookie"))?.ToString() == "ufdTest=fixture", "reopening a session with its site cookie");
        await Switch("保持登录");
        Require((await Eval("localStorage.getItem('ufd-mode')"))?.ToString() == "remember", "Saved profile was not reopened.");
        Require((await Eval("document.cookie"))?.ToString() == "rememberTest=fixture", "The remembered login cookie was lost.");
        await ClickButton("HyperShield Web");
        await ClickButton("清除此站");
        await ClickButton("确认清除");
        await Wait(async () => await Eval("localStorage.getItem('ufd-mode')") == null, "site data clearing");
        await Wait(async () => (await Eval("document.cookie"))?.ToString() == "", "site cookie clearing");
        await Eval("document.cookie='rememberTest=fixture; Path=/; Max-Age=120'");
        await ClickButton("关闭网页");
        Console.WriteLine("PASS request filtering, pause, three isolated profiles, reopen and site clearing.");
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);
    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);
}
