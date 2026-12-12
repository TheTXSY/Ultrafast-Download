using System.Diagnostics;
using Avalonia.Controls;

namespace Ufd.Desktop;

// UI-thread only. A visual owns one finite animation. Replacing it keeps other visuals on the same frame clock.
internal sealed class MotionTimeline(Window owner)
{
    private sealed class Track(long start, double seconds, Action<double> draw, bool tracking)
    {
        public long Start = start, Previous = start;
        public readonly double Seconds = seconds;
        public readonly Action<double> Draw = draw;
        public readonly bool Tracking = tracking;
    }
    private readonly Dictionary<Control, Track> active = [];
    private readonly List<KeyValuePair<Control, Track>> frame = [];
    private bool scheduled;
    public bool Reduced { get; private set; }
    public bool IsMoving(Control control) => active.ContainsKey(control);
    public void Cancel(Control control) => active.Remove(control);

    public void SetReduced(bool reduced)
    {
        Reduced = reduced;
        if (!reduced || active.Count == 0)
            return;
        var pending = active.Values.ToArray();
        active.Clear();
        foreach (var track in pending)
            track.Draw(1);
    }

    public void Play(Control control, double seconds, Action<double> draw) => Start(control, seconds, draw, false);

    // Live meters read their current targets on each frame. A new sample moves
    // the settling deadline, without restarting motion or discarding velocity.
    public void Follow(Control control, double seconds, Action<double> advance) => Start(control, seconds, advance, true);

    private void Start(Control control, double seconds, Action<double> draw, bool tracking)
    {
        if (Reduced || !control.IsEffectivelyVisible || TopLevel.GetTopLevel(control) != owner)
        {
            Cancel(control);
            draw(1);
            return;
        }
        long now = Stopwatch.GetTimestamp();
        if (tracking && active.TryGetValue(control, out var current) && current.Tracking)
        {
            current.Start = now;
            return;
        }
        active[control] = new Track(now, seconds, draw, tracking);
        if (!tracking)
            draw(0);
        Schedule();
    }

    private void Schedule()
    {
        if (scheduled || active.Count == 0)
            return;
        scheduled = true;
        owner.RequestAnimationFrame(Tick);
    }

    private void Tick(TimeSpan timestamp)
    {
        var now = Stopwatch.GetTimestamp();
        frame.AddRange(active);
        foreach (var (control, track) in frame)
        {
            if (!active.TryGetValue(control, out var current) || !ReferenceEquals(current, track))
                continue;
            double t = control.IsEffectivelyVisible && TopLevel.GetTopLevel(control) == owner
                ? Math.Clamp(Stopwatch.GetElapsedTime(track.Start, now).TotalSeconds / track.Seconds, 0, 1) : 1;
            if (t == 1)
                active.Remove(control);
            else if (track.Tracking)
            {
                t = Math.Clamp(Stopwatch.GetElapsedTime(track.Previous, now).TotalSeconds / track.Seconds, 0, 1);
                track.Previous = now;
            }
            track.Draw(t);
        }
        frame.Clear();
        scheduled = false;
        Schedule();
    }
    public static double Ease(double t) => 1 - Math.Pow(1 - t, 3);
    public static double Smooth(double t) => t * t * (3 - 2 * t);
    public static double Mix(double from, double to, double t) => from + (to - from) * t;
}

// Closed-form critically damped response. Limit incoming velocity so a meter
// never overshoots a new target, including when a download restarts or stalls.
internal struct MeterResponse
{
    public double Value { get; private set; }
    private double velocity;

    public void Advance(double target, double step)
    {
        if (step >= 1)
        {
            Value = target;
            velocity = 0;
            return;
        }
        const double damping = 9;
        double delta = Value - target;
        double limit = -damping * delta;
        velocity = Math.Clamp(velocity, Math.Min(0, limit), Math.Max(0, limit));
        double drift = (velocity - limit) * step;
        double decay = Math.Exp(-damping * step);
        Value = target + (delta + drift) * decay;
        velocity = (velocity - damping * drift) * decay;
    }
}
