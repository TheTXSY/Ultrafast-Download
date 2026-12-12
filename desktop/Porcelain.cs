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

    public override void Render(DrawingContext context)
    {
        double w = Bounds.Width, h = Bounds.Height;
        if (w < 1 || h < 1)
            return;
        Point At(double x, double y) => new(x * w, y * h);
        for (int i = 0; i <= 18; i++)
        {
            double t = i / 18d;
            var thread = new StreamGeometry();
            using (var path = thread.Open())
            {
                path.BeginFigure(At(0, .73 + .13 * t), false);
                path.CubicBezierTo(At(.17, .78 - .03 * t), At(.24, -.07 + 1.20 * t), At(.42, .47 + .16 * t));
                path.CubicBezierTo(At(.57, .92 - .72 * t), At(.61, -.23 + .60 * t), At(.76, .24 + .33 * t));
                path.CubicBezierTo(At(.86, .55 + .13 * t), At(.9, .70 - .76 * t), At(1, .33 - .21 * t));
                path.EndFigure(false);
            }
            context.DrawGeometry(null, Jade, thread);
            using var relief = context.PushTransform(Matrix.CreateTranslation(0, 1));
            context.DrawGeometry(null, Etching, thread);
        }
        for (int i = 0; i <= 11; i++)
        {
            double t = i / 11d;
            var thread = new StreamGeometry();
            using (var path = thread.Open())
            {
                path.BeginFigure(At(.04, .35 + .29 * t), false);
                path.CubicBezierTo(At(.22, .33 + .66 * t), At(.24, 1.06 - .82 * t), At(.48, .52 + .29 * t));
                path.CubicBezierTo(At(.66, .11 + .95 * t), At(.76, .89 - 1.08 * t), At(1, .51 + .21 * t));
                path.EndFigure(false);
            }
            context.DrawGeometry(null, Sky, thread);
        }
    }
}

// Small line illustrations share the perspective and ink of the UFD tray glyph.
internal sealed class EmptyMark(bool layers) : Control
{
    private static readonly Pen Outline = new(Brush.Parse("#76AA9F"), 1.2, lineJoin: PenLineJoin.Round);
    private static readonly Pen Stroke = new(Brush.Parse("#318173"), 2, lineCap: PenLineCap.Round, lineJoin: PenLineJoin.Round);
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
