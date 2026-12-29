using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform.Storage;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private sealed partial class FocusEditor
    {
        private long visit;
        private int refresh, playing;
        private bool ready, hasAudio, hasVideo, hasCaptions, running, listening, loading;
        private double availableFrom, availableTo;
        private TimeCut? painted;
        private CancellationTokenSource? playback;
        private readonly SemaphoreSlim seekLock = new(1);

        private void SetTransport()
        {
            play.IsEnabled = running || ready && !loading && (hasAudio || hasVideo);
            listen.IsEnabled = listening || ready && hasAudio && !loading;
            listen.IsVisible = !item.IsAudio && (!ready || hasAudio);
            loop.IsEnabled = play.IsEnabled;
            previousFrame.IsEnabled = nextFrame.IsEnabled = ready;
            bool activePlay = running && (!listening || !hasVideo);
            var playLabel = activePlay ? T("暂停预览") : T("播放选区");
            ToolTip.SetTip(play, playLabel);
            AutomationProperties.SetName(play, playLabel);
            play.Content = Icon(activePlay ? "pause" : "play", Brushes.White, 18);
            SetGlyph(listen, listening ? "pause" : "audio", listening ? T("停止试听") : T("试听"));
        }

        private static Bitmap Decode(JsonNode frame)
        {
            using var input = new MemoryStream(Convert.FromBase64String(frame.GetValue<string>()), writable: false);
            return new Bitmap(input);
        }

        private Bitmap? decoded;
        private double? decodedAt;

        private void ShowFrame(JsonNode? bytes, double? at = null)
        {
            var old = decoded;
            frame.Source = decoded = bytes == null ? null : Decode(bytes);
            decodedAt = at;
            old?.Dispose();
            slate.IsVisible = bytes == null;
        }

        // Borrow a strip frame while dragging. Only release requests a full preview.
        private void Scrub()
        {
            if (timeline.FrameNear(model.Head) is not { } near) return;
            frame.Source = near;
            slate.IsVisible = false;
        }

        private void ClearStrip(bool reset = false)
        {
            frame.Source = decoded;
            timeline.ClearSamples(painted.HasValue, reset);
            painted = null;
        }

        // Neither frames nor timers survive navigation. Rust owns the checked media
        // and drops its staging directory when the visit ends.
        public void Dispose()
        {
            if (closed) return;
            closed = true;
            ++refresh;
            host.InstallChanged -= Installed;
            host.SizeChanged -= Fit;
            StopPlayback();
            ShowFrame(null);
            ClearStrip(true);
            if (visit != 0 && !host.closing)
                host.Do(() => host.core.Call("focus-close", new { visit }));
        }

        private bool Covers(TimeCut view) => ready && view.Start >= availableFrom - .0001 && view.End <= availableTo + .0001;

        private async Task LoadView(bool force, bool playbackSeek = false, bool rescale = false)
        {
            if (!Active) return;
            if (!playbackSeek) StopPlayback();
            int ticket = ++refresh;
            bool Current() => Active && ticket == refresh;
            TimeCut Requested() => playbackSeek ? model.PlaybackPreview : model.Preview;
            if (!force && !playbackSeek)
            {
                // A wheel gesture or slider drag should redraw immediately but
                // settle before it starts any network or decoder work.
                await Task.Delay(rescale ? 150 : 75);
                if (!Current()) return;
            }
            bool reload = force || !Covers(Requested());
            try
            {
                if (reload)
                {
                    availableFrom = availableTo = -1;
                    long v = visit = ++host.nextVisit;
                    loading = true;
                    SetTransport();
                    ClearStrip(force);
                    if (!rescale) ShowFrame(null);
                    slate.Text = item.LiveTask != null ? T("正在优先下载选区…") : T("正在读取选区…");
                    if (!rescale) Status(slate.Text);
                    var meta = await host.core.Call("focus-open", new
                    {
                        visit = v, liveTask = item.LiveTask, asset = item.Asset, start = Requested().Start, local = host.local, page = item.Origin
                    });
                    if (!Current() || meta == null) return;
                    double duration = meta["duration"]!.GetValue<double>();
                    if (!ready || Math.Abs(duration - model.Duration) > .001)
                        model.SetMedia(duration, meta["fps"]?.GetValue<double>() ?? 0);
                    availableFrom = meta["from"]!.GetValue<double>();
                    availableTo = meta["to"]!.GetValue<double>();
                    hasAudio = meta["audio"]!.GetValue<bool>();
                    hasVideo = meta["video"]!.GetValue<bool>();
                    hasCaptions = meta["subtitles"]!.GetValue<bool>();
                    ready = true;
                    if (Str(meta, "warning") is { Length: > 0 } warning)
                        host.Alert(EngineMessage(warning));
                    slate.Text = hasVideo ? T("正在读取画面…") : T("音频选区");
                    Sync();
                    RebuildRanges();
                    SetTracks();
                    if (switched && tracks.SelectedIndex >= 0) host.Do(LoadCaptions);
                }
                if (!Current()) return;
                var view = Requested();
                bool needsFrame = hasVideo && !playbackSeek && (!rescale || decodedAt != model.Head) &&
                    model.Head >= availableFrom && model.Head <= availableTo;
                if (painted != view)
                {
                    ClearStrip();
                    if (!rescale && !playbackSeek) Status(T("正在绘制时间轴…"));
                    long v = visit;
                    var query = new { visit = v, start = Math.Max(view.Start, availableFrom), end = Math.Min(view.End, availableTo) };
                    timeline.Sample = new(query.start, query.end);
                    async Task Film()
                    {
                        var values = await host.core.Call("focus-film", query);
                        if (!Current() || values == null) return;
                        var film = new List<Bitmap>();
                        try { foreach (var value in values.AsArray()) film.Add(Decode(value!)); }
                        catch { foreach (var bitmap in film) bitmap.Dispose(); throw; }
                        timeline.Film = film;
                        timeline.InvalidateVisual();
                        if (frame.Source == null && values.AsArray().Count > 0 && Math.Abs(model.Head - query.start) < .001)
                            ShowFrame(values[0]);
                    }
                    async Task Wave()
                    {
                        var peaks = await host.core.Call("focus-wave", query);
                        if (!Current() || peaks == null) return;
                        timeline.Peaks = peaks.AsArray().Select(p => p!.GetValue<byte>()).ToArray();
                        timeline.InvalidateVisual();
                    }
                    var work = new List<Task>();
                    if (hasVideo) work.Add(Film());
                    if (hasAudio) work.Add(Wave());
                    if (needsFrame) work.Add(Still(ticket));
                    await Task.WhenAll(work);
                    if (!Current()) return;
                    painted = view;
                    if (!rescale && !playbackSeek) host.Reveal(timeline, 2);
                }
                else if (needsFrame) await Still(ticket);
                if (Current()) Status(item.LiveTask == null ? "" : T("已检查片段 · 完整文件仍需验证"));
            }
            catch (Exception error)
            {
                if (!Current()) return;
                if (reload && !rescale && !Covers(Requested())) ready = false;
                Status(EngineMessage(error.Message));
                slate.Text = T("预览不可用，可手动设置起止时间。");
                if (playbackSeek) throw;
            }
            finally
            {
                if (Current()) { loading = false; SetTransport(); }
            }
        }

        private async Task Still(int ticket)
        {
            await seekLock.WaitAsync();
            try
            {
                if (!Active || ticket != refresh || running) return;
                var startAt = model.Head;
                var picture = await host.core.Call("focus-frame", new { visit, start = startAt });
                if (Active && ticket == refresh && !running && !timeline.Dragging && startAt == model.Head)
                    ShowFrame(picture, startAt);
            }
            finally { seekLock.Release(); }
        }

        private void StopPlayback(bool restoreStrip = false)
        {
            if (!running) return;
            ++playing;
            playback?.Cancel();
            playback = null;
            if (listening && !host.closing)
            {
                var stop = new { visit, playback = playing };
                host.Do(() => host.core.Call("focus-stop", stop));
            }
            running = listening = false;
            SetTransport();
            if (restoreStrip && painted != model.Preview && Active)
                host.Do(() => LoadView(false, rescale: true));
        }

        private void TogglePlayback()
        {
            if (running && (!listening || !hasVideo)) StopPlayback(true);
            else host.Do(() => Play(!hasVideo));
        }
        private void ToggleListen()
        {
            if (listening) StopPlayback(true);
            else host.Do(() => Play(true));
        }

        private async Task Play(bool audio)
        {
            StopPlayback();
            int ticket = ++playing;
            using var token = new CancellationTokenSource();
            playback = token;
            running = true;
            listening = audio;
            SetTransport();
            bool Current() => Active && ticket == playing && !token.IsCancellationRequested;
            void Advance(double time)
            {
                model.Seek(time);
                model.Follow(time);
                UpdateClock();
            }
            var cut = model.Current;
            double at = model.Head >= cut.Start && model.Head < cut.End - .001 ? model.Head : cut.Start;
            try
            {
                // Decode at most three seconds at a time. Buffer one packet ahead,
                // never the whole selection, and drive the playhead by a monotonic clock.
                do
                {
                    Task<JsonNode?>? pending = null;
                    while (Current() && at < cut.End - .0001)
                    {
                        model.Seek(at);
                        if (at >= model.View.End - .000001 || at < model.View.Start) model.SetView(at);
                        if (painted != model.PlaybackPreview || !Covers(model.PlaybackPreview))
                            await LoadView(false, true);
                        if (!Current()) break;
                        double limit = Math.Min(model.PlaybackPreview.End, cut.End);
                        var stop = Math.Min(at + (audio ? 12 : 3), limit);
                        if (stop <= at) break;
                        if (audio)
                        {
                            var task = host.core.Call("focus-listen", new { visit, playback = ticket, start = at, end = stop });
                            var clock = Stopwatch.StartNew();
                            while (!task.IsCompleted && Current())
                            {
                                Advance(Math.Min(stop, at + clock.Elapsed.TotalSeconds));
                                await Task.WhenAny(task, Task.Delay(45, token.Token));
                            }
                            await task;
                        }
                        else
                        {
                            Task<JsonNode?> Packet(double t) => host.core.Call("focus-play",
                                new { visit, start = t, end = Math.Min(limit, t + 3) });
                            var bytes = await (pending ?? Packet(at));
                            if (!Current() || bytes == null) return;
                            var sequence = bytes.AsArray();
                            pending = stop < limit - .0001 ? Packet(stop) : null;
                            if (pending != null)
                                _ = pending.ContinueWith(t => _ = t.Exception, TaskContinuationOptions.OnlyOnFaulted);
                            var clock = Stopwatch.StartNew();
                            for (int i = 0; i < sequence.Count && Current(); ++i)
                            {
                                double t = at + i / 12d;
                                if (t >= stop) break;
                                if (clock.Elapsed.TotalSeconds < (i + 1) / 12d)
                                {
                                    ShowFrame(sequence[i], t);
                                    Advance(t);
                                }
                                double delay = Math.Min((i + 1) / 12d, stop - at) - clock.Elapsed.TotalSeconds;
                                if (delay > 0) await Task.Delay(TimeSpan.FromSeconds(delay), token.Token);
                            }
                        }
                        at = stop;
                    }
                    if (!Current()) break;
                    Advance(cut.End);
                    at = cut.Start;
                } while (Current() && loopEnabled);
                if (Current() && painted != model.Preview) StopPlayback(true);
            }
            catch (OperationCanceledException) when (!Current()) { }
            catch (Exception error) { if (Current()) Status(EngineMessage(error.Message)); }
            finally
            {
                if (Current()) { running = listening = false; playback = null; SetTransport(); }
            }
        }

        private void SetTracks()
        {
            updating = true;
            try
            {
                sidecars.Clear();
                if (hasCaptions) sidecars.Add((T("内嵌字幕"), null));
                foreach (var a in item.Captions)
                    sidecars.Add((Str(a, "title"), a));
                if (item.Subtitle != null && sidecars.All(s => s.Asset != item.Subtitle))
                    sidecars.Add((Str(item.Subtitle, "title"), item.Subtitle));
                tracks.ItemsSource = sidecars.Select(s => s.Name).ToArray();
                tracks.SelectedIndex = sidecars.Count == 0 ? -1 : Math.Max(0, sidecars.FindIndex(s => s.Asset == item.Subtitle));
                item.Subtitle = tracks.SelectedIndex < 0 ? null : sidecars[tracks.SelectedIndex].Asset;
                tracks.IsEnabled = sidecars.Count > 0;
                tracks.PlaceholderText = T("导入字幕");
                if (sidecars.Count == 0) RenderCaptions();
            }
            finally { updating = false; }
        }

        private async Task ImportCaptions()
        {
            var files = await host.StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
            {
                Title = T("导入字幕"), AllowMultiple = false,
                FileTypeFilter = [new FilePickerFileType(T("文字字幕")) { Patterns = MaterialTypes.CaptionPatterns }]
            });
            if (!Active || files.FirstOrDefault()?.TryGetLocalPath() is not { } path) return;
            item.Subtitle = new JsonObject { ["url"] = LocalFileUri(path).AbsoluteUri, ["kind"] = "file", ["title"] = Path.GetFileName(path) };
            SetTracks();
            await LoadCaptions();
        }

        private async Task LoadCaptions()
        {
            int seq = ++cueTicket;
            if (!Active || tracks.SelectedIndex < 0 || tracks.SelectedIndex >= sidecars.Count) return;
            var target = item.Subtitle = sidecars[tracks.SelectedIndex].Asset;
            if (visit == 0 && target != null) visit = ++host.nextVisit;
            captions.Children.Clear();
            cues.Clear();
            captions.Children.Add(Text(T("正在载入…"), 13, Muted));
            try
            {
                var values = target == null ? await host.core.Call("focus-captions", new { visit })
                    : await host.core.Call("focus-sidecar", new { visit, asset = target, local = host.local, page = item.Origin });
                if (!Active || seq != cueTicket || values == null) return;
                foreach (var cue in values.AsArray().OfType<JsonObject>())
                    cues.Add((new TimeCut(cue["start"]!.GetValue<double>(), cue["end"]!.GetValue<double>()), Str(cue, "text")));
                if (item.IsTranscript && cues.Count > 0)
                {
                    model.SetMedia(cues.Max(c => c.Cut.End), 0);
                    if (!ready && item.Cuts.Length == 0) model.Replace(cues[0].Cut);
                    else model.Follow(model.Head);
                    ready = true;
                    timeline.Lines = cues.Select(c => c.Cut).ToArray();
                    Sync();
                    RebuildRanges();
                }
                RenderCaptions();
            }
            catch (Exception e)
            {
                if (!Active || seq != cueTicket) return;
                captions.Children.Clear();
                captions.Children.Add(Text(EngineMessage(e.Message), 13, Muted));
            }
        }

        private void RenderCaptions()
        {
            captions.Children.Clear();
            string term = search.Text?.Trim() ?? "";
            var matching = cues.Where(c => c.Text.Contains(term, StringComparison.CurrentCultureIgnoreCase)).ToArray();
            RenderPage(matching, 0);
            if (captions.Children.Count == 0)
                captions.Children.Add(Text(tracks.SelectedIndex < 0 ? T("请选择字幕轨道或导入文字字幕。") : T("没有匹配的字幕。"), 13, Muted));
        }

        private void RenderPage((TimeCut Cut, string Text)[] matches, int offset)
        {
            foreach (var entry in matches.Skip(offset).Take(60))
            {
                var line = Button(entry.Text, () => { model.Replace(entry.Cut); Changed(true); }, "flat");
                var text = Text(entry.Text, 13);
                text.MaxLines = 3;
                text.TextTrimming = TextTrimming.CharacterEllipsis;
                line.Content = Columns("Auto,*", Text(TimeCut.Stamp(entry.Cut.Start), 12, Teal, true), text);
                line.HorizontalAlignment = HorizontalAlignment.Stretch;
                line.HorizontalContentAlignment = HorizontalAlignment.Stretch;
                captions.Children.Add(line);
            }
            int remaining = matches.Length - offset - 60;
            if (remaining > 0)
            {
                var more = Button(T("再显示 {0} 项", Math.Min(60, remaining)), () => { }, "task");
                more.Click += (_, _) => { captions.Children.Remove(more); RenderPage(matches, offset + 60); };
                captions.Children.Add(more);
            }
        }
    }
}
