using Ufd.Desktop;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static void CheckMeters()
    {
        var progress = new MeterResponse();
        progress.Advance(.41, 1);
        progress.Advance(.44, 181d / 340);
        progress.Advance(.84, 60d / 340);
        Require(progress.Value is > .44 and < .84, "A late sample snapped the meter to its target.");
        foreach (double target in new[] { .84, 1, .02, .7, .55, 0, 1 })
        {
            for (int i = 0; i < 24; i++)
            {
                double last = progress.Value;
                progress.Advance(target, 1d / 24);
                Require(progress.Value >= Math.Min(last, target) && progress.Value <= Math.Max(last, target),
                    "The meter reversed or overshot after a target change.");
            }
            Require(Math.Abs(progress.Value - target) < .002, "The meter did not converge.");
        }
        progress.Advance(0, 1);
        Require(progress.Value == 0, "The meter did not reset exactly.");

        // Sample the actual control points independently of the graph's tip calculation.
        var random = new Random(17344);
        for (int i = 0; i < 100_000; i++)
        {
            double previous = random.NextDouble(), a = random.NextDouble();
            double b = i % 31 == 0 ? a : random.NextDouble(), next = random.NextDouble();
            double outgoing = NetworkTrend.SlopeHandle(a - previous, b - a);
            double incoming = NetworkTrend.SlopeHandle(b - a, next - b);
            double last = a;
            for (int j = 0; j <= 32; j++)
            {
                double t = j / 32d, u = 1 - t;
                double end = u * u * u * a + 3 * u * u * t * (a + outgoing) + 3 * u * t * t * b + t * t * t * b;
                double y = end - 3 * u * t * t * incoming;
                Require(Math.Abs(end - NetworkTrend.TipHeight(a, b, outgoing, u)) < 1e-12,
                    "The speed indicator left the moving graph.");
                Require(y >= Math.Min(a, b) - 1e-12 && y <= Math.Max(a, b) + 1e-12 && (y - last) * (b - a) >= -1e-12,
                    "The history graph added a peak or dip between measurements.");
                last = y;
            }
        }
        Console.WriteLine("PASS meter retargeting and 100,000 monotone graph segments with a moving tip.");
    }
}
