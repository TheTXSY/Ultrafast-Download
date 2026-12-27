using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

// The engraving is drawn once per layout size, in the space left by the actual heading.
internal sealed class PorcelainFlow : Control
{
    private static Pen Hairline(string color, double thickness)
    {
        var ink = Color.Parse(color);
        var clear = Color.FromArgb(0, ink.R, ink.G, ink.B);
        return new Pen(new LinearGradientBrush
        {
            EndPoint = new RelativePoint(1, 0, RelativeUnit.Relative),
            GradientStops = [new GradientStop(clear, 0), new GradientStop(ink, .34),
                new GradientStop(ink, .77), new GradientStop(clear, 1)]
        }, thickness);
    }

    private static readonly Pen Jade = Hairline("#783F9282", .85);
    private static readonly Pen Sky = Hairline("#68629DAE", .8);
    private static readonly Pen Etching = Hairline("#88FFFFFF", .8);

    private Size size;
    private StreamGeometry? jadeLines, skyLines;

    public override void Render(DrawingContext context)
    {
        if (Bounds.Width < 1 || Bounds.Height < 1) return;
        if (size != Bounds.Size)
        {
            size = Bounds.Size;
            jadeLines = Lines(size, true);
            skyLines = Lines(size, false);
        }
        using (context.PushTransform(Matrix.CreateTranslation(0, 1)))
            context.DrawGeometry(null, Etching, jadeLines!);
        context.DrawGeometry(null, Sky, skyLines!);
        context.DrawGeometry(null, Jade, jadeLines!);
    }

    // Keep two paths for this size only. All threads share the same ink ramp.
    private static StreamGeometry Lines(Size size, bool jade)
    {
        Point At(double x, double y) => new(x * size.Width, y * size.Height);
        var lines = new StreamGeometry();
        using var path = lines.Open();
        int count = jade ? 14 : 9;
        for (int i = 0; i <= count; i++)
        {
            double t = (double)i / count;
            if (jade)
            {
                path.BeginFigure(At(0, .76 + .09 * t), false);
                path.CubicBezierTo(At(.19, .8 - .15 * t), At(.23, .07 + 1.12 * t), At(.46, .5 + .16 * t));
                path.CubicBezierTo(At(.63, .85 - .68 * t), At(.63, -.16 + .74 * t), At(.78, .24 + .34 * t));
                path.CubicBezierTo(At(.88, .5 + .09 * t), At(.91, .59 - .67 * t), At(1, .33 - .16 * t));
            }
            else
            {
                path.BeginFigure(At(.05, .46 + .21 * t), false);
                path.CubicBezierTo(At(.22, .33 + .62 * t), At(.26, .96 - .83 * t), At(.48, .5 + .3 * t));
                path.CubicBezierTo(At(.69, .12 + .88 * t), At(.77, .89 - 1.04 * t), At(1, .52 + .16 * t));
            }
            path.EndFigure(false);
        }
        return lines;
    }
}

// Small line illustrations share the perspective and ink of the UFD tray glyph.
internal sealed class EmptyMark(bool layers) : Control
{
    private static readonly Pen Outline = new(Brush.Parse("#76AA9F"), 1.2, lineJoin: PenLineJoin.Round);
    private static readonly Pen Stroke = new(Brush.Parse("#318173"), 2, lineCap: PenLineCap.Round, lineJoin: PenLineJoin.Round);
    private static readonly Pen Ripple = new(Brush.Parse("#A6B5D5CC"), 1, lineCap: PenLineCap.Round);
    private static readonly Geometry Ripples = Geometry.Parse("M-12 37Q-5 34 3 37T18 37 M4 43Q11 40 19 43 M94 37Q101 34 109 37T124 37 M93 43Q100 40 108 43");
    private static readonly Geometry Tray = Geometry.Parse("M27 41L36 23Q37 21 40 21H72Q75 21 76 23L85 41V54Q85 58 81 58H31Q27 58 27 54Z");
    private static readonly Geometry Lip = Geometry.Parse("M27 41H44Q47 41 48 44C50 50 62 50 64 44Q65 41 68 41H85V54Q85 58 81 58H31Q27 58 27 54Z");
    private static readonly Geometry Arrow = Geometry.Parse("M56 8V35 M48 27L56 35L64 27");
    private static readonly Geometry Layer = Geometry.Parse("M24 22L53 9Q56 8 59 9L88 22Q91 24 88 26L59 39Q56 40 53 39L24 26Q21 24 24 22Z");
    private static readonly IBrush Celadon = Brush.Parse("#CDE7DE");
    private static readonly IBrush Light = Brush.Parse("#F5FBF8");
    private static readonly IBrush Shadow = Brush.Parse("#13288672");

    protected override Size MeasureOverride(Size availableSize) => new(112, 68);
    public override void Render(DrawingContext context)
    {
        using var center = context.PushTransform(Matrix.CreateTranslation((Bounds.Width - 112) / 2, 0));
        context.DrawGeometry(null, Ripple, Ripples);
        context.DrawEllipse(Shadow, null, new Point(56, 58), 42, 5);
        if (layers)
        {
            for (int i = 2; i >= 0; i--)
            {
                using var offset = context.PushTransform(Matrix.CreateTranslation(0, i * 10));
                context.DrawGeometry(i == 0 ? Light : Celadon, Outline, Layer);
            }
        }
        else
        {
            context.DrawGeometry(Mist, Outline, Tray);
            context.DrawGeometry(Celadon, Outline, Lip);
            context.DrawGeometry(null, Stroke, Arrow);
        }
    }
}
