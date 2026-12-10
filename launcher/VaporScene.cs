using System.Windows;
using System.Windows.Media;

namespace Victory.Launcher;

// Original vector scenery, embedded in the launcher. No external artwork or assets.
internal sealed class VaporScene : FrameworkElement
{
    public VaporScene() { IsHitTestVisible = false; ClipToBounds = true; }

    protected override void OnRender(DrawingContext drawing)
    {
        double width = ActualWidth, height = ActualHeight;
        if (width <= 0 || height <= 0) return;
        drawing.DrawRectangle(new LinearGradientBrush(Color.FromRgb(35, 17, 58), Color.FromRgb(16, 17, 35), 90), null, new Rect(0, 0, width, height));
        double scale = Math.Min(width / 900, height / 620);
        drawing.PushTransform(new TranslateTransform(width - 900 * scale, (height - 620 * scale) / 2));
        drawing.PushTransform(new ScaleTransform(scale, scale));
        var glow = new RadialGradientBrush(Color.FromArgb(115, 252, 119, 201), Color.FromArgb(0, 252, 119, 201));
        drawing.DrawEllipse(glow, null, new Point(695, 259), 260, 260);
        var sun = new LinearGradientBrush(Color.FromRgb(255, 168, 207), Color.FromRgb(228, 100, 191), 90);
        drawing.PushClip(new EllipseGeometry(new Point(697, 242), 101, 101));
        for (int stripe = 0; stripe < 12; stripe++)
        {
            double y = 141 + stripe * 18;
            drawing.DrawRectangle(sun, null, new Rect(590, y, 214, stripe < 5 ? 18 : 11));
        }
        drawing.Pop();
        var horizon = new Pen(new SolidColorBrush(Color.FromArgb(90, 133, 239, 191)), 1);
        drawing.DrawLine(horizon, new Point(0, 430), new Point(900, 430));
        var grid = new Pen(new SolidColorBrush(Color.FromArgb(26, 133, 239, 191)), 1);
        for (int line = 0; line < 11; line++)
        {
            double y = 430 + Math.Pow(line / 10d, 2) * 190;
            drawing.DrawLine(grid, new Point(0, y), new Point(900, y));
        }
        for (int line = -6; line < 10; line++)
            drawing.DrawLine(grid, new Point(510, 430), new Point(line * 140, 620));
        Palm(drawing, 784, 535, 0.97, false);
        Palm(drawing, 620, 486, 0.57, true);
        drawing.Pop(); drawing.Pop();
        // A quiet left side keeps the profile and primary action legible.
        drawing.DrawRectangle(new LinearGradientBrush(new GradientStopCollection
        {
            new(Color.FromArgb(245, 21, 15, 36), 0), new(Color.FromArgb(185, 21, 15, 36), 0.43), new(Color.FromArgb(0, 21, 15, 36), 0.85)
        }, new Point(0, 0), new Point(1, 0)), null, new Rect(0, 0, width, height));
    }

    private static void Palm(DrawingContext drawing, double x, double y, double scale, bool mirror)
    {
        drawing.PushTransform(new TranslateTransform(x, y));
        drawing.PushTransform(new ScaleTransform(mirror ? -scale : scale, scale));
        var ink = new SolidColorBrush(Color.FromRgb(96, 213, 174));
        var trunk = Geometry.Parse("M 0,0 C -26,-69 -38,-149 -29,-241 L -17,-241 C -26,-150 -13,-71 11,0 Z");
        drawing.DrawGeometry(ink, null, trunk);
        string[] fronds = [
            "M -24,-240 C -79,-279 -124,-266 -151,-221 C -108,-246 -77,-235 -24,-240 Z",
            "M -24,-240 C -89,-244 -132,-216 -140,-171 C -106,-210 -75,-210 -24,-240 Z",
            "M -24,-240 C -49,-305 -97,-317 -131,-289 C -87,-292 -64,-269 -24,-240 Z",
            "M -24,-240 C -23,-302 4,-328 41,-320 C 7,-298 -3,-270 -24,-240 Z",
            "M -24,-240 C 26,-297 77,-289 106,-255 C 64,-267 22,-254 -24,-240 Z",
            "M -24,-240 C 45,-253 100,-218 108,-174 C 74,-211 30,-214 -24,-240 Z",
            "M -24,-240 C 24,-221 48,-183 40,-146 C 26,-184 3,-208 -24,-240 Z"
        ];
        foreach (string frond in fronds) drawing.DrawGeometry(ink, null, Geometry.Parse(frond));
        drawing.Pop(); drawing.Pop();
    }
}
