// Растеризатор System.Drawing на C# (22.12): перенос crates/raster (фаза N9 своей
// среды) один к одному - те же правила точки GDI+, смешивания и покрытия, снятые
// пробами на Windows (подробности - в комментариях крейта). В своей среде он был на
// Rust, потому что интерпретатор IL считал бы точки секундами; на CoreCLR это JIT,
// и тот же алгоритм на C# работает без родных библиотек - на родном CoreCLR и на
// мосте dotnet-linux одинаково.
//
// Модель точки: точка (x, y) занимает квадрат [x, x+1) x [y, y+1); вызывающий
// сдвигает геометрию на половину точки (Target.Shift) - ровно это делает режим
// PixelOffsetMode GDI+.

using System;
using System.Collections.Generic;

namespace FossAi.WinForms.Raster
{
    internal readonly struct RPoint
    {
        public readonly double X;
        public readonly double Y;

        public RPoint(double x, double y)
        {
            X = x;
            Y = y;
        }
    }

    // Аффинное преобразование в порядке Matrix.Elements у .NET: m11 m12 m21 m22 dx dy.
    internal readonly struct RMatrix
    {
        public readonly double M11, M12, M21, M22, Dx, Dy;

        public static readonly RMatrix Identity = new RMatrix(1, 0, 0, 1, 0, 0);

        public RMatrix(double m11, double m12, double m21, double m22, double dx, double dy)
        {
            M11 = m11;
            M12 = m12;
            M21 = m21;
            M22 = m22;
            Dx = dx;
            Dy = dy;
        }

        // Из шести элементов; null - элементов не шесть или среди них бесконечность.
        public static RMatrix? FromElements(float[] e)
        {
            if (e == null || e.Length < 6)
            {
                return null;
            }
            for (int i = 0; i < 6; i++)
            {
                if (!float.IsFinite(e[i]))
                {
                    return null;
                }
            }
            return new RMatrix(e[0], e[1], e[2], e[3], e[4], e[5]);
        }

        public RPoint Apply(RPoint p) => new RPoint(p.X * M11 + p.Y * M21 + Dx, p.X * M12 + p.Y * M22 + Dy);

        // Сначала this, потом then.
        public RMatrix Then(in RMatrix t) => new RMatrix(
            M11 * t.M11 + M12 * t.M21,
            M11 * t.M12 + M12 * t.M22,
            M21 * t.M11 + M22 * t.M21,
            M21 * t.M12 + M22 * t.M22,
            Dx * t.M11 + Dy * t.M21 + t.Dx,
            Dx * t.M12 + Dy * t.M22 + t.Dy);

        public RMatrix Translated(double dx, double dy) => new RMatrix(M11, M12, M21, M22, Dx + dx, Dy + dy);

        public RMatrix? Invert()
        {
            double det = M11 * M22 - M12 * M21;
            if (det == 0 || !double.IsFinite(det))
            {
                return null;
            }
            double m11 = M22 / det;
            double m12 = -M12 / det;
            double m21 = -M21 / det;
            double m22 = M11 / det;
            return new RMatrix(m11, m12, m21, m22, -(Dx * m11 + Dy * m21), -(Dx * m12 + Dy * m22));
        }

        public double Scale()
        {
            double a = Math.Sqrt(M11 * M11 + M12 * M12);
            double b = Math.Sqrt(M21 * M21 + M22 * M22);
            return Math.Max(a, b);
        }
    }

    internal sealed class Polyline
    {
        public readonly List<RPoint> Points = new List<RPoint>();
        public bool Closed;
    }

    internal static class Geometry
    {
        public const byte TypeStart = 0;
        public const byte TypeBezier = 3;
        public const byte TypeMask = 0x07;
        public const byte TypeClose = 0x80;

        // Сколько точек разворачивается из одного пути (против путей на миллионы точек).
        public const int MaxPoints = 1 << 20;

        private const double Limit = 16777216.0;

        private static RPoint Clamp(RPoint p) => new RPoint(Math.Clamp(p.X, -Limit, Limit), Math.Clamp(p.Y, -Limit, Limit));

        // Путь GDI+ (PathPoints парами x, y и PathTypes) -> ломаные после матрицы.
        public static List<Polyline> Flatten(float[] points, byte[] types, in RMatrix matrix, double tolerance)
        {
            var figures = new List<Polyline>();
            if (points == null || types == null)
            {
                return figures;
            }
            int count = Math.Min(points.Length / 2, types.Length);
            for (int i = 0; i < count * 2; i++)
            {
                if (!float.IsFinite(points[i]))
                {
                    return figures;
                }
            }
            RMatrix m = matrix;
            RPoint At(int index) => Clamp(m.Apply(new RPoint(points[index * 2], points[index * 2 + 1])));
            if (!(tolerance > 0.001))
            {
                tolerance = 0.001;
            }
            Polyline current = null;
            int total = 0;
            int idx = 0;
            while (idx < count)
            {
                int kind = types[idx] & TypeMask;
                if (current == null || kind == TypeStart)
                {
                    if (current != null)
                    {
                        figures.Add(current);
                    }
                    var fresh = new Polyline();
                    fresh.Points.Add(At(idx));
                    total++;
                    if ((types[idx] & TypeClose) != 0)
                    {
                        fresh.Closed = true;
                        figures.Add(fresh);
                        current = null;
                    }
                    else
                    {
                        current = fresh;
                    }
                    idx++;
                    continue;
                }
                Polyline figure = current;
                if (kind == TypeBezier && idx + 2 < count)
                {
                    RPoint p0 = figure.Points.Count > 0 ? figure.Points[figure.Points.Count - 1] : At(idx);
                    RPoint p1 = At(idx), p2 = At(idx + 1), p3 = At(idx + 2);
                    int segments = BezierSegments(p0, p1, p2, p3, tolerance);
                    for (int step = 1; step <= segments; step++)
                    {
                        figure.Points.Add(Bezier(p0, p1, p2, p3, step / (double)segments));
                    }
                    total += segments;
                    bool closes = (types[idx + 2] & TypeClose) != 0;
                    idx += 3;
                    if (closes)
                    {
                        figure.Closed = true;
                    }
                }
                else
                {
                    figure.Points.Add(At(idx));
                    total++;
                    if ((types[idx] & TypeClose) != 0)
                    {
                        figure.Closed = true;
                    }
                    idx++;
                }
                if (total > MaxPoints)
                {
                    throw new OverflowException("The path is too complex to draw.");
                }
                if (current != null && current.Closed)
                {
                    figures.Add(current);
                    current = null;
                }
            }
            if (current != null)
            {
                figures.Add(current);
            }
            return figures;
        }

        private static int BezierSegments(RPoint p0, RPoint p1, RPoint p2, RPoint p3, double tolerance)
        {
            static double Dd(RPoint a, RPoint b, RPoint c)
            {
                double x = a.X - 2 * b.X + c.X, y = a.Y - 2 * b.Y + c.Y;
                return Math.Sqrt(x * x + y * y);
            }
            double bend = Math.Max(Dd(p0, p1, p2), Dd(p1, p2, p3));
            double n = Math.Ceiling(Math.Sqrt(0.75 * bend / tolerance));
            return double.IsFinite(n) ? (int)Math.Clamp(n, 1, 1024) : 1024;
        }

        private static RPoint Bezier(RPoint p0, RPoint p1, RPoint p2, RPoint p3, double t)
        {
            double u = 1 - t;
            double a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
            return new RPoint(a * p0.X + b * p1.X + c * p2.X + d * p3.X, a * p0.Y + b * p1.Y + c * p2.Y + d * p3.Y);
        }
    }

    // Прямоугольник точек [x0, x1) x [y0, y1).
    internal readonly struct Bounds
    {
        public readonly int X0, Y0, X1, Y1;

        public Bounds(int x0, int y0, int x1, int y1)
        {
            X0 = x0;
            Y0 = y0;
            X1 = x1;
            Y1 = y1;
        }

        public bool IsEmpty => X1 <= X0 || Y1 <= Y0;

        public Bounds Intersect(in Bounds o) => new Bounds(Math.Max(X0, o.X0), Math.Max(Y0, o.Y0), Math.Min(X1, o.X1), Math.Min(Y1, o.Y1));

        public int Width => X1 > X0 ? X1 - X0 : 0;

        public int Height => Y1 > Y0 ? Y1 - Y0 : 0;
    }

    internal enum FillRule
    {
        EvenOdd,
        NonZero,
    }

    internal delegate void RowSink(int y, int x, byte[] row, int start, int length);

    // Развёртка многоугольников по строкам (scan.rs): покрытие каждой точки.
    internal static class Scan
    {
        public const int Subsamples = 16;

        private struct Edge
        {
            public double XTop, Slope, YTop, YBottom;
            public int Direction;
        }

        private static bool Inside(int winding, FillRule rule) => rule == FillRule.EvenOdd ? (winding & 1) != 0 : winding != 0;

        private static int FloorI(double value)
        {
            value = Math.Floor(value);
            if (value < int.MinValue / 2)
            {
                return int.MinValue / 2;
            }
            if (value > int.MaxValue / 2)
            {
                return int.MaxValue / 2;
            }
            return (int)value;
        }

        public static void Rasterize(List<List<RPoint>> polygons, FillRule rule, bool antialias, Bounds clip, RowSink sink)
        {
            var edges = new List<Edge>();
            double minX = double.MaxValue, minY = double.MaxValue, maxX = double.MinValue, maxY = double.MinValue;
            foreach (var polygon in polygons)
            {
                int count = polygon.Count;
                if (count < 2)
                {
                    continue;
                }
                for (int i = 0; i < count; i++)
                {
                    RPoint a = polygon[i], b = polygon[(i + 1) % count];
                    minX = Math.Min(minX, a.X);
                    maxX = Math.Max(maxX, a.X);
                    minY = Math.Min(minY, a.Y);
                    maxY = Math.Max(maxY, a.Y);
                    if (a.Y == b.Y)
                    {
                        continue;
                    }
                    RPoint top, bottom;
                    int direction;
                    if (a.Y < b.Y)
                    {
                        top = a;
                        bottom = b;
                        direction = 1;
                    }
                    else
                    {
                        top = b;
                        bottom = a;
                        direction = -1;
                    }
                    edges.Add(new Edge { XTop = top.X, Slope = (bottom.X - top.X) / (bottom.Y - top.Y), YTop = top.Y, YBottom = bottom.Y, Direction = direction });
                }
            }
            if (edges.Count == 0)
            {
                return;
            }
            var area = new Bounds(FloorI(minX) - 1, FloorI(minY) - 1, FloorI(maxX) + 2, FloorI(maxY) + 2).Intersect(clip);
            if (area.IsEmpty)
            {
                return;
            }
            edges.Sort((a, b) => a.YTop.CompareTo(b.YTop));
            int width = area.Width;
            var cover = new float[width + 2];
            var run = new float[width + 2];
            var row = new byte[width];
            var active = new List<int>();
            var crossings = new List<(double X, int Dir)>();
            int next = 0;
            int samples = antialias ? Subsamples : 1;
            float weight = antialias ? 1f / Subsamples : 1f;
            double left = area.X0, right = area.X1;
            for (int y = area.Y0; y < area.Y1; y++)
            {
                double rowTop = y;
                while (next < edges.Count && edges[next].YTop < rowTop + 1)
                {
                    active.Add(next);
                    next++;
                }
                active.RemoveAll(index => edges[index].YBottom <= rowTop);
                if (active.Count == 0)
                {
                    if (next >= edges.Count)
                    {
                        break;
                    }
                    continue;
                }
                bool touched = false;
                for (int sample = 0; sample < samples; sample++)
                {
                    double sy = antialias ? rowTop + (sample + 0.5) / samples : rowTop + 0.5;
                    crossings.Clear();
                    foreach (int index in active)
                    {
                        Edge edge = edges[index];
                        if (edge.YTop <= sy && sy < edge.YBottom)
                        {
                            crossings.Add((edge.XTop + (sy - edge.YTop) * edge.Slope, edge.Direction));
                        }
                    }
                    if (crossings.Count < 2)
                    {
                        continue;
                    }
                    crossings.Sort((a, b) => a.X.CompareTo(b.X));
                    int winding = 0;
                    double start = 0;
                    foreach (var (x, direction) in crossings)
                    {
                        bool wasInside = Inside(winding, rule);
                        winding += direction;
                        bool nowInside = Inside(winding, rule);
                        if (!wasInside && nowInside)
                        {
                            start = x;
                        }
                        else if (wasInside && !nowInside)
                        {
                            double xa = Math.Max(start, left), xb = Math.Min(x, right);
                            if (xb > xa)
                            {
                                touched = true;
                                if (antialias)
                                {
                                    AddSpan(cover, run, xa - left, xb - left, weight);
                                }
                                else
                                {
                                    double first = Math.Max(Math.Ceiling(xa - 0.5), left) - left;
                                    double last = Math.Min(Math.Ceiling(xb - 0.5), right) - left;
                                    if (last > first)
                                    {
                                        run[(int)first] += 1f;
                                        run[(int)last] -= 1f;
                                    }
                                }
                            }
                        }
                    }
                }
                if (!touched)
                {
                    continue;
                }
                float sum = 0;
                int firstSet = int.MaxValue, lastSet = 0;
                for (int i = 0; i < width; i++)
                {
                    sum += run[i];
                    float value = Math.Clamp(cover[i] + sum, 0f, 1f);
                    byte level = (byte)Math.Floor(value * 255.0 + 0.5);
                    row[i] = level;
                    if (level != 0)
                    {
                        firstSet = Math.Min(firstSet, i);
                        lastSet = i;
                    }
                    cover[i] = 0;
                    run[i] = 0;
                }
                for (int i = width; i < width + 2; i++)
                {
                    cover[i] = 0;
                    run[i] = 0;
                }
                if (firstSet != int.MaxValue)
                {
                    sink(y, area.X0 + firstSet, row, firstSet, lastSet - firstSet + 1);
                }
            }
        }

        private static void AddSpan(float[] cover, float[] run, double xa, double xb, float weight)
        {
            int ia = (int)Math.Floor(xa);
            int ib = (int)Math.Floor(xb);
            if (ia == ib)
            {
                cover[ia] += (float)(xb - xa) * weight;
                return;
            }
            cover[ia] += (float)(ia + 1.0 - xa) * weight;
            run[ia + 1] += weight;
            run[ib] -= weight;
            cover[ib] += (float)(xb - ib) * weight;
        }

        public static bool Contains(List<List<RPoint>> polygons, FillRule rule, double x, double y)
        {
            var crossings = new List<(double At, int Dir)>();
            foreach (var polygon in polygons)
            {
                int count = polygon.Count;
                for (int i = 0; i < count; i++)
                {
                    RPoint a = polygon[i], b = polygon[(i + 1) % count];
                    if (a.Y == b.Y)
                    {
                        continue;
                    }
                    RPoint top = a.Y < b.Y ? a : b, bottom = a.Y < b.Y ? b : a;
                    int direction = a.Y < b.Y ? 1 : -1;
                    if (top.Y <= y && y < bottom.Y)
                    {
                        crossings.Add((top.X + (y - top.Y) * (bottom.X - top.X) / (bottom.Y - top.Y), direction));
                    }
                }
            }
            crossings.Sort((a, b) => a.At.CompareTo(b.At));
            int winding = 0;
            foreach (var (at, direction) in crossings)
            {
                if (at > x)
                {
                    break;
                }
                winding += direction;
            }
            return Inside(winding, rule);
        }
    }
}
