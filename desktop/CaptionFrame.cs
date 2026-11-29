using System;
using System.Globalization;
using System.IO;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace NowSub.Desktop
{
    internal sealed class CaptionSettings
    {
        public string Font;
        public double Size = 50;
        public double Hold = 4;
        public double Outline = 8;
        public double Shadow = 55;
        public double ShadowBlur = 5;
        public double ShadowDistance = 3;
        public Color TextColor = Colors.White;
        public Color OutlineColor = Colors.Black;
    }

    internal static class CaptionFrame
    {
        internal const int ShadowTravel = 32;

        public static RenderTargetBitmap Draw(string text, CaptionSettings settings)
        {
            if (String.IsNullOrWhiteSpace(text)) return null;
            var family = settings.Font == null ? SystemFonts.MessageFontFamily : new FontFamily(settings.Font);
            var typeface = new Typeface(family, FontStyles.Normal, FontWeights.Bold, FontStretches.Normal);
            var formatted = new FormattedText(text, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
                typeface, settings.Size, Brushes.White, 1.0);
            formatted.MaxTextWidth = 860;
            formatted.MaxLineCount = 3;
            formatted.Trimming = TextTrimming.CharacterEllipsis;
            formatted.TextAlignment = TextAlignment.Center;

            Geometry glyphs = formatted.BuildGeometry(new Point());
            Rect ink = glyphs.Bounds;
            if (ink.IsEmpty || ink.Width <= 0 || ink.Height <= 0) return null;

            double padding = Math.Ceiling(settings.Outline / 2 + settings.ShadowBlur * 2 + 6);
            int width = (int)Math.Ceiling(ink.Width + padding * 2);
            // Reserve the maximum shadow travel below the text so changing it leaves the glyphs in place.
            int height = (int)Math.Ceiling(ink.Height + padding * 2) + ShadowTravel;
            var visual = new DrawingVisual();
            var outline = new SolidColorBrush(settings.OutlineColor);
            var fill = new SolidColorBrush(settings.TextColor);
            var stroke = settings.Outline > 0 ? new Pen(outline, settings.Outline) { LineJoin = PenLineJoin.Round } : null;
            using (DrawingContext canvas = visual.RenderOpen())
            {
                canvas.PushTransform(new TranslateTransform(padding - ink.Left, padding - ink.Top));
                if (settings.Shadow > 0) DrawShadow(canvas, glyphs, settings);
                if (stroke != null) canvas.DrawGeometry(outline, stroke, glyphs);
                canvas.DrawGeometry(fill, null, glyphs);
                canvas.Pop();
            }

            var frame = new RenderTargetBitmap(width, height, 96, 96, PixelFormats.Pbgra32);
            frame.Render(visual);
            frame.Freeze();
            return frame;
        }

        private static void DrawShadow(DrawingContext canvas, Geometry glyphs, CaptionSettings settings)
        {
            // Composite the shadow once so increasing the blur does not increase peak opacity.
            canvas.PushOpacity(settings.Shadow / 100);
            canvas.PushTransform(new TranslateTransform(0, settings.ShadowDistance));
            int rings = settings.ShadowBlur == 0 ? 0 : 3;
            for (int ring = rings; ring > 0; ring--)
            {
                double width = settings.Outline + settings.ShadowBlur * ring;
                var pen = new Pen(new SolidColorBrush(Color.FromArgb((byte)(ring == 3 ? 24 : 50), 0, 0, 0)), width);
                pen.LineJoin = PenLineJoin.Round;
                canvas.DrawGeometry(null, pen, glyphs);
            }
            canvas.DrawGeometry(Brushes.Black, null, glyphs);
            canvas.Pop();
            canvas.Pop();
        }

        public static byte[] EncodePng(BitmapSource frame)
        {
            using (var stream = new MemoryStream())
            {
                // RenderTargetBitmap owns premultiplied BGRA. PNG carries straight RGBA.
                var straight = new FormatConvertedBitmap(frame, PixelFormats.Bgra32, null, 0);
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(straight));
                encoder.Save(stream);
                return stream.ToArray();
            }
        }
    }
}
