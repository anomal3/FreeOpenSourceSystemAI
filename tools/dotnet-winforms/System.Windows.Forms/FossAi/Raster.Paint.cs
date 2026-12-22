// Куда рисовать и чем (перенос crates/raster/src/paint.rs): буфер точек, кисть,
// смешивание как у GDI+, маска отсечения.

using System;

namespace FossAi.WinForms.Raster
{
    internal enum PixelFormat
    {
        // Format32bppArgb у Bitmap: прозрачность настоящая, не умножена на цвет.
        Argb,
        // Окно, красный в третьем байте (PIXEL_BGR: в памяти B, G, R). Непрозрачно.
        Xrgb,
        // Окно, красный в младшем байте (PIXEL_RGB).
        Xbgr,
    }

    internal enum Compositing
    {
        SourceOver,
        SourceCopy,
    }

    internal enum Wrap
    {
        Tile,
        FlipX,
        FlipY,
        FlipXY,
        Clamp,
    }

    // Буфер точек строками сверху вниз. Память - страницы окна или закреплённый
    // массив Bitmap: живёт столько, сколько длится одна операция рисования.
    internal sealed unsafe class Canvas
    {
        public readonly uint* Pixels;
        public readonly long Length;
        public readonly int Width;
        public readonly int Height;
        public readonly PixelFormat Format;

        public Canvas(uint* pixels, long length, int width, int height, PixelFormat format)
        {
            Pixels = pixels;
            Length = length;
            Width = width;
            Height = height;
            Format = format;
        }

        public Bounds Bounds
        {
            get
            {
                long rows = Width == 0 ? 0 : Math.Min(Length / Width, Height);
                return new Bounds(0, 0, Width, (int)rows);
            }
        }

        private long Index(int x, int y)
        {
            if (x < 0 || y < 0 || x >= Width || y >= Height)
            {
                return -1;
            }
            long index = (long)y * Width + x;
            return index < Length ? index : -1;
        }

        public uint Get(int x, int y)
        {
            long index = Index(x, y);
            if (index < 0)
            {
                return 0;
            }
            uint raw = Pixels[index];
            switch (Format)
            {
                case PixelFormat.Argb:
                    return raw;
                case PixelFormat.Xrgb:
                    return raw | 0xFF000000;
                default:
                    return 0xFF000000 | SwapRb(raw);
            }
        }

        private void Put(long index, uint argb)
        {
            switch (Format)
            {
                case PixelFormat.Argb:
                    Pixels[index] = argb;
                    break;
                case PixelFormat.Xrgb:
                    Pixels[index] = argb | 0xFF000000;
                    break;
                default:
                    Pixels[index] = 0xFF000000 | SwapRb(argb);
                    break;
            }
        }

        public void Blend(int x, int y, uint argb, byte coverage, Compositing compositing)
        {
            if (coverage == 0)
            {
                return;
            }
            long index = Index(x, y);
            if (index < 0)
            {
                return;
            }
            if (compositing == Compositing.SourceCopy && coverage == 255)
            {
                Put(index, (argb >> 24) == 0 ? 0 : argb);
                return;
            }
            uint alpha = Mul255((argb >> 24) & 0xFF, coverage);
            if (alpha == 0)
            {
                return;
            }
            if (alpha == 255)
            {
                Put(index, argb | 0xFF000000);
                return;
            }
            uint dst = Get(x, y);
            Put(index, SourceOver(dst, argb, alpha));
        }

        // Сплошная непрозрачная заливка строки - быстрый путь элементов WinForms.
        public void FillSpan(int x0, int x1, int y, uint argb)
        {
            if (y < 0 || y >= Height)
            {
                return;
            }
            x0 = Math.Max(x0, 0);
            x1 = Math.Min(x1, Width);
            if (x1 <= x0)
            {
                return;
            }
            long start = (long)y * Width + x0;
            long end = (long)y * Width + x1;
            if (end > Length)
            {
                end = Length;
            }
            uint raw = Format switch
            {
                PixelFormat.Argb => argb,
                PixelFormat.Xrgb => argb | 0xFF000000,
                _ => 0xFF000000 | SwapRb(argb),
            };
            new Span<uint>(Pixels + start, (int)(end - start)).Fill(raw);
        }

        public static uint SwapRb(uint pixel) => (pixel & 0x0000FF00) | ((pixel >> 16) & 0xFF) | ((pixel & 0xFF) << 16);

        public static uint Mul255(uint a, uint b)
        {
            uint t = a * b + 128;
            return (t + (t >> 8)) >> 8;
        }

        // «Источник поверх» как GDI+ на Format32bppArgb (правила сняты пробой, paint.rs).
        private static uint SourceOver(uint dst, uint src, uint alpha)
        {
            uint da = (dst >> 24) & 0xFF;
            uint inverse = 255 - alpha;
            uint outAlpha = alpha + Mul255(da, inverse);
            if (outAlpha == 0)
            {
                return 0;
            }
            uint Channel(int shift)
            {
                uint s = Mul255((src >> shift) & 0xFF, alpha);
                uint d = Mul255((dst >> shift) & 0xFF, da);
                uint premultiplied = s + Mul255(d, inverse);
                return Math.Min(premultiplied * 255 / outAlpha, 255);
            }
            return (outAlpha << 24) | (Channel(16) << 16) | (Channel(8) << 8) | Channel(0);
        }
    }

    // Чем закрашивается фигура: сплошной цвет, линейный градиент, текстура.
    internal sealed class Paint
    {
        public int Kind; // 0 сплошная, 1 градиент, 2 текстура
        public uint Solid;
        public RMatrix ToBrush = RMatrix.Identity;
        public RPoint Start, End;
        public float[] Positions = Array.Empty<float>();
        public uint[] Colors = Array.Empty<uint>();
        public Wrap Wrap;
        public uint[] Texture = Array.Empty<uint>();
        public int TextureWidth, TextureHeight;

        public static Paint OfSolid(uint argb) => new Paint { Kind = 0, Solid = argb };

        public uint ColorAt(RPoint p)
        {
            switch (Kind)
            {
                case 1:
                {
                    RPoint q = ToBrush.Apply(p);
                    double dx = End.X - Start.X, dy = End.Y - Start.Y;
                    double length = dx * dx + dy * dy;
                    double t = length > 0 ? ((q.X - Start.X) * dx + (q.Y - Start.Y) * dy) / length : 0;
                    return Gradient(Positions, Colors, WrapUnit(t, Wrap));
                }
                case 2:
                {
                    RPoint q = ToBrush.Apply(p);
                    int x = WrapIndex(q.X, TextureWidth, Wrap, true);
                    int y = WrapIndex(q.Y, TextureHeight, Wrap, false);
                    if (x < 0 || y < 0)
                    {
                        return 0;
                    }
                    long index = (long)y * TextureWidth + x;
                    return index < Texture.Length ? Texture[index] : 0;
                }
                default:
                    return Solid;
            }
        }

        private static double WrapUnit(double t, Wrap wrap)
        {
            if (!double.IsFinite(t))
            {
                return 0;
            }
            switch (wrap)
            {
                case Wrap.Clamp:
                    return Math.Clamp(t, 0, 1);
                case Wrap.Tile:
                    return t - Math.Floor(t);
                default:
                    double period = t - 2 * Math.Floor(t / 2);
                    return period > 1 ? 2 - period : period;
            }
        }

        private static int WrapIndex(double v, int size, Wrap wrap, bool horizontal)
        {
            if (size <= 0 || !double.IsFinite(v))
            {
                return -1;
            }
            double sizeF = size;
            double cell = Math.Floor(v);
            bool flip = wrap switch
            {
                Wrap.FlipX => horizontal,
                Wrap.FlipY => !horizontal,
                Wrap.FlipXY => true,
                _ => false,
            };
            if (wrap == Wrap.Clamp)
            {
                return cell >= 0 && cell < sizeF ? (int)cell : -1;
            }
            double tile = Math.Floor(cell / sizeF);
            double index = cell - tile * sizeF;
            if (flip && (((long)tile) & 1) != 0)
            {
                index = sizeF - 1 - index;
            }
            return (int)Math.Clamp(index, 0, sizeF - 1);
        }

        // Цвет градиента в доле t (правило снято пробой GDI+, paint.rs).
        private static uint Gradient(float[] positions, uint[] colors, double t)
        {
            int count = Math.Min(positions.Length, colors.Length);
            if (count == 0)
            {
                return 0;
            }
            if (count == 1 || t <= positions[0])
            {
                return colors[0];
            }
            for (int i = 1; i < count; i++)
            {
                double p0 = positions[i - 1], p1 = positions[i];
                if (t <= p1)
                {
                    double local = p1 > p0 ? (t - p0) / (p1 - p0) : 1;
                    uint a = colors[i - 1], b = colors[i];
                    uint Mix(int shift)
                    {
                        double ca = (a >> shift) & 0xFF, cb = (b >> shift) & 0xFF;
                        double step = (cb - ca) * 256.0 / 255.0;
                        double value = local <= 0.5 ? ca + Math.Floor(step * local + 0.5) : cb - Math.Floor(step * (1 - local) + 0.5);
                        return (uint)Math.Clamp(value, 0, 255);
                    }
                    return (Mix(24) << 24) | (Mix(16) << 16) | (Mix(8) << 8) | Mix(0);
                }
            }
            return colors[count - 1];
        }
    }

    // Покрытие точек прямоугольника: 0 - отсечено, 255 - видно.
    internal sealed class Mask
    {
        public readonly Bounds Bounds;
        public readonly byte[] Data;

        public Mask(Bounds bounds, byte[] data)
        {
            Bounds = bounds;
            Data = data;
        }

        public byte At(int x, int y)
        {
            if (x < Bounds.X0 || y < Bounds.Y0 || x >= Bounds.X1 || y >= Bounds.Y1)
            {
                return 0;
            }
            long index = (long)(y - Bounds.Y0) * Bounds.Width + (x - Bounds.X0);
            return index < Data.Length ? Data[index] : (byte)0;
        }
    }

    // Всё, что нужно одной операции рисования, кроме геометрии.
    internal sealed class Target
    {
        public Canvas Canvas;
        public Compositing Compositing;
        public Bounds Clip;
        public Mask Mask;
        public double Shift;

        public Bounds Area
        {
            get
            {
                Bounds area = Clip.Intersect(Canvas.Bounds);
                if (Mask != null)
                {
                    area = area.Intersect(Mask.Bounds);
                }
                return area;
            }
        }

        public void PaintRow(Paint paint, int y, int x, byte[] coverage, int start, int length)
        {
            bool solid = paint.Kind == 0;
            for (int i = 0; i < length; i++)
            {
                int px = x + i;
                byte cover = coverage[start + i];
                if (Mask != null)
                {
                    cover = (byte)Canvas.Mul255(cover, Mask.At(px, y));
                }
                if (cover == 0)
                {
                    continue;
                }
                uint color = solid ? paint.Solid : paint.ColorAt(new RPoint(px + 0.5 - Shift, y + 0.5 - Shift));
                Canvas.Blend(px, y, color, cover, Compositing);
            }
        }

        public void PaintOne(Paint paint, int y, int x, byte cover)
        {
            if (Mask != null)
            {
                cover = (byte)Canvas.Mul255(cover, Mask.At(x, y));
            }
            if (cover == 0)
            {
                return;
            }
            uint color = paint.Kind == 0 ? paint.Solid : paint.ColorAt(new RPoint(x + 0.5 - Shift, y + 0.5 - Shift));
            Canvas.Blend(x, y, color, cover, Compositing);
        }
    }
}
