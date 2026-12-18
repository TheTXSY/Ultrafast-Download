using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform.Storage;
using Avalonia.VisualTree;
using SkiaSharp;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private JsonNode? visualCapture;
    private VisualSelectionSurface? visualSurface;
    private bool visualMode;
    private readonly Dictionary<int, string> visualFormats = [];
    private Action? updateVisualFormats;

    private Control BuildVisualFormats(JsonArray assets)
    {
        var target = new ComboBox { HorizontalAlignment = HorizontalAlignment.Stretch, PlaceholderText = T("先选中视频"), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(target, T("要设置保存方式的视频"));
        var buttons = new Dictionary<string, Button>();
        var choices = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        int[] videos = [];
        foreach (var (kind, label) in new[] { ("original", T("完整视频")), ("original-audio", T("原声")), ("clip", T("截取片段")) })
        {
            var button = Button(label, () =>
            {
                if (target.SelectedIndex < 0)
                    return;
                int index = videos[target.SelectedIndex];
                if (kind == "original")
                    visualFormats.Remove(index);
                else
                    visualFormats[index] = kind;
                UpdateOptions();
                UpdateFormatLabels();
                UpdateSelectedButton();
            }, "choice");
            buttons[kind] = button;
            choices.Children.Add(button);
        }
        var panel = new Border
        {
            Child = AdaptivePair(target, SegmentStrip(choices), Language == DefaultLanguage ? 515 : 660),
            IsVisible = assets.Any(asset => Str(asset, "kind") is "video" or "playlist")
        };
        void UpdateOptions()
        {
            int index = (uint)target.SelectedIndex < (uint)videos.Length ? videos[target.SelectedIndex] : -1;
            string? format = index >= 0 ? visualFormats.GetValueOrDefault(index, "original") : null;
            foreach (var (kind, button) in buttons)
            {
                button.IsEnabled = index >= 0;
                SelectChoice(button, kind == format);
            }
        }
        target.SelectionChanged += (_, _) => UpdateOptions();
        updateVisualFormats = () =>
        {
            var next = chosen.Where(i => (uint)i < (uint)assets.Count &&
                Str(assets[i], "kind") is "video" or "playlist").Order().ToArray();
            if (next.SequenceEqual(videos))
                return;
            int previous = target.SelectedIndex >= 0 && target.SelectedIndex < videos.Length
                ? videos[target.SelectedIndex] : -1;
            videos = next;
            target.ItemsSource = videos.Select(i => Str(assets[i], "title")).ToArray();
            var keep = Array.IndexOf(videos, previous);
            target.SelectedIndex = keep >= 0 ? keep : videos.Length - 1;
            UpdateOptions();
        };
        UpdateOptions();
        updateVisualFormats();
        return panel;
    }

    private void UpdateFormatLabels()
    {
        foreach (var (index, (label, text)) in formatLabels)
        {
            string? mode = chosen.Contains(index) ? visualFormats.GetValueOrDefault(index) : null;
            label.Text = mode switch
            {
                "original-audio" => text + T("   ·   原声"),
                "clip" => text + T("   ·   截取片段"),
                _ => text
            };
        }
    }

    private (Control Preview, Button Save) BuildVisualPreview()
    {
        var capture = visualCapture!;
        static Rect ReadBounds(JsonNode region) => new(region["x"]!.GetValue<double>(), region["y"]!.GetValue<double>(),
            region["width"]!.GetValue<double>(), region["height"]!.GetValue<double>());
        var regions = capture["regions"]!.AsArray().Select(region => new VisualRegion(
            region!["index"]!.GetValue<int>(), ReadBounds(region)
        )).ToArray();
        var surface = new VisualSelectionSurface(capture["image"]!.GetValue<string>(),
            new Size(capture["width"]!.GetValue<int>(), capture["height"]!.GetValue<int>()),
            regions, capture["area"] is { } area ? ReadBounds(area) : null, chosen, SyncChecks);
        visualSurface = surface;
        AutomationProperties.SetName(visualSurface, T("网页框选画面"));
        AutomationProperties.SetHelpText(visualSurface, T("拖框添加素材，点按单项可选中或取消。键盘用户可切换到素材列表。"));
        var frame = new Border
        {
            CornerRadius = new CornerRadius(14),
            ClipToBounds = true,
            Background = Brush.Parse("#EAF1F0"),
            Child = visualSurface
        };
        var save = BusyButton(T("保存框内画面"), T("正在保存…"), async () =>
        {
            var png = new FilePickerFileType(T("PNG 图片")) { Patterns = ["*.png"] };
            var destination = await StorageProvider.SaveFilePickerAsync(new FilePickerSaveOptions
            {
                Title = T("保存框内画面"),
                SuggestedFileName = T("UFD 网页选区.png"),
                DefaultExtension = "png",
                FileTypeChoices = [png]
            });
            if (destination == null)
                return;
            await using var output = await destination.OpenWriteAsync();
            surface.SaveCrop(output);
            Alert(T("框内画面已保存。"), false);
        }, "surface");
        void UpdateSave() => save.IsEnabled = surface.CanSaveCrop;
        UpdateSave();
        surface.CropChanged += UpdateSave;
        return (Stack(8, frame, Text(regions.Length > 0
            ? T("拖框选取 · 单击选中或取消")
            : T("拖框保存可见画面 · 素材列表可查看原件"), 12, Muted)), save);
    }
}

internal readonly record struct VisualRegion(int Index, Rect Bounds);

internal sealed class VisualSelectionSurface : Control
{
    private static readonly IBrush Backdrop = Brush.Parse("#EAF1F0");
    private static readonly IBrush Shade = Brush.Parse("#33162D33");
    private static readonly IBrush Highlight = Brush.Parse("#428AD3C7");
    private static readonly IBrush Badge = Brush.Parse("#295E61");
    private static readonly IPen Outline = new Pen(Brush.Parse("#C4F8F1"), 1.5);
    private static readonly IPen Underline = new Pen(Brush.Parse("#A01E4549"), 3);
    private static readonly IPen Check = new Pen(Brush.Parse("#E8FFFA"), 1.5);
    private static readonly IPen Crop = new Pen(Brush.Parse("#E1FAF4"), 1.5, DashStyle.Dash);
    private readonly string encoded;
    private readonly Size picture;
    private readonly VisualRegion[] regions;
    private readonly HashSet<int> selected;
    private readonly Action changed;
    private Bitmap? image;
    private Point? anchor;
    private Rect? crop;
    private Point pointer;
    private IPointer? captured;
    private VisualRegion? hovered;
    private double confirm;
    private Point confirmedAt;

    public event Action? CropChanged;
    public bool CanSaveCrop => crop.HasValue;

    public VisualSelectionSurface(string encoded, Size picture, VisualRegion[] regions, Rect? area, HashSet<int> selected, Action changed)
    {
        this.encoded = encoded;
        this.picture = picture;
        this.regions = regions;
        this.selected = selected;
        this.changed = changed;
        crop = area;
        Cursor = new Cursor(StandardCursorType.Cross);
        Focusable = true;
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        try
        {
            using var stream = new MemoryStream(Convert.FromBase64String(encoded), writable: false);
            image = new Bitmap(stream);
        }
        catch (Exception error) when (error is ArgumentException or FormatException or IOException or InvalidOperationException)
        {
            AutomationProperties.SetHelpText(this, T("无法显示网页画面，可切换到素材列表。"));
            Cursor = Cursor.Default;
            crop = null;
            CropChanged?.Invoke();
        }
        InvalidateVisual();
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        FinishDrag();
        hovered = null;
        image?.Dispose();
        image = null;
        base.OnDetachedFromVisualTree(e);
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        double width = double.IsFinite(availableSize.Width) ? availableSize.Width : picture.Width;
        return new Size(width, Math.Min(520, width * picture.Height / picture.Width));
    }

    private Rect PictureRect()
    {
        double scale = Math.Min(Bounds.Width / picture.Width, Bounds.Height / picture.Height);
        var size = picture * scale;
        return new Rect((Bounds.Width - size.Width) / 2, (Bounds.Height - size.Height) / 2, size.Width, size.Height);
    }

    public void Locate(int index)
    {
        var region = regions.FirstOrDefault(r => r.Index == index);
        if (region.Bounds.Width <= 0) return;
        Avalonia.Threading.Dispatcher.UIThread.Post(() =>
        {
            var bounds = Scale(region.Bounds, PictureRect());
            hovered = region;
            confirmedAt = bounds.Center;
            this.BringIntoView(bounds);
            Focus();
            InvalidateVisual();
            if (TopLevel.GetTopLevel(this) is MainWindow window)
                window.Motion.Play(this, .36, t => { confirm = 1 - MotionTimeline.Ease(t); InvalidateVisual(); });
        }, Avalonia.Threading.DispatcherPriority.Loaded);
    }

    private static Rect Scale(Rect bounds, Rect page) => new(
        page.X + bounds.X * page.Width, page.Y + bounds.Y * page.Height,
        bounds.Width * page.Width, bounds.Height * page.Height);

    public override void Render(DrawingContext context)
    {
        var page = PictureRect();
        context.FillRectangle(Backdrop, new Rect(Bounds.Size));
        if (image == null || page.Width <= 0 || page.Height <= 0)
            return;
        using var clip = context.PushClip(page);
        context.DrawImage(image, page);
        if (anchor == null && crop is { } previous)
        {
            var box = Scale(previous, page);
            context.DrawRectangle(null, Underline, box, 6, 6);
            context.DrawRectangle(null, Crop, box, 6, 6);
        }
        if (confirm > 0)
        {
            using var fade = context.PushOpacity(confirm);
            double radius = 4 + 7 * (1 - confirm);
            context.DrawEllipse(null, Outline, confirmedAt, radius, radius);
        }
        Rect? pending = null;
        if (anchor is { } start && (Math.Abs(pointer.X - start.X) >= 5 || Math.Abs(pointer.Y - start.Y) >= 5))
        {
            var box = new Rect(start, pointer).Normalize();
            context.FillRectangle(Shade, new Rect(page.TopLeft, new Point(page.Right, box.Top)));
            context.FillRectangle(Shade, new Rect(new Point(page.Left, box.Bottom), page.BottomRight));
            context.FillRectangle(Shade, new Rect(new Point(page.Left, box.Top), box.BottomLeft));
            context.FillRectangle(Shade, new Rect(box.TopRight, new Point(page.Right, box.Bottom)));
            context.DrawRectangle(Highlight, Outline, box, 7, 7);
            if (box.Width >= 5 && box.Height >= 5)
                pending = box;
            context.DrawEllipse(Badge, Outline, start, 3, 3);
            context.DrawEllipse(Badge, Outline, pointer, 3, 3);
        }
        else if (anchor is { } down)
            context.DrawEllipse(Badge, Outline, down, 4, 4);
        foreach (var region in regions)
        {
            var box = Scale(region.Bounds, page);
            if (!selected.Contains(region.Index))
            {
                if (pending is { } area && area.Intersects(box) || anchor == null && hovered == region)
                {
                    context.DrawRectangle(null, Underline, box, 6, 6);
                    context.DrawRectangle(null, Outline, box, 6, 6);
                }
                continue;
            }
            context.DrawRectangle(null, Underline, box, 6, 6);
            context.DrawRectangle(Highlight, Outline, box, 6, 6);
            if (box.Width < 25 || box.Height < 25)
                continue;
            var center = new Point(box.Right - 11, box.Top + 11);
            context.DrawEllipse(Badge, null, center, 8, 8);
            context.DrawLine(Check, center + new Point(-4, 0), center + new Point(-1, 3));
            context.DrawLine(Check, center + new Point(-1, 3), center + new Point(4, -3));
        }
    }

    private VisualRegion? RegionAt(Point position, Rect page)
    {
        VisualRegion? hit = null;
        double smallest = double.PositiveInfinity;
        foreach (var region in regions)
        {
            var size = region.Bounds.Width * region.Bounds.Height;
            if (size < smallest && Scale(region.Bounds, page).Contains(position))
            {
                smallest = size;
                hit = region;
            }
        }
        return hit;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        var position = e.GetPosition(this);
        if (image == null || captured != null || !PictureRect().Contains(position) ||
            !e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            return;
        hovered = null;
        (TopLevel.GetTopLevel(this) as MainWindow)?.Motion.Cancel(this);
        confirm = 0;
        anchor = pointer = position;
        InvalidateVisual();
        captured = e.Pointer;
        e.Pointer.Capture(this);
        Focus();
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        if (captured == null)
        {
            var position = e.GetPosition(this);
            var page = PictureRect();
            var next = image == null ? null : RegionAt(position, page);
            if (hovered != next)
            {
                hovered = next;
                InvalidateVisual();
            }
            return;
        }
        if (captured != e.Pointer)
            return;
        pointer = Clamp(e.GetPosition(this), PictureRect());
        InvalidateVisual();
        e.Handled = true;
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        hovered = null;
        InvalidateVisual();
    }
    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (captured != e.Pointer || anchor is not { } start)
            return;
        var page = PictureRect();
        pointer = Clamp(e.GetPosition(this), page);
        var box = new Rect(start, pointer).Normalize();
        var hits = regions.Select(region => (region.Index, Bounds: Scale(region.Bounds, page)));
        if (box.Width < 5 && box.Height < 5)
        {
            var first = RegionAt(pointer, page)?.Index;
            if (first is int index && !selected.Remove(index))
                selected.Add(index);
        }
        else if (box.Width >= 5 && box.Height >= 5)
        {
            foreach (var hit in hits.Where(hit => hit.Bounds.Intersects(box)))
                selected.Add(hit.Index);
            crop = new Rect((box.X - page.X) / page.Width, (box.Y - page.Y) / page.Height,
                box.Width / page.Width, box.Height / page.Height);
            CropChanged?.Invoke();
        }
        confirmedAt = pointer;
        FinishDrag();
        if (TopLevel.GetTopLevel(this) is MainWindow window)
            window.Motion.Play(this, .20, t => { confirm = 1 - MotionTimeline.Ease(t); InvalidateVisual(); });
        changed();
        e.Handled = true;
    }

    protected override void OnPointerCaptureLost(PointerCaptureLostEventArgs e)
    {
        base.OnPointerCaptureLost(e);
        FinishDrag();
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (e.Key != Key.Escape || captured == null)
            return;
        FinishDrag();
        e.Handled = true;
    }

    private void FinishDrag()
    {
        var previous = captured;
        captured = null;
        anchor = null;
        if (previous?.Captured == this)
            previous.Capture(null);
        InvalidateVisual();
    }

    private static Point Clamp(Point p, Rect page) => new(
        Math.Clamp(p.X, page.Left, page.Right), Math.Clamp(p.Y, page.Top, page.Bottom));

    public void SaveCrop(Stream output)
    {
        var bounds = crop ?? throw new IOException(T("请先拖框选取画面。"));
        using var source = SKBitmap.Decode(Convert.FromBase64String(encoded)) ?? throw new IOException(T("无法读取网页画面。"));
        SaveCrop(source, bounds, output);
    }

    internal static void SaveCrop(SKBitmap source, Rect bounds, Stream output)
    {
        var pixels = Scale(bounds, new Rect(0, 0, source.Width, source.Height));
        var subset = new SKRectI((int)Math.Floor(pixels.Left), (int)Math.Floor(pixels.Top),
            Math.Min(source.Width, (int)Math.Ceiling(pixels.Right)),
            Math.Min(source.Height, (int)Math.Ceiling(pixels.Bottom)));
        using var cropped = new SKBitmap();
        if (!source.ExtractSubset(cropped, subset) || !cropped.Encode(output, SKEncodedImageFormat.Png, 100))
            throw new IOException(T("无法保存框内画面。"));
    }
}
