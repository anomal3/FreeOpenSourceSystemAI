// TrueType на C# (22.12): перенос crates/ttf - того же разбора и растеризатора, каким
// стол FossAi рисует шрифты системы (/usr/share/fonts/fossai). Таблицы head, hhea,
// maxp, hmtx, cmap (форматы 4 и 12), loca, glyf - простые и составные глифы;
// переменные шрифты (Inter) - начертанием по умолчанию; хинтинга нет, покрытие - по
// площади (как font-rs и stb_truetype без хинтов). Файл шрифта - недоверенные
// данные: каждое чтение проверено по длине, вложенность и число точек ограничены.

using System;
using System.Collections.Generic;

namespace FossAi.WinForms.Text
{
    internal sealed class GlyphBitmap
    {
        public int Width;
        public int Height;
        // Сдвиг левого края растра от пера, точки.
        public int Left;
        // Сдвиг верхнего края растра от базовой линии (вверх - минус).
        public int Top;
        public float Advance;
        public byte[] Coverage = Array.Empty<byte>();
    }

    internal sealed class TrueTypeFont
    {
        private const int MaxDepth = 8;
        private const int MaxPoints = 16 * 1024;
        private const int MaxSide = 1024;

        private readonly byte[] data;
        private readonly int unitsPerEm;
        private readonly bool longLoca;
        private readonly int glyphCount;
        private readonly int hMetrics;
        private readonly int cmap;
        private readonly int cmapFormat;
        private readonly int loca;
        private readonly int glyf;
        private readonly int glyfLength;
        private readonly int hmtx;

        public readonly short Ascender;
        public readonly short Descender;
        public readonly short LineGap;

        private TrueTypeFont(byte[] data, int unitsPerEm, bool longLoca, int glyphCount, int hMetrics, short ascender, short descender, short lineGap,
            int cmap, int cmapFormat, int loca, int glyf, int glyfLength, int hmtx)
        {
            this.data = data;
            this.unitsPerEm = unitsPerEm;
            this.longLoca = longLoca;
            this.glyphCount = glyphCount;
            this.hMetrics = hMetrics;
            Ascender = ascender;
            Descender = descender;
            LineGap = lineGap;
            this.cmap = cmap;
            this.cmapFormat = cmapFormat;
            this.loca = loca;
            this.glyf = glyf;
            this.glyfLength = glyfLength;
            this.hmtx = hmtx;
        }

        private static bool U16(byte[] d, long at, out int value)
        {
            if (at < 0 || at + 2 > d.Length)
            {
                value = 0;
                return false;
            }
            value = (d[at] << 8) | d[at + 1];
            return true;
        }

        private static int U16(byte[] d, long at) => U16(d, at, out int v) ? v : -1;

        private static int I16(byte[] d, long at) => at < 0 || at + 2 > d.Length ? 0 : (short)((d[at] << 8) | d[at + 1]);

        private static long U32(byte[] d, long at) => at < 0 || at + 4 > d.Length ? -1 : ((long)d[at] << 24) | ((long)d[at + 1] << 16) | ((long)d[at + 2] << 8) | d[at + 3];

        // null - это не TrueType с контурами glyf или он испорчен.
        public static TrueTypeFont Parse(byte[] data)
        {
            if (data == null || data.Length < 12)
            {
                return null;
            }
            int tables = U16(data, 4);
            if (tables <= 0)
            {
                return null;
            }
            bool Find(string tag, out int offset, out int length)
            {
                for (int i = 0; i < tables; i++)
                {
                    long record = 12 + i * 16L;
                    if (record + 16 > data.Length)
                    {
                        break;
                    }
                    if (data[record] == tag[0] && data[record + 1] == tag[1] && data[record + 2] == tag[2] && data[record + 3] == tag[3])
                    {
                        long o = U32(data, record + 8), l = U32(data, record + 12);
                        if (o < 0 || l < 0 || o > data.Length)
                        {
                            break;
                        }
                        offset = (int)o;
                        length = (int)Math.Min(l, data.Length - o);
                        return true;
                    }
                }
                offset = 0;
                length = 0;
                return false;
            }
            if (!Find("head", out int head, out _) || !Find("hhea", out int hhea, out _) || !Find("maxp", out int maxp, out _)
                || !Find("hmtx", out int hmtx, out _) || !Find("cmap", out int cmapTable, out _) || !Find("loca", out int loca, out _)
                || !Find("glyf", out int glyf, out int glyfLength))
            {
                return null;
            }
            int unitsPerEm = U16(data, head + 18);
            bool longLoca = I16(data, head + 50) != 0;
            int glyphCount = U16(data, maxp + 4);
            short ascender = (short)I16(data, hhea + 4);
            short descender = (short)I16(data, hhea + 6);
            short lineGap = (short)I16(data, hhea + 8);
            int hMetrics = U16(data, hhea + 34);
            if (unitsPerEm <= 0 || hMetrics <= 0 || glyphCount <= 0)
            {
                return null;
            }
            int count = U16(data, cmapTable + 2);
            int best = -1, bestFormat = 0;
            for (int i = 0; i < count; i++)
            {
                long record = cmapTable + 4 + i * 8L;
                int platform = U16(data, record);
                int encoding = U16(data, record + 2);
                long sub = U32(data, record + 4);
                if (platform < 0 || sub < 0)
                {
                    return null;
                }
                long offset = cmapTable + sub;
                int format = U16(data, offset);
                bool unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
                if (!unicode)
                {
                    continue;
                }
                if (format == 12)
                {
                    best = (int)offset;
                    bestFormat = 12;
                }
                else if (format == 4 && best < 0)
                {
                    best = (int)offset;
                    bestFormat = 4;
                }
            }
            if (best < 0)
            {
                return null;
            }
            return new TrueTypeFont(data, unitsPerEm, longLoca, glyphCount, hMetrics, ascender, descender, lineGap, best, bestFormat, loca, glyf, glyfLength, hmtx);
        }

        public float Scale(float px) => px / unitsPerEm;

        // Номер глифа знака; ноль - знака в шрифте нет.
        public int GlyphIndex(int code)
        {
            int found = cmapFormat == 12 ? Format12(code) : Format4(code);
            return found > 0 && found < glyphCount ? found : 0;
        }

        private int Format12(int code)
        {
            long groups = U32(data, cmap + 12);
            long low = 0, high = Math.Max(groups, 0);
            while (low < high)
            {
                long mid = (low + high) / 2;
                long group = cmap + 16 + mid * 12;
                long start = U32(data, group), end = U32(data, group + 4);
                if (start < 0 || end < 0)
                {
                    return 0;
                }
                if (code < start)
                {
                    high = mid;
                }
                else if (code > end)
                {
                    low = mid + 1;
                }
                else
                {
                    long glyph = U32(data, group + 8);
                    return glyph < 0 ? 0 : (int)((glyph + (code - start)) & 0xFFFF);
                }
            }
            return 0;
        }

        private int Format4(int code)
        {
            if (code > 0xFFFF)
            {
                return 0;
            }
            int segments = U16(data, cmap + 6) / 2;
            if (segments <= 0)
            {
                return 0;
            }
            long ends = cmap + 14;
            long starts = ends + segments * 2 + 2;
            long deltas = starts + segments * 2;
            long ranges = deltas + segments * 2;
            for (int segment = 0; segment < segments; segment++)
            {
                int end = U16(data, ends + segment * 2);
                if (end < 0)
                {
                    return 0;
                }
                if (code > end)
                {
                    continue;
                }
                int start = U16(data, starts + segment * 2);
                if (start < 0 || code < start)
                {
                    return 0;
                }
                int delta = U16(data, deltas + segment * 2);
                long rangeAt = ranges + segment * 2;
                int range = U16(data, rangeAt);
                if (delta < 0 || range < 0)
                {
                    return 0;
                }
                if (range == 0)
                {
                    return (code + delta) & 0xFFFF;
                }
                int glyph = U16(data, rangeAt + range + (code - start) * 2L);
                return glyph <= 0 ? 0 : (glyph + delta) & 0xFFFF;
            }
            return 0;
        }

        private int AdvanceUnits(int glyph)
        {
            int index = Math.Min(glyph, hMetrics - 1);
            return Math.Max(U16(data, hmtx + index * 4L), 0);
        }

        public float Advance(int glyph, float px) => AdvanceUnits(glyph) * px / unitsPerEm;

        private bool GlyphRange(int glyph, out int at, out int length)
        {
            long start, end;
            if (longLoca)
            {
                start = U32(data, loca + glyph * 4L);
                end = U32(data, loca + glyph * 4L + 4);
            }
            else
            {
                start = U16(data, loca + glyph * 2L) * 2L;
                end = U16(data, loca + glyph * 2L + 2) * 2L;
            }
            at = 0;
            length = 0;
            if (start < 0 || end < 0 || end < start || end > glyfLength)
            {
                return false;
            }
            at = (int)(glyf + start);
            length = (int)(end - start);
            return true;
        }

        private struct P
        {
            public float X, Y;
            public bool On;
        }

        private bool Contours(int glyph, int depth, List<List<P>> output)
        {
            if (depth > MaxDepth || !GlyphRange(glyph, out int at, out int length))
            {
                return false;
            }
            if (length == 0)
            {
                return true;
            }
            int contours = I16(data, at);
            if (contours < 0)
            {
                return Composite(at + 10, depth, output);
            }
            int endsAt = at + 10;
            var ends = new int[contours];
            for (int i = 0; i < contours; i++)
            {
                int e = U16(data, endsAt + i * 2L);
                if (e < 0)
                {
                    return false;
                }
                ends[i] = e;
            }
            int points = contours > 0 ? ends[contours - 1] + 1 : 0;
            if (points > MaxPoints)
            {
                return false;
            }
            int instructions = U16(data, endsAt + contours * 2L);
            if (instructions < 0)
            {
                return false;
            }
            long cursor = endsAt + contours * 2L + 2 + instructions;
            var flags = new byte[points];
            int filled = 0;
            while (filled < points)
            {
                if (cursor >= data.Length)
                {
                    return false;
                }
                byte flag = data[cursor++];
                flags[filled++] = flag;
                if ((flag & 8) != 0)
                {
                    if (cursor >= data.Length)
                    {
                        return false;
                    }
                    int repeat = data[cursor++];
                    for (int r = 0; r < repeat && filled < points; r++)
                    {
                        flags[filled++] = flag;
                    }
                }
            }
            int[] ReadCoords(int shortBit, int sameBit)
            {
                int value = 0;
                var coords = new int[points];
                for (int i = 0; i < points; i++)
                {
                    byte flag = flags[i];
                    if ((flag & shortBit) != 0)
                    {
                        if (cursor >= data.Length)
                        {
                            return null;
                        }
                        int delta = data[cursor++];
                        value += (flag & sameBit) != 0 ? delta : -delta;
                    }
                    else if ((flag & sameBit) == 0)
                    {
                        if (cursor + 2 > data.Length)
                        {
                            return null;
                        }
                        value += I16(data, cursor);
                        cursor += 2;
                    }
                    coords[i] = value;
                }
                return coords;
            }
            int[] xs = ReadCoords(2, 16);
            if (xs == null)
            {
                return false;
            }
            int[] ys = ReadCoords(4, 32);
            if (ys == null)
            {
                return false;
            }
            int first = 0;
            foreach (int end in ends)
            {
                if (end < first || end >= points)
                {
                    return false;
                }
                var contour = new List<P>(end - first + 1);
                for (int i = first; i <= end; i++)
                {
                    contour.Add(new P { X = xs[i], Y = ys[i], On = (flags[i] & 1) != 0 });
                }
                output.Add(contour);
                first = end + 1;
            }
            return true;
        }

        private bool Composite(long at, int depth, List<List<P>> output)
        {
            while (true)
            {
                int flags = U16(data, at);
                int glyph = U16(data, at + 2);
                if (flags < 0 || glyph < 0)
                {
                    return false;
                }
                at += 4;
                float dx, dy;
                if ((flags & 1) != 0)
                {
                    dx = I16(data, at);
                    dy = I16(data, at + 2);
                    at += 4;
                }
                else
                {
                    if (at + 2 > data.Length)
                    {
                        return false;
                    }
                    dx = (sbyte)data[at];
                    dy = (sbyte)data[at + 1];
                    at += 2;
                }
                float F2(long p) => I16(data, p) / 16384f;
                float a = 1, b = 0, c = 0, d = 1;
                if ((flags & 8) != 0)
                {
                    a = F2(at);
                    d = a;
                    at += 2;
                }
                else if ((flags & 0x40) != 0)
                {
                    a = F2(at);
                    d = F2(at + 2);
                    at += 4;
                }
                else if ((flags & 0x80) != 0)
                {
                    a = F2(at);
                    b = F2(at + 2);
                    c = F2(at + 4);
                    d = F2(at + 6);
                    at += 8;
                }
                var part = new List<List<P>>();
                if (!Contours(glyph, depth + 1, part))
                {
                    return false;
                }
                if ((flags & 2) == 0)
                {
                    dx = 0;
                    dy = 0;
                }
                foreach (var contour in part)
                {
                    var moved = new List<P>(contour.Count);
                    foreach (var p in contour)
                    {
                        moved.Add(new P { X = a * p.X + c * p.Y + dx, Y = b * p.X + d * p.Y + dy, On = p.On });
                    }
                    output.Add(moved);
                }
                int total = 0;
                foreach (var contour in output)
                {
                    total += contour.Count;
                }
                if (total > MaxPoints)
                {
                    return false;
                }
                if ((flags & 0x20) == 0)
                {
                    return true;
                }
            }
        }

        // Растр глифа для размера px (высота em в точках). embolden - синтетический
        // жирный (у Inter переменный вес, а вариации не применяются): контур
        // расширяется на embolden точек размазыванием покрытия вправо.
        public GlyphBitmap Rasterize(int glyph, float px, float embolden)
        {
            float scale = px / unitsPerEm;
            float advance = AdvanceUnits(glyph) * scale + embolden;
            var contours = new List<List<P>>();
            if (!Contours(glyph, 0, contours) || contours.Count == 0)
            {
                return new GlyphBitmap { Advance = advance };
            }
            float minX = float.MaxValue, minY = float.MaxValue, maxX = float.MinValue, maxY = float.MinValue;
            for (int c = 0; c < contours.Count; c++)
            {
                var contour = contours[c];
                for (int i = 0; i < contour.Count; i++)
                {
                    var p = contour[i];
                    p.X *= scale;
                    p.Y = -p.Y * scale;
                    contour[i] = p;
                    minX = Math.Min(minX, p.X);
                    minY = Math.Min(minY, p.Y);
                    maxX = Math.Max(maxX, p.X);
                    maxY = Math.Max(maxY, p.Y);
                }
            }
            int left = (int)Math.Floor(minX);
            int top = (int)Math.Floor(minY);
            int width = Math.Clamp((int)Math.Ceiling(maxX) - left, 0, MaxSide);
            int height = Math.Clamp((int)Math.Ceiling(maxY) - top, 0, MaxSide);
            if (width == 0 || height == 0)
            {
                return new GlyphBitmap { Advance = advance, Left = left, Top = top };
            }
            var raster = new Accumulator(width, height);
            foreach (var contour in contours)
            {
                raster.Contour(contour, left, top);
            }
            byte[] coverage = raster.Finish();
            if (embolden > 0)
            {
                int extra = Math.Max(1, (int)Math.Round(embolden));
                var wider = new byte[(width + extra) * height];
                for (int y = 0; y < height; y++)
                {
                    for (int x = 0; x < width + extra; x++)
                    {
                        int best = 0;
                        for (int k = 0; k <= extra; k++)
                        {
                            int sx = x - k;
                            if (sx >= 0 && sx < width)
                            {
                                best = Math.Max(best, coverage[y * width + sx]);
                            }
                        }
                        wider[y * (width + extra) + x] = (byte)best;
                    }
                }
                coverage = wider;
                width += extra;
            }
            return new GlyphBitmap { Width = width, Height = height, Left = left, Top = top, Advance = advance, Coverage = coverage };
        }

        // Накопитель площадей (как у font-rs): отрезок прибавляет к ячейкам свою долю
        // покрытия со знаком направления; сумма по растру - покрытие.
        private sealed class Accumulator
        {
            private readonly int w;
            private readonly int h;
            private readonly float[] acc;

            public Accumulator(int w, int h)
            {
                this.w = w;
                this.h = h;
                acc = new float[w * h + 4];
            }

            public void Contour(List<P> points, int shiftX, int shiftY)
            {
                int n = points.Count;
                if (n < 2)
                {
                    return;
                }
                (float X, float Y, bool On) At(int index)
                {
                    var p = points[index % n];
                    return (p.X - shiftX, p.Y - shiftY, p.On);
                }
                int firstOn = -1;
                for (int i = 0; i < n; i++)
                {
                    if (points[i].On)
                    {
                        firstOn = i;
                        break;
                    }
                }
                float sx, sy;
                int begin;
                if (firstOn >= 0)
                {
                    var s = At(firstOn);
                    sx = s.X;
                    sy = s.Y;
                    begin = firstOn;
                }
                else
                {
                    var a = At(0);
                    var b = At(1);
                    sx = (a.X + b.X) / 2;
                    sy = (a.Y + b.Y) / 2;
                    begin = 0;
                }
                float cx = sx, cy = sy;
                bool hasControl = false;
                float ctlX = 0, ctlY = 0;
                for (int step = 1; step <= n; step++)
                {
                    var p = At(begin + step);
                    if (p.On)
                    {
                        if (hasControl)
                        {
                            Quad(cx, cy, ctlX, ctlY, p.X, p.Y);
                            hasControl = false;
                        }
                        else
                        {
                            Line(cx, cy, p.X, p.Y);
                        }
                        cx = p.X;
                        cy = p.Y;
                    }
                    else if (!hasControl)
                    {
                        ctlX = p.X;
                        ctlY = p.Y;
                        hasControl = true;
                    }
                    else
                    {
                        float mx = (ctlX + p.X) / 2, my = (ctlY + p.Y) / 2;
                        Quad(cx, cy, ctlX, ctlY, mx, my);
                        cx = mx;
                        cy = my;
                        ctlX = p.X;
                        ctlY = p.Y;
                    }
                }
                if (hasControl)
                {
                    Quad(cx, cy, ctlX, ctlY, sx, sy);
                }
                else
                {
                    Line(cx, cy, sx, sy);
                }
            }

            private void Quad(float x0, float y0, float x1, float y1, float x2, float y2)
            {
                float dx = x0 - 2 * x1 + x2, dy = y0 - 2 * y1 + y2;
                float dev = dx * dx + dy * dy;
                if (dev < 0.333f)
                {
                    Line(x0, y0, x2, y2);
                    return;
                }
                int n = Math.Clamp((int)(1 + MathF.Sqrt(MathF.Sqrt(3 * dev))), 1, 64);
                float px = x0, py = y0;
                for (int i = 1; i <= n; i++)
                {
                    float t = i / (float)n, u = 1 - t;
                    float qx = u * u * x0 + 2 * u * t * x1 + t * t * x2;
                    float qy = u * u * y0 + 2 * u * t * y1 + t * t * y2;
                    Line(px, py, qx, qy);
                    px = qx;
                    py = qy;
                }
            }

            private void Line(float ax, float ay, float bx, float by)
            {
                if (ay == by)
                {
                    return;
                }
                float dir;
                float p0x, p0y, p1x, p1y;
                if (ay < by)
                {
                    dir = 1;
                    p0x = ax;
                    p0y = ay;
                    p1x = bx;
                    p1y = by;
                }
                else
                {
                    dir = -1;
                    p0x = bx;
                    p0y = by;
                    p1x = ax;
                    p1y = ay;
                }
                float dxdy = (p1x - p0x) / (p1y - p0y);
                float x = p0x;
                int y0 = p0y < 0 ? 0 : (int)p0y;
                if (p0y < 0)
                {
                    x -= p0y * dxdy;
                }
                float wf = w;
                int yEnd = Math.Min(Math.Max((int)Math.Ceiling(p1y), 0), h);
                for (int y = y0; y < yEnd; y++)
                {
                    int lineStart = y * w;
                    float dy = Math.Min(y + 1f, p1y) - Math.Max((float)y, p0y);
                    float xNext = x + dxdy * dy;
                    float d = dy * dir;
                    float x0 = Math.Clamp(Math.Min(x, xNext), 0, wf);
                    float x1 = Math.Clamp(Math.Max(x, xNext), 0, wf);
                    float x0Floor = MathF.Floor(x0);
                    int x0i = (int)x0Floor;
                    float x1Ceil = MathF.Ceiling(x1);
                    int x1i = (int)x1Ceil;
                    if (x1i <= x0i + 1)
                    {
                        float xmf = Math.Clamp(0.5f * (x + xNext) - x0Floor, 0, 1);
                        Add(lineStart + x0i, d - d * xmf);
                        Add(lineStart + x0i + 1, d * xmf);
                    }
                    else
                    {
                        float s = 1 / (x1 - x0);
                        float x0f = x0 - x0Floor;
                        float a0 = 0.5f * s * (1 - x0f) * (1 - x0f);
                        float x1f = x1 - x1Ceil + 1;
                        float am = 0.5f * s * x1f * x1f;
                        Add(lineStart + x0i, d * a0);
                        if (x1i == x0i + 2)
                        {
                            Add(lineStart + x0i + 1, d * (1 - a0 - am));
                        }
                        else
                        {
                            float a1 = s * (1.5f - x0f);
                            Add(lineStart + x0i + 1, d * (a1 - a0));
                            for (int xi = x0i + 2; xi < x1i - 1; xi++)
                            {
                                Add(lineStart + xi, d * s);
                            }
                            float a2 = a1 + (x1i - x0i - 3) * s;
                            Add(lineStart + x1i - 1, d * (1 - a2 - am));
                        }
                        Add(lineStart + x1i, d * am);
                    }
                    x = xNext;
                }
            }

            private void Add(int index, float value)
            {
                if (index >= 0 && index < acc.Length)
                {
                    acc[index] += value;
                }
            }

            public byte[] Finish()
            {
                var output = new byte[w * h];
                float sum = 0;
                for (int i = 0; i < w * h; i++)
                {
                    sum += acc[i];
                    float value = Math.Abs(sum);
                    output[i] = (byte)(Math.Min(value, 1f) * 255 + 0.5f);
                }
                return output;
            }
        }
    }
}
