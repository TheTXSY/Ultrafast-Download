using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Ufd.Desktop;
using static Ufd.Desktop.Localization;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static async Task CheckAssetEditor(Window window, string fixture, string data)
    {
        IEnumerable<T> Controls<T>() where T : Control =>
            window.GetVisualDescendants().OfType<T>().Where(c => c.IsEffectivelyVisible);
        Task<T> Find<T>(string name) where T : Control => Until(() => Controls<T>().FirstOrDefault(c =>
            AutomationProperties.GetName(c) == Localization.T(name) || c is Button b && Equals(b.Content,Localization.T(name))), name);
        async Task Press(string name) => await Click(window, await Find<Button>(name), false);
        async Task Shot(string name)
        {
            if (Environment.GetEnvironmentVariable("UFD_TEST_FOCUS_CAPTURES") is not { Length: > 0 } dir) return;
            await Task.Delay(360);
            using var image = window.CaptureRenderedFrame()!;
            image.Save(Path.Combine(dir, name+".png"), PngBitmapEncoderOptions.Default);
        }
        async Task Open(string file)
        {
            var box = await Find<CheckBox>(file);
            var focus = ((Grid)box.Parent!).Children.OfType<Button>()
                .Single(b => AutomationProperties.GetName(b) == "In Focus");
            // The queue notice animates into the viewport while the list loads.
            // Scroll the target to the middle, away from the sticky bottom tray.
            await Task.Delay(320);
            var scroll = focus.GetVisualAncestors().OfType<ScrollViewer>().First();
            if (focus.TranslatePoint(default,scroll) is { } pos)
                scroll.Offset = new Vector(0, scroll.Offset.Y + pos.Y - scroll.Viewport.Height / 2);
            await Until(() =>
            {
                if (focus.TranslatePoint(new Point(focus.Bounds.Width-4,focus.Bounds.Height/2),window) is not { } p ||
                    window.InputHitTest(p) is not Visual hit) return null;
                return hit == focus || hit.GetVisualAncestors().Contains(focus) ? focus : null;
            }, "visible editor button for " + file);
            await Click(window,focus,false);
            await Find<Button>("返回");
        }
        Task<FocusCrop> Crop() => Find<FocusCrop>("图片选区");
        async Task<TextBox> Reader(string value)
        {
            var reader = await Find<TextBox>("正文");
            Require(reader.Text?.Contains(value) == true, $"Expected {value} in {reader.Text?[..Math.Min(80, reader.Text.Length)]}");
            return reader;
        }
        async Task<string> Output(string glob) => await Until(() => Directory.EnumerateFiles(
            Path.Combine(data,"Downloads"),glob).FirstOrDefault(),glob,25);

        try
        {
            var root = Path.GetDirectoryName(data)!;
            foreach (var file in new[] { "海 #50%.png", "notes.docx", "table.csv", "reader.epub", "type.TTF", "bundle.zip" })
            {
                var local = Path.Combine(root,file);
                var asset = MainWindow.LocalAsset(local);
                Require(asset != null && new Uri(asset["url"]!.ToString()).LocalPath == local, $"Local picker lost {file}.");
            }
            Require(MainWindow.LocalAsset(Path.Combine(root,"read.bin")) == null, "Unexpected local file type.");
            await Press("设置");
            var disclosure = await Until(() => Controls<Expander>().FirstOrDefault(c => Equals(c.Header,T("扫描器与会话权限"))),"session");
            await Click(window,disclosure,false);
            await Click(window,await Find<CheckBox>("允许本次会话访问本地网络"),false);
            await Press("下载");
            (await Find<TextBox>("资源链接")).Text = fixture;
            await Press("识别链接");
            await Find<CheckBox>("gradient.png");
            await Shot("files");
            await Open("gradient.png");
            var crop = await Crop();
            await Task.Delay(310);
            Require(crop.SourceWidth == 1680 && crop.SourceHeight == 840,"Wrong source dimensions.");
            var area = crop.ImageArea;
            Point At(double x,double y) => crop.TranslatePoint(new Point(area.X+x*area.Width,area.Y+y*area.Height),window)!.Value;
            var a = At(.15,.2);
            var b = At(.72,.8);
            window.MouseMove(a);
            window.MouseDown(a,MouseButton.Left);
            window.MouseMove(b);
            window.MouseUp(b, MouseButton.Left);
            var selected = crop.Region;
            Require(Math.Abs(selected.Width - 958) <= 3 && Math.Abs(selected.Height-504) <= 3,$"Wrong crop {selected} in {area}.");
            window.MouseDown(b, MouseButton.Left);
            window.MouseMove(At(.91,.89));
            Require(crop.Region.Width > selected.Width && crop.Region.Height > selected.Height,"Corner did not resize.");
            window.KeyPress(Key.Escape,RawInputModifiers.None,PhysicalKey.Escape,"Escape");
            window.KeyRelease(Key.Escape,RawInputModifiers.None,PhysicalKey.Escape,"Escape");
            window.MouseUp(At(.91,.89),MouseButton.Left);
            Require(crop.Region == selected,"Escape did not cancel a drag.");
            window.KeyPress(Key.Right,RawInputModifiers.None,PhysicalKey.ArrowRight,"ArrowRight");
            window.KeyRelease(Key.Right,RawInputModifiers.None,PhysicalKey.ArrowRight,"ArrowRight");
            Require(crop.Region.X == selected.X + 1,"Arrow did not nudge by a single source pixel.");
            var center = At(.48,.55);
            window.MouseDown(center,MouseButton.Left);
            window.MouseMove(At(.52,.6));
            window.MouseUp(At(.52,.6),MouseButton.Left);
            Require(crop.Region.X > selected.X && crop.Region.Width == selected.Width,"Move resized a crop.");
            selected = crop.Region;
            window.MouseWheel(center,new Vector(0,2));
            Require(crop.Zoom > 1 && crop.Region == selected, "Zoom modified the crop.");
            await Press("适应窗口");
            await Shot("picture");
            await Press("加入素材篮");
            await Press("In Focus");
            crop = await Crop();
            Require(crop.Region == selected, "Editing lost a saved crop.");
            await Press("1:1");
            Require(crop.Region.Width == 840 && crop.Region.Height == 840,"Incorrect square preset.");
            window.Width = 460;
            window.Height = 540;
            await Task.Delay(400);
            Require(crop.Region.Width == 840,"Resize changed source coordinates.");
            await Shot("picture-small");
            await Press("更新素材篮");
            var title = await Find<TextBox>("自定义文件名");
            title.Text = "square";
            await Press("下载所选");
            var square = await Output("square.png");
            using (var actual = new Bitmap(square)) Require(actual.PixelSize == new PixelSize(840,840),"Wrong exported dimensions.");
            await Press("下载");
            await Press("In Focus");
            crop = await Crop();
            Require(crop.SourceWidth == 840 && crop.SourceHeight == 840,"Queue did not open the verified output.");
            await Press("返回");
            await Find<TextBox>("资源链接");
            await Press("素材");
            await Press("返回素材");
            Console.WriteLine("PASS pointer crop, move, zoom, basket reopen, square, narrow layout and PNG save.");
            window.Width = 1110;
            window.Height = 758;
            await Open("notes.md");
            var body = await Reader("lumière");
            var search = await Find<TextBox>("在本页查找");
            search.Text = "no such passage";
            await Until(() => Controls<Button>().FirstOrDefault(b => Equals(b.Content, T("保存选区")) && !b.IsEnabled), "no-match state");
            search.Text = "";
            await Until(() => Controls<Button>().FirstOrDefault(b => Equals(b.Content, T("保存本页")) && b.IsEnabled), "clear search");
            search.Text = "la lumière";
            await Until(() => body.SelectedText == "La lumière" ? body : null, "search selection");
            await Shot("reader");
            await Press("保存选区");
            var text = await Output("notes-focus-01.txt");
            Require(File.ReadAllText(text) == "La lumière","Search output changed.");
            Console.WriteLine("PASS literal search and selection across a preceding UTF-16 surrogate pair.");
            await Open("talk.pptx");
            await Reader("First slide");
            var pages = await Find<ComboBox>("选择页面或文件");
            Require(pages.ItemCount == 3,"Presentation order or image is missing.");
            Require(pages.SelectedItem?.ToString()?.Contains(T("幻灯片 {0}",1)) == true, "Raw slide path in picker.");
            for (int i=0; i<24; ++i)
            {
                pages.SelectedIndex = i%2 == 0 ? 2 : 1;
                if (i%6 == 0) await Task.Delay(95);
            }
            pages.SelectedIndex = 0;
            await Reader("First slide");
            await Task.Delay(350);
            await Reader("First slide");
            Require(!Controls<FocusCrop>().Any(), "A stale page replaced the latest selection.");
            await Press("下一项");
            await Reader("Conclusion");
            await Press("下一项");
            crop = await Crop();
            await Press("16:9");
            selected = crop.Region;
            await Shot("slide-image");
            await Press("上一项");
            await Reader("Conclusion");
            await Press("下一项");
            crop = await Crop();
            Require(crop.Region == selected,"Changing items forgot a crop.");
            await Press("返回");
            await Open("bundle.zip");
            await Crop();
            await Press("下一项");
            await Reader("海面上的光");
            window.Width = 460;
            await Task.Delay(400);
            await Shot("zip-small");
            await Press("保存本页");
            Require(File.ReadAllText(await Output("bundle-focus-02.txt")).Contains("The light"),"ZIP text changed.");
            Console.WriteLine("PASS presentation navigation, restored crop and UTF-8 member save at 460 px.");
            await Open("notes.docx");
            body = await Reader("Line 0");
            (await Find<TextBox>("在本页查找")).Text = "Line 509";
            await Until(() => body.SelectedText == "Line 509" ? body : null, "match below viewport");
            await Until(() => body.GetVisualDescendants().OfType<ScrollViewer>().FirstOrDefault(v => v.Offset.Y > 0),
                "reader scrolled to the match");
            await Shot("scroll");
            await Press("下一页");
            body = await Reader("Final 🎨 page");
            (await Find<TextBox>("在本页查找")).Text = "🎨";
            await Until(() => body.SelectedText == "🎨" ? body : null,"final page selection");
            await Shot("chapter");
            await Press("加入素材篮");
            await Press("In Focus");
            body = await Reader("Final 🎨 page");
            Require(body.SelectedText == "🎨","Chapter page or selection was not restored.");
            await Press("保存选区");
            Require(File.ReadAllText(await Output("notes-focus-01-02.txt")) == "🎨","Chapter selection changed.");
            await Press("返回素材");
            Console.WriteLine("PASS last page of a long Word document, basket editing and emoji export.");
            window.Width = 1110;
            await Open("badge.svg");
            Require((await Crop()).SourceWidth == 2048, "Wrong vector scale.");
            await Shot("vector");
            await Press("返回");
            if (File.Exists(Path.Combine(root, "type.ttf")))
            {
                await Open("type.ttf");
                Require((await Crop()).SourceWidth == 1800, "Missing font specimen.");
                await Shot("font");
                await Press("返回");
            }
            if (OperatingSystem.IsWindows())
            {
                window.Width = 1110;
                await Open("handout.pdf");
                var first = await Crop();
                Require(first.SourceWidth > first.SourceHeight,"Bad PDF orientation.");
                await Press("下一项");
                var second = await Crop();
                Require(second.SourceWidth < second.SourceHeight,"Wrong second PDF page.");
                await Shot("pdf");
                await Press("保存选区");
                await Output("handout-focus-02.png");
                Console.WriteLine("PASS PDF selection and page export.");
            }
            Console.WriteLine($"PASS In Focus documents · {Language}");
        }
        catch
        {
            Console.Error.WriteLine(string.Join(" | ",Controls<TextBlock>().Select(t => t.Text).Where(t => !string.IsNullOrWhiteSpace(t)).Take(40)));
            await Shot("failure");
            throw;
        }
    }
}
