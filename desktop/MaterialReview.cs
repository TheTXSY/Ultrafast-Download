using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private bool gallery;
    private readonly SemaphoreSlim thumbnailSlot = new(1, 1);
    private TextBlock? selectedSize;

    internal static string KnownSize(JsonArray assets, IEnumerable<int> selection, IReadOnlyDictionary<int, string> formats)
    {
        double total = 0;
        int known = 0, missing = 0;
        foreach (var i in selection)
        {
            if ((uint)i >= assets.Count) continue;
            var a = assets[i];
            if (a?["bytes"] is JsonValue amount && a["companion_audio"] == null &&
                Str(a, "kind") != "playlist" && formats.GetValueOrDefault(i) is not ("clip" or "original-audio"))
            {
                total += amount.GetValue<double>();
                known++;
            }
            else missing++;
        }
        if (known == 0) return missing == 0 ? "" : T("大小未知");
        return missing == 0 ? Bytes(total) : T("{0} + {1} 项未知", Bytes(total), missing);
    }

    private static string PlayerOf(JsonNode? asset) => Str(asset?["context"], "player");

    // The original indices remain authoritative across sorting and grid/list changes.
    internal static int[] OrderedMaterials(JsonArray assets, IEnumerable<int> indices, Func<int,int> group)
    {
        var result = new List<int>();
        foreach (var section in indices.GroupBy(group).OrderBy(g => g.Key))
        {
            // Only players need a bucket. Plain files keep their source order
            // without allocating one key and grouping object per file.
            var players = new Dictionary<string, List<int>>();
            foreach (var i in section)
            {
                var id = PlayerOf(assets[i]);
                if (id.Length == 0) continue;
                if (!players.TryGetValue(id, out var items)) players[id] = items = [];
                items.Add(i);
            }
            foreach (var i in section)
            {
                var id = PlayerOf(assets[i]);
                if (id.Length == 0) result.Add(i);
                else if (players.Remove(id, out var items)) result.AddRange(items);
            }
        }
        return result.ToArray();
    }

    private static bool IsDecoration(JsonNode? asset)
    {
        if (Str(asset, "kind") != "image" || Str(asset?["context"],"role") is "cover" or "related" ||
            WebAddress(Str(asset, "url")) is not Uri address) return false;
        var stem = Path.GetFileNameWithoutExtension(address.AbsolutePath);
        return stem.Split(['-', '_', '.', '@'], StringSplitOptions.RemoveEmptyEntries)
            .Any(s => s.ToLowerInvariant() is "favicon" or "sprite" or "icon" or "avatar" or "logo" or "badge");
    }

    private void AddRange(int[] order, int start, int end)
    {
        int left = Array.IndexOf(order, start), right = Array.IndexOf(order, end);
        if (left < 0 || right < 0) return;
        for (int j = Math.Min(left, right); j <= Math.Max(left, right); j++) chosen.Add(order[j]);
    }

    // A grid loads only visible stills. The list requests one after a deliberate hover.
    // Both paths use the bounded, inspected sample pipeline and never start a player.
    private sealed class VisiblePicture(Bitmap image)
    {
        public readonly Bitmap Image = image;
        public int References;
    }

    private void BindPicture(Border frame, CheckBox hit, JsonNode asset, bool tile, Dictionary<JsonNode, VisiblePicture> visible)
    {
        if (!CanSample(asset) || Str(asset,"kind") != "image") return;
        var origin = WebAddress(source)?.AbsoluteUri;
        var placeholder = frame.Child;
        var originalTip = ToolTip.GetTip(hit);
        VisiblePicture? picture = null;
        CancellationTokenSource? request = null;
        void Release()
        {
            request?.Cancel();
            request = null;
            if (picture == null) return;
            frame.Child = placeholder;
            ToolTip.SetTip(hit, originalTip);
            if (--picture.References == 0)
            {
                visible.Remove(asset);
                picture.Image.Dispose();
            }
            picture = null;
        }
        async Task Load(CancellationTokenSource current)
        {
            var token = current.Token;
            try
            {
                await Task.Delay(tile ? 240 : 400, token);
                await thumbnailSlot.WaitAsync(token);
                try
                {
                    if (closing || token.IsCancellationRequested) return;
                    if (!visible.TryGetValue(asset, out var still))
                    {
                        if (jobs.Values.Any(j => j.Active)) return;
                        var result = await core.Call("thumbnail", new { asset, local, page = origin });
                        if (token.IsCancellationRequested || result?["image"] is not JsonValue data) return;
                        var sample = await Task.Run(() => SampleBitmap(data.GetValue<string>(), tile ? 480 : 240), token);
                        if (token.IsCancellationRequested) { sample.Image.Dispose(); return; }
                        visible[asset] = still = new VisiblePicture(sample.Image);
                    }
                    picture = still;
                    picture.References++;
                    var bitmap = picture.Image;
                    var image = new Image { Source = bitmap, Stretch = Stretch.Uniform, IsHitTestVisible = false };
                    frame.Child = image;
                    ToolTip.SetTip(hit, new Image { Source = bitmap, MaxWidth = 320, MaxHeight = 204, Stretch = Stretch.Uniform });
                    if (!reduceMotion) Reveal(image, 2);
                }
                finally { thumbnailSlot.Release(); }
            }
            catch (Exception) { /* Optional stills leave the normal icon and explicit preview available. */ }
            finally
            {
                if (request == current) request = null;
                current.Dispose();
            }
        }
        void Show()
        {
            if (picture == null && request == null && !closing)
                _ = Load(request = new CancellationTokenSource());
        }
        frame.ClipToBounds = true;
        if (tile)
        {
            frame.EffectiveViewportChanged += (_, e) =>
            {
                if (e.EffectiveViewport.Intersects(new Rect(frame.Bounds.Size))) Show();
                else Release();
            };
        }
        hit.PointerEntered += (_, _) => Show();
        hit.PointerExited += (_, _) => { if (!tile) Release(); };
        frame.DetachedFromVisualTree += (_, _) => Release();
    }
}
