// System.Drawing.GdiNative на CoreCLR (22.12): то, что в своей среде делал Rust
// (crates/clr-vm/src/gdi.rs поверх crates/raster), - здесь на C# поверх Raster.*.
// Договор с Graphics тот же, массивами чисел (см. gdi.rs):
//
// цель int[8] - окно, ширина, высота, отсечение x, y, ширина, высота, флаги
// (1 сглаживание, 2 PixelOffsetMode.Half, 4 SourceCopy, 8 картинка без прозрачности);
// окно не меньше нуля - точки окна стола, иначе int[] точек Bitmap.
//
// Окно «без знания о масштабе» (Dpi.RenderScale > 1) больше координат программы:
// всё, что рисуется в него, растеризуется сразу в точках экрана (матрица x масштаб).

using System;
using System.Drawing.Drawing2D;
using System.Windows.Forms;
using FossAi.WinForms;
using FossAi.WinForms.Raster;
using FossAi.WinForms.Text;
using RasterPen = FossAi.WinForms.Raster.Pen;
using RasterFormat = FossAi.WinForms.Raster.PixelFormat;

namespace System.Drawing
{
    internal static unsafe partial class GdiNative
    {
        private const int FlagAntialias = 1;
        private const int FlagHalfPixel = 2;
        private const int FlagSourceCopy = 4;
        private const int FlagOpaque = 8;

        private static int Flags(int[] target) => target != null && target.Length > 7 ? target[7] : 0;

        // Собрать цель и выполнить draw над ней. Окна или картинки нет - рисовать
        // некуда, и это не ошибка: форма могла закрыться между событиями.
        private static void WithTarget(int[] target, int[] image, int[] clipOps, float[] clipPoints, byte[] clipTypes, Action<Target, float> draw)
        {
            if (target == null || target.Length < 8)
            {
                throw new ArgumentException("drawing target is shorter than 8 numbers");
            }
            int window = target[0];
            int flags = target[7];
            double shift = (flags & FlagHalfPixel) != 0 ? 0.0 : 0.5;
            var compositing = (flags & FlagSourceCopy) != 0 ? Compositing.SourceCopy : Compositing.SourceOver;
            if (window >= 0)
            {
                if (!FreeOsWindow.Pixels(window, out uint* pixels, out int width, out int height, out bool redLow, out float scale))
                {
                    return;
                }
                var canvas = new Canvas(pixels, (long)width * height, width, height, redLow ? RasterFormat.Xbgr : RasterFormat.Xrgb);
                Run(canvas, target, clipOps, clipPoints, clipTypes, shift, compositing, scale, draw);
                return;
            }
            if (image == null)
            {
                return;
            }
            int iw = target[1], ih = target[2];
            if (iw <= 0 || ih <= 0)
            {
                return;
            }
            fixed (int* p = image)
            {
                var canvas = new Canvas((uint*)p, image.Length, iw, ih, (flags & FlagOpaque) != 0 ? RasterFormat.Xrgb : RasterFormat.Argb);
                Run(canvas, target, clipOps, clipPoints, clipTypes, shift, compositing, 1f, draw);
            }
        }

        private static void Run(Canvas canvas, int[] target, int[] clipOps, float[] clipPoints, byte[] clipTypes, double shift, Compositing compositing, float scale,
            Action<Target, float> draw)
        {
            int cx = target[3], cy = target[4], cw = Math.Max(target[5], 0), ch = Math.Max(target[6], 0);
            Bounds clip = scale == 1f
                ? new Bounds(cx, cy, cx + cw, cy + ch)
                : new Bounds(Scaled(cx, scale), Scaled(cy, scale), Scaled(cx + cw, scale), Scaled(cy + ch, scale));
            Bounds visible = clip.Intersect(canvas.Bounds);
            Mask mask = null;
            if (clipOps != null)
            {
                var elements = RegionProgram.Decode(clipOps, clipPoints, clipTypes);
                var toCanvas = new RMatrix(scale, 0, 0, scale, 0, 0).Translated(shift, shift);
                mask = RegionProgram.BuildMask(elements, toCanvas, visible);
            }
            var t = new Target { Canvas = canvas, Compositing = compositing, Clip = visible, Mask = mask, Shift = shift };
            draw(t, scale);
        }

        // Координата программы в точку экрана окна с масштабом: края соседних
        // прямоугольников сходятся без щелей.
        internal static int Scaled(int value, float scale) => (int)Math.Floor(value * (double)scale + 0.5);

        private static RMatrix? Matrix(float[] elements, float scale)
        {
            RMatrix? m = RMatrix.FromElements(elements);
            if (m == null || scale == 1f)
            {
                return m;
            }
            return m.Value.Then(new RMatrix(scale, 0, 0, scale, 0, 0));
        }

        private static Paint PaintOf(int[] ints, float[] floats, int[] texture, float scale)
        {
            ints ??= Array.Empty<int>();
            floats ??= Array.Empty<float>();
            int Int(int i) => i < ints.Length ? ints[i] : 0;
            int kind = Int(0);
            RMatrix BrushMatrix()
            {
                RMatrix m = RMatrix.FromElements(floats) ?? RMatrix.Identity;
                // Кисть получает точки экрана: сначала обратно в точки программы.
                return scale == 1f ? m : new RMatrix(1 / scale, 0, 0, 1 / scale, 0, 0).Then(m);
            }
            switch (kind)
            {
                case 1:
                {
                    int count = Math.Max(0, Math.Min(Int(2), ints.Length - 3));
                    var colors = new uint[count];
                    for (int i = 0; i < count; i++)
                    {
                        colors[i] = (uint)ints[3 + i];
                    }
                    float F(int i) => i < floats.Length ? floats[i] : 0;
                    var positions = floats.Length >= 10 + count ? floats.AsSpan(10, count).ToArray() : Array.Empty<float>();
                    return new Paint
                    {
                        Kind = 1,
                        ToBrush = BrushMatrix(),
                        Start = new RPoint(F(6), F(7)),
                        End = new RPoint(F(8), F(9)),
                        Positions = positions,
                        Colors = positions.Length == colors.Length ? colors : Array.Empty<uint>(),
                        Wrap = (Wrap)Math.Clamp(Int(1), 0, 4),
                    };
                }
                case 2:
                {
                    int w = Int(2), h = Int(3);
                    texture ??= Array.Empty<int>();
                    bool enough = w > 0 && h > 0 && (long)w * h <= texture.Length;
                    var pixels = new uint[texture.Length];
                    Buffer.BlockCopy(texture, 0, pixels, 0, texture.Length * 4);
                    return new Paint
                    {
                        Kind = 2,
                        ToBrush = BrushMatrix(),
                        Texture = pixels,
                        TextureWidth = enough ? w : 0,
                        TextureHeight = enough ? h : 0,
                        Wrap = (Wrap)Math.Clamp(Int(1), 0, 4),
                    };
                }
                default:
                    return Paint.OfSolid((uint)Int(2));
            }
        }

        internal static void FillPath(int[] target, int[] image, int[] clipOps, float[] clipPoints, byte[] clipTypes, float[] points, byte[] types,
            float[] matrix, int fillMode, int[] paintInts, float[] paintFloats, int[] texture)
        {
            bool antialias = (Flags(target) & FlagAntialias) != 0;
            var rule = fillMode == 1 ? FillRule.NonZero : FillRule.EvenOdd;
            WithTarget(target, image, clipOps, clipPoints, clipTypes, (t, scale) =>
            {
                RMatrix? m = Matrix(matrix, scale);
                if (m == null)
                {
                    return;
                }
                Draw.FillPath(t, PaintOf(paintInts, paintFloats, texture, scale), points, types, m.Value, rule, antialias);
            });
        }

        internal static void StrokePath(int[] target, int[] image, int[] clipOps, float[] clipPoints, byte[] clipTypes, float[] points, byte[] types,
            float[] matrix, float[] pen, int[] penInts, int[] paintInts, float[] paintFloats, int[] texture)
        {
            if (pen == null || pen.Length < 3)
            {
                return;
            }
            bool antialias = (Flags(target) & FlagAntialias) != 0;
            int Code(int i) => penInts != null && i < penInts.Length ? penInts[i] : 0;
            var rasterPen = new RasterPen
            {
                Width = pen[0],
                Join = RasterPen.JoinFrom(Code(0)),
                StartCap = RasterPen.CapFrom(Code(1)),
                EndCap = RasterPen.CapFrom(Code(2)),
                MiterLimit = pen[1],
                DashOffset = pen[2],
                Dashes = pen.Length > 3 ? pen.AsSpan(3).ToArray() : Array.Empty<float>(),
            };
            WithTarget(target, image, clipOps, clipPoints, clipTypes, (t, scale) =>
            {
                RMatrix? m = Matrix(matrix, scale);
                if (m == null)
                {
                    return;
                }
                Draw.StrokePath(t, PaintOf(paintInts, paintFloats, texture, scale), points, types, m.Value, rasterPen, antialias);
            });
        }

        // Прямоугольник в целых точках устройства сплошным цветом - то, чем рисуют
        // элементы WinForms (сотни за кадр).
        internal static void FillRect(int[] target, int[] image, int x, int y, int width, int height, int argb)
        {
            if (width <= 0 || height <= 0)
            {
                return;
            }
            WithTarget(target, image, null, null, null, (t, scale) =>
            {
                Bounds area = scale == 1f
                    ? new Bounds(x, y, x + width, y + height)
                    : new Bounds(Scaled(x, scale), Scaled(y, scale), Scaled(x + width, scale), Scaled(y + height, scale));
                area = area.Intersect(t.Area);
                uint color = (uint)argb;
                if (t.Mask == null && ((color >> 24) == 0xFF || t.Compositing == Compositing.SourceCopy))
                {
                    // Как Canvas.Blend: SourceCopy полностью прозрачного - ноль целиком.
                    uint fill = t.Compositing == Compositing.SourceCopy && (color >> 24) == 0 ? 0 : color;
                    for (int py = area.Y0; py < area.Y1; py++)
                    {
                        t.Canvas.FillSpan(area.X0, area.X1, py, fill);
                    }
                    return;
                }
                for (int py = area.Y0; py < area.Y1; py++)
                {
                    for (int px = area.X0; px < area.X1; px++)
                    {
                        t.Canvas.Blend(px, py, color, 255, t.Compositing);
                    }
                }
            });
        }

        internal static void DrawImage(int[] target, int[] image, int[] clipOps, float[] clipPoints, byte[] clipTypes, int[] source, int sourceWidth,
            int sourceHeight, float[] part, float[] toDevice, int interpolation, int opacity)
        {
            if (source == null)
            {
                throw new ArgumentNullException("image");
            }
            if (sourceWidth <= 0 || sourceHeight <= 0 || part == null || part.Length < 4)
            {
                return;
            }
            if ((long)sourceWidth * sourceHeight > source.Length)
            {
                throw new ArgumentException("Parameter is not valid.");
            }
            var pixels = new uint[source.Length];
            Buffer.BlockCopy(source, 0, pixels, 0, source.Length * 4);
            byte alpha = (byte)Math.Clamp(opacity, 0, 255);
            WithTarget(target, image, clipOps, clipPoints, clipTypes, (t, scale) =>
            {
                RMatrix? m = Matrix(toDevice, scale);
                if (m == null)
                {
                    return;
                }
                Draw.Image(t, pixels, sourceWidth, sourceHeight, part[0], part[1], part[2], part[3], m.Value, interpolation == 5, alpha);
            });
        }

        internal static bool RegionContains(int[] ops, float[] points, byte[] types, float x, float y) =>
            RegionProgram.Contains(RegionProgram.Decode(ops, points, types), x, y);

        internal static int RegionBounds(int[] ops, float[] points, byte[] types, float[] bounds)
        {
            int kind = RegionProgram.Extent(RegionProgram.Decode(ops, points, types), out double[] box);
            if (bounds != null && bounds.Length >= 4)
            {
                if (kind == 2)
                {
                    bounds[0] = (float)box[0];
                    bounds[1] = (float)box[1];
                    bounds[2] = (float)(box[2] - box[0]);
                    bounds[3] = (float)(box[3] - box[1]);
                }
                else
                {
                    Array.Clear(bounds, 0, 4);
                }
            }
            return kind;
        }

        // Строка шрифтом TrueType системы: left, top - верхний левый угол строки в
        // координатах программы, device - из них в точки устройства. Без поворота
        // глифы ставятся в целые точки (чёткие штрихи), иначе - маской с
        // преобразованием.
        internal static void DrawText(int[] target, int[] image, int[] clipOps, float[] clipPoints, byte[] clipTypes, string text, Font font, float left, float top,
            Drawing2D.Matrix device, int[] paintInts, float[] paintFloats, int[] texture)
        {
            if (string.IsNullOrEmpty(text) || font == null)
            {
                return;
            }
            float[] e = device.Elements;
            Face face = FontSystem.FaceFor(font.Name);
            float px = FontSystem.PixelSize(font);
            WithTarget(target, image, clipOps, clipPoints, clipTypes, (t, scale) =>
            {
                Paint paint = PaintOf(paintInts, paintFloats, texture, scale);
                double m11 = e[0] * scale, m12 = e[1] * scale, m21 = e[2] * scale, m22 = e[3] * scale;
                double dx = e[4] * scale, dy = e[5] * scale;
                bool straight = m12 == 0 && m21 == 0 && m11 > 0 && m22 > 0 && Math.Abs(m11 - m22) < 1e-6;
                if (straight)
                {
                    // Кегль в точках экрана: масштаб мира и окна уходит в растр.
                    float size = (float)(px * m11);
                    float embolden = FontSystem.Embolden(font, size);
                    double x0 = left * m11 + dx;
                    double baseline = Math.Round(top * m22 + dy + FontSystem.Ascent(face, size));
                    double pen = x0;
                    for (int i = 0; i < text.Length; i++)
                    {
                        int code = text[i];
                        if (char.IsHighSurrogate(text[i]) && i + 1 < text.Length && char.IsLowSurrogate(text[i + 1]))
                        {
                            code = char.ConvertToUtf32(text[i], text[i + 1]);
                            i++;
                        }
                        GlyphBitmap glyph = FontSystem.Glyph(face, size, embolden, code);
                        int gx = (int)Math.Round(pen);
                        if (glyph != null)
                        {
                            if (glyph.Width > 0)
                            {
                                Draw.Coverage(t, paint, glyph.Coverage, glyph.Width, glyph.Height, new RMatrix(1, 0, 0, 1, gx + glyph.Left, baseline + glyph.Top));
                            }
                        }
                        else if (code > 32 && !char.IsWhiteSpace((char)Math.Min(code, 0xFFFF)))
                        {
                            Missing(t, paint, gx, (int)baseline, size, FontSystem.Advance(face, size, embolden, code));
                        }
                        pen += FontSystem.Advance(face, size, embolden, code);
                    }
                    Decorations(t, paint, font, x0, pen, baseline, size);
                    return;
                }
                // Поворот или неравный масштаб: глифы кегля программы - маской с
                // преобразованием в точки экрана.
                var place = new RMatrix(m11, m12, m21, m22, dx, dy);
                float emb = FontSystem.Embolden(font, px);
                double penX = left;
                double base0 = top + FontSystem.Ascent(face, px);
                for (int i = 0; i < text.Length; i++)
                {
                    int code = text[i];
                    GlyphBitmap glyph = FontSystem.Glyph(face, px, emb, code);
                    if (glyph != null && glyph.Width > 0)
                    {
                        var at = new RMatrix(1, 0, 0, 1, penX + glyph.Left, base0 + glyph.Top);
                        Draw.Coverage(t, paint, glyph.Coverage, glyph.Width, glyph.Height, at.Then(place));
                    }
                    penX += FontSystem.Advance(face, px, emb, code);
                }
            });
        }

        // Знак без глифа: рамка во всю его ширину - видно, что текст есть.
        private static void Missing(Target t, Paint paint, int x, int baseline, float size, float advance)
        {
            int w = Math.Max(2, (int)advance - 2), h = Math.Max(2, (int)(size * 0.6f));
            int top = baseline - h;
            var full = new byte[w];
            Array.Fill(full, (byte)255);
            t.PaintRow(paint, top, x + 1, full, 0, w);
            t.PaintRow(paint, baseline - 1, x + 1, full, 0, w);
            for (int y = top; y < baseline; y++)
            {
                t.PaintOne(paint, y, x + 1, 255);
                t.PaintOne(paint, y, x + w, 255);
            }
        }

        private static void Decorations(Target t, Paint paint, Font font, double x0, double x1, double baseline, float size)
        {
            if (!font.Underline && !font.Strikeout)
            {
                return;
            }
            int thick = Math.Max(1, (int)Math.Round(size / 14));
            int from = (int)Math.Round(x0), to = (int)Math.Round(x1);
            if (to <= from)
            {
                return;
            }
            var row = new byte[to - from];
            Array.Fill(row, (byte)255);
            void Bar(int y)
            {
                for (int k = 0; k < thick; k++)
                {
                    t.PaintRow(paint, y + k, from, row, 0, row.Length);
                }
            }
            if (font.Underline)
            {
                Bar((int)baseline + Math.Max(1, (int)Math.Round(size * 0.1)));
            }
            if (font.Strikeout)
            {
                Bar((int)baseline - (int)Math.Round(size * 0.3));
            }
        }
    }
}
