// Области отсечения (перенос crates/raster/src/region.rs): Region и Graphics.Clip -
// программа операций в обратной польской записи; маска точек там, где идёт
// рисование, проверка одной точки, границы.

using System;
using System.Collections.Generic;

namespace FossAi.WinForms.Raster
{
    internal enum Combine
    {
        Replace,
        Intersect,
        Union,
        Xor,
        Exclude,
        Complement,
    }

    internal struct Element
    {
        public int Kind; // 0 бесконечность, 1 пусто, 2 путь, 3 операция
        public Combine Combine;
        public float[] Points;
        public byte[] Types;
        public FillRule Rule;
    }

    internal static class RegionProgram
    {
        private static Combine CombineFrom(int code) => code switch
        {
            1 => Combine.Intersect,
            2 => Combine.Union,
            3 => Combine.Xor,
            4 => Combine.Exclude,
            5 => Combine.Complement,
            _ => Combine.Replace,
        };

        private static bool Apply(Combine c, bool a, bool b) => c switch
        {
            Combine.Replace => b,
            Combine.Intersect => a && b,
            Combine.Union => a || b,
            Combine.Xor => a != b,
            Combine.Exclude => a && !b,
            _ => b && !a,
        };

        // По пять чисел на шаг: вид, CombineMode, первая точка, число точек, FillMode.
        public static List<Element> Decode(int[] ops, float[] points, byte[] types)
        {
            var elements = new List<Element>();
            if (ops == null)
            {
                return elements;
            }
            points ??= Array.Empty<float>();
            types ??= Array.Empty<byte>();
            for (int i = 0; i + 5 <= ops.Length; i += 5)
            {
                switch (ops[i])
                {
                    case 0:
                        elements.Add(new Element { Kind = 0 });
                        break;
                    case 1:
                        elements.Add(new Element { Kind = 1 });
                        break;
                    case 3:
                        elements.Add(new Element { Kind = 3, Combine = CombineFrom(ops[i + 1]) });
                        break;
                    default:
                    {
                        int start = ops[i + 2], count = ops[i + 3];
                        long end = (long)start + count;
                        if (start < 0 || count < 0 || end > types.Length || end * 2 > points.Length)
                        {
                            elements.Add(new Element { Kind = 1 });
                            break;
                        }
                        elements.Add(new Element
                        {
                            Kind = 2,
                            Points = points.AsSpan(start * 2, count * 2).ToArray(),
                            Types = types.AsSpan(start, count).ToArray(),
                            Rule = ops[i + 4] == 1 ? FillRule.NonZero : FillRule.EvenOdd,
                        });
                        break;
                    }
                }
            }
            return elements;
        }

        private static List<List<RPoint>> Polygons(float[] points, byte[] types, in RMatrix matrix)
        {
            var output = new List<List<RPoint>>();
            foreach (var figure in Geometry.Flatten(points, types, matrix, 0.25))
            {
                output.Add(figure.Points);
            }
            return output;
        }

        public static Mask BuildMask(List<Element> elements, in RMatrix matrix, Bounds bounds)
        {
            int width = bounds.Width;
            int size = width * bounds.Height;
            var stack = new List<byte[]>();
            byte[] Filled(byte v)
            {
                var a = new byte[size];
                if (v != 0)
                {
                    Array.Fill(a, v);
                }
                return a;
            }
            foreach (var element in elements)
            {
                switch (element.Kind)
                {
                    case 0:
                        stack.Add(Filled(255));
                        break;
                    case 1:
                        stack.Add(Filled(0));
                        break;
                    case 2:
                    {
                        var shape = Filled(0);
                        var polygons = Polygons(element.Points, element.Types, matrix);
                        Scan.Rasterize(polygons, element.Rule, false, bounds, (y, x, row, start, length) =>
                        {
                            int baseIndex = (y - bounds.Y0) * width + (x - bounds.X0);
                            if (baseIndex >= 0 && baseIndex + length <= shape.Length)
                            {
                                Array.Copy(row, start, shape, baseIndex, length);
                            }
                        });
                        stack.Add(shape);
                        break;
                    }
                    default:
                    {
                        if (stack.Count == 0)
                        {
                            continue;
                        }
                        byte[] b = stack[stack.Count - 1];
                        stack.RemoveAt(stack.Count - 1);
                        if (stack.Count == 0)
                        {
                            stack.Add(b);
                            continue;
                        }
                        byte[] a = stack[stack.Count - 1];
                        for (int i = 0; i < a.Length && i < b.Length; i++)
                        {
                            a[i] = Apply(element.Combine, a[i] != 0, b[i] != 0) ? (byte)255 : (byte)0;
                        }
                        break;
                    }
                }
            }
            byte[] data;
            if (stack.Count > 0)
            {
                data = stack[stack.Count - 1];
                stack.RemoveAt(stack.Count - 1);
            }
            else
            {
                data = Filled(255);
            }
            while (stack.Count > 0)
            {
                byte[] rest = stack[stack.Count - 1];
                stack.RemoveAt(stack.Count - 1);
                for (int i = 0; i < data.Length && i < rest.Length; i++)
                {
                    data[i] = Math.Max(data[i], rest[i]);
                }
            }
            return new Mask(bounds, data);
        }

        public static bool Contains(List<Element> elements, double x, double y)
        {
            var stack = new List<bool>();
            foreach (var element in elements)
            {
                switch (element.Kind)
                {
                    case 0:
                        stack.Add(true);
                        break;
                    case 1:
                        stack.Add(false);
                        break;
                    case 2:
                        stack.Add(Scan.Contains(Polygons(element.Points, element.Types, RMatrix.Identity), element.Rule, x, y));
                        break;
                    default:
                    {
                        bool b = Pop(stack);
                        bool a = Pop(stack);
                        stack.Add(Apply(element.Combine, a, b));
                        break;
                    }
                }
            }
            return stack.Contains(true) || elements.Count == 0;
        }

        private static bool Pop(List<bool> stack)
        {
            if (stack.Count == 0)
            {
                return false;
            }
            bool v = stack[stack.Count - 1];
            stack.RemoveAt(stack.Count - 1);
            return v;
        }

        // Границы: 0 бесконечность, 1 пусто, 2 прямоугольник (x0, y0, x1, y1).
        public static int Extent(List<Element> elements, out double[] box)
        {
            var stack = new List<(int Kind, double[] Box)>();
            foreach (var element in elements)
            {
                (int, double[]) value;
                switch (element.Kind)
                {
                    case 0:
                        value = (0, null);
                        break;
                    case 1:
                        value = (1, null);
                        break;
                    case 2:
                    {
                        double[] b = null;
                        for (int i = 0; i + 1 < element.Points.Length; i += 2)
                        {
                            double x = element.Points[i], y = element.Points[i + 1];
                            if (!double.IsFinite(x) || !double.IsFinite(y))
                            {
                                continue;
                            }
                            b = b == null ? new[] { x, y, x, y } : new[] { Math.Min(b[0], x), Math.Min(b[1], y), Math.Max(b[2], x), Math.Max(b[3], y) };
                        }
                        value = b != null && b[2] > b[0] && b[3] > b[1] ? (2, b) : (1, null);
                        break;
                    }
                    default:
                    {
                        var b = PopExtent(stack);
                        var a = PopExtent(stack);
                        value = CombineExtent(element.Combine, a, b);
                        break;
                    }
                }
                stack.Add(value);
            }
            var result = stack.Count > 0 ? PopExtent(stack) : (0, null);
            while (stack.Count > 0)
            {
                result = CombineExtent(Combine.Union, PopExtent(stack), result);
            }
            box = result.Item2;
            return result.Item1;
        }

        private static (int, double[]) PopExtent(List<(int, double[])> stack)
        {
            if (stack.Count == 0)
            {
                return (1, null);
            }
            var v = stack[stack.Count - 1];
            stack.RemoveAt(stack.Count - 1);
            return v;
        }

        private static (int, double[]) CombineExtent(Combine combine, (int Kind, double[] Box) a, (int Kind, double[] Box) b)
        {
            switch (combine)
            {
                case Combine.Replace:
                    return b;
                case Combine.Intersect:
                    if (a.Kind == 0)
                    {
                        return b;
                    }
                    if (b.Kind == 0)
                    {
                        return a;
                    }
                    if (a.Kind == 2 && b.Kind == 2)
                    {
                        var r = new[] { Math.Max(a.Box[0], b.Box[0]), Math.Max(a.Box[1], b.Box[1]), Math.Min(a.Box[2], b.Box[2]), Math.Min(a.Box[3], b.Box[3]) };
                        return r[2] > r[0] && r[3] > r[1] ? (2, r) : (1, null);
                    }
                    return (1, null);
                case Combine.Union:
                case Combine.Xor:
                    if (a.Kind == 0 || b.Kind == 0)
                    {
                        return (0, null);
                    }
                    if (a.Kind == 1)
                    {
                        return b;
                    }
                    if (b.Kind == 1)
                    {
                        return a;
                    }
                    return (2, new[] { Math.Min(a.Box[0], b.Box[0]), Math.Min(a.Box[1], b.Box[1]), Math.Max(a.Box[2], b.Box[2]), Math.Max(a.Box[3], b.Box[3]) });
                case Combine.Exclude:
                    return a;
                default:
                    return b;
            }
        }
    }
}
