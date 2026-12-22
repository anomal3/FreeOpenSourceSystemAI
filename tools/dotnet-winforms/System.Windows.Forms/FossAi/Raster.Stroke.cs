// Перо (перенос crates/raster/src/stroke.rs): ломаная толщиной Width со стыками,
// концами и штрихами - объединение многоугольников одного направления обхода,
// залитое правилом ненулевой суммы (контур «одним куском» выворачивается на петлях).

using System;
using System.Collections.Generic;

namespace FossAi.WinForms.Raster
{
    internal enum Join
    {
        Miter,
        Bevel,
        Round,
        MiterClipped,
    }

    internal enum Cap
    {
        Flat,
        Square,
        Round,
        Triangle,
    }

    internal sealed class Pen
    {
        public double Width;
        public Join Join;
        public Cap StartCap;
        public Cap EndCap;
        public double MiterLimit;
        public float[] Dashes = Array.Empty<float>();
        public double DashOffset;

        public static Join JoinFrom(int code) => code switch
        {
            1 => Join.Bevel,
            2 => Join.Round,
            3 => Join.MiterClipped,
            _ => Join.Miter,
        };

        public static Cap CapFrom(int code) => code switch
        {
            1 or 0x11 => Cap.Square,
            2 or 0x12 => Cap.Round,
            3 => Cap.Triangle,
            _ => Cap.Flat,
        };

        public Pen WithWidth(double width) => new Pen
        {
            Width = width,
            Join = Join,
            StartCap = StartCap,
            EndCap = EndCap,
            MiterLimit = MiterLimit,
            Dashes = Dashes,
            DashOffset = DashOffset,
        };
    }

    internal static class Stroke
    {
        public static List<List<RPoint>> Outline(List<Polyline> figures, Pen pen)
        {
            var output = new List<List<RPoint>>();
            double half = pen.Width / 2;
            if (!(half > 0) || !double.IsFinite(half))
            {
                return output;
            }
            foreach (var figure in figures)
            {
                var points = Dedup(figure.Points);
                if (pen.Dashes.Length == 0)
                {
                    Outline(points, figure.Closed, pen, half, pen.StartCap, pen.EndCap, output);
                }
                else
                {
                    foreach (var dash in SplitDashes(points, figure.Closed, pen))
                    {
                        Outline(dash, false, pen, half, pen.StartCap, pen.EndCap, output);
                    }
                }
            }
            return output;
        }

        private static List<RPoint> Dedup(List<RPoint> points)
        {
            var output = new List<RPoint>(points.Count);
            foreach (var p in points)
            {
                if (output.Count > 0 && Distance(output[output.Count - 1], p) < 1e-9)
                {
                    continue;
                }
                output.Add(p);
            }
            return output;
        }

        private static double Distance(RPoint a, RPoint b)
        {
            double x = b.X - a.X, y = b.Y - a.Y;
            return Math.Sqrt(x * x + y * y);
        }

        private static void Outline(List<RPoint> points, bool closed, Pen pen, double half, Cap startCap, Cap endCap, List<List<RPoint>> output)
        {
            int n = points.Count;
            if (closed && n > 2 && Distance(points[0], points[n - 1]) < 1e-9)
            {
                n--;
            }
            if (n < 2)
            {
                closed = false;
            }
            if (n == 1)
            {
                RPoint p = points[0];
                if (startCap == Cap.Round)
                {
                    output.Add(Circle(p, half));
                }
                else if (startCap == Cap.Square)
                {
                    output.Add(Oriented(new List<RPoint>
                    {
                        new RPoint(p.X - half, p.Y - half),
                        new RPoint(p.X + half, p.Y - half),
                        new RPoint(p.X + half, p.Y + half),
                        new RPoint(p.X - half, p.Y + half),
                    }));
                }
                return;
            }
            if (n == 0)
            {
                return;
            }
            int segments = closed ? n : n - 1;
            for (int i = 0; i < segments; i++)
            {
                RPoint a = points[i], b = points[(i + 1) % n];
                var (nx, ny) = Normal(a, b);
                output.Add(Oriented(new List<RPoint>
                {
                    new RPoint(a.X + nx * half, a.Y + ny * half),
                    new RPoint(b.X + nx * half, b.Y + ny * half),
                    new RPoint(b.X - nx * half, b.Y - ny * half),
                    new RPoint(a.X - nx * half, a.Y - ny * half),
                }));
            }
            int from = closed ? 0 : 1, to = closed ? n : n - 1;
            for (int i = from; i < to; i++)
            {
                JoinAt(points[(i + n - 1) % n], points[i], points[(i + 1) % n], pen, half, output);
            }
            if (!closed)
            {
                CapAt(points[1], points[0], startCap, half, output);
                CapAt(points[n - 2], points[n - 1], endCap, half, output);
            }
        }

        private static (double, double) Normal(RPoint a, RPoint b)
        {
            double length = Distance(a, b);
            if (length == 0)
            {
                return (0, 0);
            }
            return (-(b.Y - a.Y) / length, (b.X - a.X) / length);
        }

        private static void JoinAt(RPoint prev, RPoint here, RPoint next, Pen pen, double half, List<List<RPoint>> output)
        {
            var (n1x, n1y) = Normal(prev, here);
            var (n2x, n2y) = Normal(here, next);
            double cross = (here.X - prev.X) * (next.Y - here.Y) - (here.Y - prev.Y) * (next.X - here.X);
            if (Math.Abs(cross) < 1e-12)
            {
                if (pen.Join == Join.Round)
                {
                    output.Add(Circle(here, half));
                }
                return;
            }
            double side = cross > 0 ? -1 : 1;
            var a = new RPoint(here.X + n1x * half * side, here.Y + n1y * half * side);
            var b = new RPoint(here.X + n2x * half * side, here.Y + n2y * half * side);
            switch (pen.Join)
            {
                case Join.Round:
                    output.Add(Circle(here, half));
                    return;
                case Join.Bevel:
                    output.Add(Oriented(new List<RPoint> { here, a, b }));
                    return;
                default:
                {
                    double bx = n1x + n2x, by = n1y + n2y;
                    double bisector = Math.Sqrt(bx * bx + by * by);
                    if (bisector < 1e-12)
                    {
                        output.Add(Oriented(new List<RPoint> { here, a, b }));
                        return;
                    }
                    double cosHalf = bisector / 2;
                    double length = half / cosHalf;
                    double limit = Math.Max(pen.MiterLimit, 1) * half;
                    if (length > limit)
                    {
                        if (pen.Join == Join.MiterClipped)
                        {
                            var clipped = new RPoint(here.X + bx / bisector * limit * side, here.Y + by / bisector * limit * side);
                            output.Add(Oriented(new List<RPoint> { here, a, clipped, b }));
                            return;
                        }
                        output.Add(Oriented(new List<RPoint> { here, a, b }));
                        return;
                    }
                    var tip = new RPoint(here.X + bx / bisector * length * side, here.Y + by / bisector * length * side);
                    output.Add(Oriented(new List<RPoint> { here, a, tip, b }));
                    return;
                }
            }
        }

        private static void CapAt(RPoint from, RPoint end, Cap cap, double half, List<List<RPoint>> output)
        {
            double length = Distance(from, end);
            if (length == 0)
            {
                return;
            }
            double tx = (end.X - from.X) / length, ty = (end.Y - from.Y) / length;
            double nx = -ty, ny = tx;
            switch (cap)
            {
                case Cap.Square:
                    output.Add(Oriented(new List<RPoint>
                    {
                        new RPoint(end.X + nx * half, end.Y + ny * half),
                        new RPoint(end.X + nx * half + tx * half, end.Y + ny * half + ty * half),
                        new RPoint(end.X - nx * half + tx * half, end.Y - ny * half + ty * half),
                        new RPoint(end.X - nx * half, end.Y - ny * half),
                    }));
                    break;
                case Cap.Round:
                    output.Add(Circle(end, half));
                    break;
                case Cap.Triangle:
                    output.Add(Oriented(new List<RPoint>
                    {
                        new RPoint(end.X + nx * half, end.Y + ny * half),
                        new RPoint(end.X + tx * half, end.Y + ty * half),
                        new RPoint(end.X - nx * half, end.Y - ny * half),
                    }));
                    break;
            }
        }

        public static List<RPoint> Circle(RPoint center, double radius)
        {
            int steps;
            if (radius <= 0.05)
            {
                steps = 8;
            }
            else
            {
                double angle = 2 * Math.Acos(Math.Clamp(1 - 0.05 / radius, -1, 1));
                double n = Math.Ceiling(Math.Tau / Math.Max(angle, 1e-3));
                steps = double.IsFinite(n) ? (int)Math.Clamp(n, 8, 256) : 256;
            }
            var points = new List<RPoint>(steps);
            for (int i = 0; i < steps; i++)
            {
                double t = Math.Tau * i / steps;
                points.Add(new RPoint(center.X + radius * Math.Cos(t), center.Y + radius * Math.Sin(t)));
            }
            return Oriented(points);
        }

        private static List<RPoint> Oriented(List<RPoint> points)
        {
            int count = points.Count;
            double area = 0;
            for (int i = 0; i < count; i++)
            {
                RPoint a = points[i], b = points[(i + 1) % count];
                area += a.X * b.Y - b.X * a.Y;
            }
            if (area < 0)
            {
                points.Reverse();
            }
            return points;
        }

        private static List<List<RPoint>> SplitDashes(List<RPoint> points, bool closed, Pen pen)
        {
            var dashes = new List<List<RPoint>>();
            double scale = Math.Max(pen.Width, 1e-6);
            double patternTotal = 0;
            foreach (float d in pen.Dashes)
            {
                patternTotal += Math.Max(d, 0) * scale;
            }
            if (!(patternTotal > 1e-9) || points.Count < 2)
            {
                return dashes;
            }
            var path = new List<RPoint>(points);
            if (closed)
            {
                path.Add(points[0]);
            }
            double offset = pen.DashOffset * scale % patternTotal;
            if (offset < 0)
            {
                offset += patternTotal;
            }
            int index = 0;
            double remaining = Math.Max(pen.Dashes[0], 0) * scale;
            while (offset > 0)
            {
                if (offset >= remaining)
                {
                    offset -= remaining;
                    index = (index + 1) % pen.Dashes.Length;
                    remaining = Math.Max(pen.Dashes[index], 0) * scale;
                }
                else
                {
                    remaining -= offset;
                    offset = 0;
                }
            }
            var current = new List<RPoint>();
            bool drawing = index % 2 == 0;
            if (drawing)
            {
                current.Add(path[0]);
            }
            int guard = 0;
            for (int i = 0; i < path.Count - 1; i++)
            {
                RPoint a = path[i], b = path[i + 1];
                double length = Distance(a, b);
                while (length > 0)
                {
                    if (++guard > Geometry.MaxPoints)
                    {
                        throw new OverflowException("The dash pattern is too fine to draw.");
                    }
                    if (remaining >= length)
                    {
                        remaining -= length;
                        if (drawing)
                        {
                            current.Add(b);
                        }
                        length = 0;
                    }
                    else
                    {
                        double t = remaining / length;
                        var cut = new RPoint(a.X + (b.X - a.X) * t, a.Y + (b.Y - a.Y) * t);
                        current.Add(cut);
                        if (drawing)
                        {
                            dashes.Add(current);
                            current = new List<RPoint>();
                        }
                        drawing = !drawing;
                        length -= remaining;
                        a = cut;
                        index = (index + 1) % pen.Dashes.Length;
                        remaining = Math.Max(pen.Dashes[index], 0) * scale;
                        if (!drawing)
                        {
                            current.Clear();
                        }
                    }
                }
            }
            if (drawing && current.Count > 1)
            {
                dashes.Add(current);
            }
            return dashes;
        }
    }
}
