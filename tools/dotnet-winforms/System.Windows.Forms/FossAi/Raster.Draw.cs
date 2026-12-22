// Операции Graphics целиком (перенос crates/raster: draw.rs, line.rs, image.rs):
// залить путь, обвести пером, тонкая линия по Брезенхэму, картинка, маска глифа.

using System;
using System.Collections.Generic;

namespace FossAi.WinForms.Raster
{
    internal static class Draw
    {
        // Насколько хорда кривой отходит от неё, в точках устройства.
        private const double Tolerance = 0.2;

        public static void FillPath(Target target, Paint paint, float[] points, byte[] types, in RMatrix matrix, FillRule rule, bool antialias)
        {
            RMatrix shifted = matrix.Translated(target.Shift, target.Shift);
            var polygons = new List<List<RPoint>>();
            foreach (var figure in Geometry.Flatten(points, types, shifted, Tolerance))
            {
                polygons.Add(figure.Points);
            }
            FillPolygons(target, paint, polygons, rule, antialias);
        }

        public static void FillPolygons(Target target, Paint paint, List<List<RPoint>> polygons, FillRule rule, bool antialias)
        {
            Bounds area = target.Area;
            if (area.IsEmpty)
            {
                return;
            }
            Scan.Rasterize(polygons, rule, antialias, area, (y, x, row, start, length) => target.PaintRow(paint, y, x, row, start, length));
        }

        public static void StrokePath(Target target, Paint paint, float[] points, byte[] types, in RMatrix matrix, Pen pen, bool antialias)
        {
            double scale = matrix.Scale();
            if (!(scale > 0) || !double.IsFinite(scale))
            {
                return;
            }
            RMatrix shifted = matrix.Translated(target.Shift, target.Shift);
            if (!antialias && pen.Width * scale <= 1.0 + 1e-9 && pen.Dashes.Length == 0)
            {
                var figures = Geometry.Flatten(points, types, shifted, Tolerance);
                Bounds area = target.Area;
                Line.Cosmetic(figures, area, (x, y) => target.PaintOne(paint, y, x, 255));
                return;
            }
            var program = Geometry.Flatten(points, types, RMatrix.Identity, Tolerance / scale);
            Pen wide = pen.WithWidth(Math.Max(pen.Width, 1.0 / scale));
            var polygons = Stroke.Outline(program, wide);
            foreach (var polygon in polygons)
            {
                for (int i = 0; i < polygon.Count; i++)
                {
                    polygon[i] = shifted.Apply(polygon[i]);
                }
            }
            FillPolygons(target, paint, polygons, FillRule.NonZero, antialias);
        }

        // Картинка: обратным отображением каждой точки назначения (image.rs).
        public static void Image(Target target, uint[] source, int width, int height, double sx, double sy, double sw, double sh, in RMatrix toDevice, bool nearest, byte opacity)
        {
            double x0 = Math.Max(sx, 0), y0 = Math.Max(sy, 0);
            double x1 = Math.Min(sx + sw, width), y1 = Math.Min(sy + sh, height);
            if (!(x1 > x0 && y1 > y0))
            {
                return;
            }
            RMatrix? inverse = toDevice.Invert();
            if (inverse == null)
            {
                return;
            }
            RMatrix toSource = inverse.Value;
            Bounds area = Around(toDevice, x0 - 1, y0 - 1, x1 + 1, y1 + 1).Intersect(target.Area);
            if (area.IsEmpty)
            {
                return;
            }
            double shift = target.Shift;
            for (int y = area.Y0; y < area.Y1; y++)
            {
                for (int x = area.X0; x < area.X1; x++)
                {
                    RPoint p = toSource.Apply(new RPoint(x + 0.5 - shift, y + 0.5 - shift));
                    double u = p.X + shift - 0.5, v = p.Y + shift - 0.5;
                    uint color;
                    if (nearest)
                    {
                        double ix = Math.Floor(u + 0.5), iy = Math.Floor(v + 0.5);
                        if (!(ix >= x0 && ix < x1 && iy >= y0 && iy < y1))
                        {
                            continue;
                        }
                        color = At(source, width, height, (long)ix, (long)iy);
                    }
                    else
                    {
                        if (!(u > x0 - 1 && u < x1 && v > y0 - 1 && v < y1))
                        {
                            continue;
                        }
                        color = Bilinear(source, width, height, u, v, x0, y0, x1, y1);
                    }
                    byte coverage = target.Mask != null ? (byte)Canvas.Mul255(opacity, target.Mask.At(x, y)) : opacity;
                    target.Canvas.Blend(x, y, color, coverage, target.Compositing);
                }
            }
        }

        private static Bounds Around(in RMatrix m, double ax, double ay, double bx, double by)
        {
            RPoint[] corners = { m.Apply(new RPoint(ax, ay)), m.Apply(new RPoint(bx, ay)), m.Apply(new RPoint(bx, by)), m.Apply(new RPoint(ax, by)) };
            double minX = double.MaxValue, minY = double.MaxValue, maxX = double.MinValue, maxY = double.MinValue;
            foreach (var p in corners)
            {
                minX = Math.Min(minX, p.X);
                minY = Math.Min(minY, p.Y);
                maxX = Math.Max(maxX, p.X);
                maxY = Math.Max(maxY, p.Y);
            }
            static int Lim(double v) => (int)Math.Clamp(Math.Floor(v), -16777216.0, 16777216.0);
            return new Bounds(Lim(minX), Lim(minY), Lim(maxX) + 1, Lim(maxY) + 1);
        }

        private static uint At(uint[] source, int width, int height, long x, long y)
        {
            if (x < 0 || y < 0 || x >= width || y >= height)
            {
                return 0;
            }
            long index = y * width + x;
            return index < source.Length ? source[index] : 0;
        }

        private static uint Bilinear(uint[] source, int width, int height, double u, double v, double px0, double py0, double px1, double py1)
        {
            double fx = Math.Floor(u), fy = Math.Floor(v);
            double tx = u - fx, ty = v - fy;
            uint Pick(double x, double y) => x >= px0 && x < px1 && y >= py0 && y < py1 ? At(source, width, height, (long)x, (long)y) : 0;
            uint s0 = Pick(fx, fy), s1 = Pick(fx + 1, fy), s2 = Pick(fx, fy + 1), s3 = Pick(fx + 1, fy + 1);
            double w0 = (1 - tx) * (1 - ty), w1 = tx * (1 - ty), w2 = (1 - tx) * ty, w3 = tx * ty;
            double alpha = 0, r = 0, g = 0, b = 0;
            void Add(uint s, double w)
            {
                double a = ((s >> 24) & 0xFF) * w;
                alpha += a;
                r += ((s >> 16) & 0xFF) * a;
                g += ((s >> 8) & 0xFF) * a;
                b += (s & 0xFF) * a;
            }
            Add(s0, w0);
            Add(s1, w1);
            Add(s2, w2);
            Add(s3, w3);
            if (alpha <= 0)
            {
                return 0;
            }
            static uint Byte(double v) => (uint)Math.Clamp(Math.Floor(v + 0.5), 0, 255);
            return (Byte(alpha) << 24) | (Byte(r / alpha) << 16) | (Byte(g / alpha) << 8) | Byte(b / alpha);
        }

        // Маска покрытия кистью (глиф шрифта). Без поворота и масштаба - точка в
        // точку (быстрый путь), иначе - смесью четырёх точек, как image.rs.
        public static void Coverage(Target target, Paint paint, byte[] coverage, int width, int height, in RMatrix toDevice)
        {
            if (width <= 0 || height <= 0 || (long)width * height > coverage.Length)
            {
                return;
            }
            if (toDevice.M11 == 1 && toDevice.M22 == 1 && toDevice.M12 == 0 && toDevice.M21 == 0
                && toDevice.Dx == Math.Floor(toDevice.Dx) && toDevice.Dy == Math.Floor(toDevice.Dy))
            {
                int ox = (int)toDevice.Dx, oy = (int)toDevice.Dy;
                Bounds clip = new Bounds(ox, oy, ox + width, oy + height).Intersect(target.Area);
                for (int y = clip.Y0; y < clip.Y1; y++)
                {
                    int row = (y - oy) * width - ox;
                    for (int x = clip.X0; x < clip.X1; x++)
                    {
                        byte level = coverage[row + x];
                        if (level != 0)
                        {
                            target.PaintOne(paint, y, x, level);
                        }
                    }
                }
                return;
            }
            RMatrix? inverse = toDevice.Invert();
            if (inverse == null)
            {
                return;
            }
            RMatrix toMask = inverse.Value;
            double w = width, h = height;
            Bounds area = Around(toDevice, -1, -1, w + 1, h + 1).Intersect(target.Area);
            double AtC(long x, long y) => x < 0 || y < 0 || x >= width || y >= height ? 0 : coverage[y * width + x];
            for (int y = area.Y0; y < area.Y1; y++)
            {
                for (int x = area.X0; x < area.X1; x++)
                {
                    RPoint p = toMask.Apply(new RPoint(x + 0.5, y + 0.5));
                    double u = p.X - 0.5, v = p.Y - 0.5;
                    if (!(u > -1 && u < w && v > -1 && v < h))
                    {
                        continue;
                    }
                    double fx = Math.Floor(u), fy = Math.Floor(v);
                    double tx = u - fx, ty = v - fy;
                    long ix = (long)fx, iy = (long)fy;
                    double level = AtC(ix, iy) * (1 - tx) * (1 - ty) + AtC(ix + 1, iy) * tx * (1 - ty) + AtC(ix, iy + 1) * (1 - tx) * ty + AtC(ix + 1, iy + 1) * tx * ty;
                    byte b = (byte)Math.Clamp(Math.Floor(level + 0.5), 0, 255);
                    if (b != 0)
                    {
                        target.PaintOne(paint, y, x, b);
                    }
                }
            }
        }
    }

    // Тонкая линия без сглаживания - «косметическое» перо GDI+ (line.rs).
    internal static class Line
    {
        private static int Cell(double v)
        {
            double value = Math.Ceiling(v - 1.0);
            return double.IsFinite(value) ? (int)Math.Clamp(value, -16777216.0, 16777216.0) : 0;
        }

        public static void Cosmetic(List<Polyline> figures, Bounds clip, Action<int, int> plot)
        {
            if (clip.IsEmpty)
            {
                return;
            }
            foreach (var figure in figures)
            {
                int count = figure.Points.Count;
                if (count == 0)
                {
                    continue;
                }
                if (count == 1)
                {
                    int x = Cell(figure.Points[0].X), y = Cell(figure.Points[0].Y);
                    if (x >= clip.X0 && x < clip.X1 && y >= clip.Y0 && y < clip.Y1)
                    {
                        plot(x, y);
                    }
                    continue;
                }
                int segments = figure.Closed ? count : count - 1;
                for (int i = 0; i < segments; i++)
                {
                    RPoint a = figure.Points[i];
                    RPoint b = figure.Points[(i + 1) % count];
                    bool closing = figure.Closed && i + 1 == segments;
                    Segment(a, b, i > 0, closing, clip, plot);
                }
            }
        }

        private static void Segment(RPoint a, RPoint b, bool skipStart, bool skipEnd, Bounds clip, Action<int, int> plot)
        {
            int sx = Cell(a.X), sy = Cell(a.Y), ex = Cell(b.X), ey = Cell(b.Y);
            void Emit(int x, int y)
            {
                if ((skipStart && x == sx && y == sy) || (skipEnd && x == ex && y == ey))
                {
                    return;
                }
                if (x >= clip.X0 && x < clip.X1 && y >= clip.Y0 && y < clip.Y1)
                {
                    plot(x, y);
                }
            }
            double dx = b.X - a.X, dy = b.Y - a.Y;
            if (Math.Abs(dx) >= Math.Abs(dy))
            {
                int low = Math.Max(Math.Min(sx, ex), clip.X0 - 1);
                int high = Math.Min(Math.Max(sx, ex), clip.X1);
                for (int x = low; x <= high; x++)
                {
                    double yy = dx == 0 ? a.Y : a.Y + (x + 0.5 - a.X) * dy / dx;
                    int y = x == sx ? sy : x == ex ? ey : Cell(yy);
                    Emit(x, y);
                }
            }
            else
            {
                int low = Math.Max(Math.Min(sy, ey), clip.Y0 - 1);
                int high = Math.Min(Math.Max(sy, ey), clip.Y1);
                for (int y = low; y <= high; y++)
                {
                    double xx = a.X + (y + 0.5 - a.Y) * dx / dy;
                    int x = y == sy ? sx : y == ey ? ex : Cell(xx);
                    Emit(x, y);
                }
            }
        }
    }
}
