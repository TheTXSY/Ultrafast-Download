using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia.Threading;

namespace Ufd.Desktop;

internal sealed class CoreClient
{
    private readonly ConcurrentDictionary<long, TaskCompletionSource<JsonNode?>> pending = new();
    private readonly SemaphoreSlim writer = new(1);
    private Process? process;
    private long sequence;
    private volatile bool closing;
    public event Action<string, JsonNode?>? Notification;

    public void Start(string? directory)
    {
        var file = Path.Combine(AppContext.BaseDirectory, OperatingSystem.IsWindows() ? "ufd-cli.exe" : "ufd-cli");
        var info = new ProcessStartInfo(file)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            StandardInputEncoding = new UTF8Encoding(false),
            StandardOutputEncoding = Encoding.UTF8
        };
        if (directory != null)
        {
            info.ArgumentList.Add("--data-dir");
            info.ArgumentList.Add(Path.GetFullPath(directory));
        }
        info.ArgumentList.Add("desktop-session");
        process = Process.Start(info) ?? throw new IOException(T("下载核心启动失败"));
        _ = ReadLoop(process);
    }

    public async Task<JsonNode?> Call(string op, object? args = null)
    {
        var child = process;
        if (closing || child == null || child.HasExited)
            throw new IOException(T("下载核心未连接"));
        var id = Interlocked.Increment(ref sequence);
        var packet = JsonSerializer.SerializeToNode(args) as JsonObject ?? new JsonObject();
        packet["op"] = op;
        packet["id"] = id;
        var answer = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending[id] = answer;
        try
        {
            await writer.WaitAsync().ConfigureAwait(false);
            try
            {
                await child.StandardInput.WriteLineAsync(packet.ToJsonString()).ConfigureAwait(false);
            }
            finally { writer.Release(); }
            return await answer.Task.ConfigureAwait(false);
        }
        finally { pending.TryRemove(id, out _); }
    }

    private async Task ReadLoop(Process child)
    {
        string problem = T("下载核心已退出");
        try
        {
            while (await child.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                if (JsonNode.Parse(line) is not JsonObject packet)
                    continue;
                if (packet["id"] is { } id && pending.TryGetValue(id.GetValue<long>(), out var reply))
                {
                    if (packet["error"] is { } error)
                        reply.TrySetException(new IOException(error.ToString()));
                    else
                        reply.TrySetResult(packet["value"]);
                }
                else if (packet["event"]?.ToString() is { } name)
                {
                    Dispatcher.UIThread.Post(() => { if (!closing) Notification?.Invoke(name, packet["value"]); });
                }
            }
        }
        catch (Exception e) { problem = e.Message; }
        finally
        {
            foreach (var reply in pending.Values)
                reply.TrySetException(new IOException(problem));
            if (!closing)
                Dispatcher.UIThread.Post(() => Notification?.Invoke("offline", JsonValue.Create(problem)));
        }
    }

    public async Task Close()
    {
        closing = true;
        if (process is not { } child)
            return;
        try
        {
            await writer.WaitAsync();
            try
            {
                child.StandardInput.Close();
            }
            finally { writer.Release(); }
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(6));
            try
            {
                await child.WaitForExitAsync(timeout.Token);
            }
            catch (OperationCanceledException) { if (!child.HasExited) child.Kill(entireProcessTree: true); }
        }
        finally { child.Dispose(); }
    }
}
