// Шрифты WinForms на CoreCLR (22.12): файлы TrueType системы FossAi
// (/usr/share/fonts/fossai - те же, что у стола), растеризованные своим TrueType
// (перенос crates/ttf) в нужном кегле. Своя среда рисовала одним растровым шрифтом
// стола, растянутым под кегль; здесь Font("Segoe UI", 14) - это настоящие 14 пунктов.
//
// Имена Windows сводятся к шрифтам системы: моноширинные (Consolas, Courier New,
// Lucida Console, Cascadia, *Mono*) - JetBrains Mono, с засечками (Times New Roman,
// Georgia, Cambria, *Serif*) - DejaVu Serif, если он есть, остальные (Segoe UI,
// Microsoft Sans Serif, Arial, Tahoma...) - Inter, шрифт интерфейса FossAi. Знака
// нет в шрифте - DejaVu Sans. Жирный - синтетический (у Inter переменный вес, а
// вариации растеризатор не применяет), курсива нет.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;

namespace FossAi.WinForms.Text
{
    internal sealed class Face
    {
        public TrueTypeFont Font;
        public string Name;
    }

    internal static class FontSystem
    {
        private static readonly object Sync = new object();
        private static readonly Dictionary<string, Face> Loaded = new Dictionary<string, Face>(StringComparer.OrdinalIgnoreCase);
        private static readonly Dictionary<(Face, int, int, bool), GlyphBitmap> Glyphs = new Dictionary<(Face, int, int, bool), GlyphBitmap>();
        private const int MaxCachedGlyphs = 8192;

        // Кегль шрифта форм по умолчанию (Segoe UI 9 pt при 96 dpi) в точках.
        public const float BasePixels = 12f;

        private static IEnumerable<string> Directories()
        {
            string forced = Environment.GetEnvironmentVariable("FOSSAI_WINFORMS_FONTS");
            if (!string.IsNullOrEmpty(forced))
            {
                foreach (string dir in forced.Split(Path.PathSeparator))
                {
                    yield return dir;
                }
            }
            yield return "/usr/share/fonts/fossai";
            yield return Path.Combine(AppContext.BaseDirectory, "fonts");
        }

        private static Face Load(string file)
        {
            lock (Sync)
            {
                if (Loaded.TryGetValue(file, out Face known))
                {
                    return known;
                }
                Face face = null;
                foreach (string dir in Directories())
                {
                    string path = Path.Combine(dir, file);
                    try
                    {
                        if (File.Exists(path))
                        {
                            TrueTypeFont font = TrueTypeFont.Parse(File.ReadAllBytes(path));
                            if (font != null)
                            {
                                face = new Face { Font = font, Name = file };
                                break;
                            }
                        }
                    }
                    catch (IOException)
                    {
                    }
                    catch (UnauthorizedAccessException)
                    {
                    }
                }
                Loaded[file] = face;
                return face;
            }
        }

        private static Face Sans => Load("Inter.ttf") ?? Load("DejaVuSans.ttf");

        private static Face Fallback => Load("DejaVuSans.ttf");

        public static Face FaceFor(string family)
        {
            string name = (family ?? string.Empty).ToLowerInvariant();
            if (name.Contains("mono") || name.Contains("consolas") || name.Contains("courier") || name.Contains("lucida console") || name.Contains("cascadia") || name.Contains("fixed"))
            {
                return Load("JetBrainsMono.ttf") ?? Load("DejaVuSansMono.ttf") ?? Sans;
            }
            if ((name.Contains("serif") && !name.Contains("sans")) || name.Contains("times") || name.Contains("georgia") || name.Contains("cambria") || name.Contains("garamond"))
            {
                return Load("DejaVuSerif.ttf") ?? Sans;
            }
            return Sans;
        }

        // Точки кегля шрифта при DPI программы.
        public static float PixelSize(Font font)
        {
            float dpi = Dpi.DeviceDpi;
            switch (font.Unit)
            {
                case GraphicsUnit.Point:
                    return font.Size * dpi / 72f;
                case GraphicsUnit.Inch:
                    return font.Size * dpi;
                case GraphicsUnit.Document:
                    return font.Size * dpi / 300f;
                case GraphicsUnit.Millimeter:
                    return font.Size * dpi / 25.4f;
                default:
                    return font.Size;
            }
        }

        public static float Embolden(Font font, float px) => font != null && font.Bold ? Math.Max(0.6f, px / 22f) : 0;

        // Высота строки (Font.GetHeight) в точках программы.
        public static float LineHeight(Face face, float px)
        {
            if (face == null)
            {
                return px * 1.25f;
            }
            float s = face.Font.Scale(px);
            float line = (face.Font.Ascender - face.Font.Descender + face.Font.LineGap) * s;
            return line > 0 ? line : px * 1.25f;
        }

        public static float Ascent(Face face, float px) => face == null ? px : face.Font.Ascender * face.Font.Scale(px);

        public static float LineHeight(Font font) => LineHeight(FaceFor(font.Name), PixelSize(font));

        // Ширина строки в точках программы.
        public static float Measure(Font font, string text) => Measure(FaceFor(font?.Name), font == null ? BasePixels * Dpi.TextScale : PixelSize(font), Embolden(font, PixelSize(font ?? DefaultFont)), text);

        private static Font defaultFont;

        public static Font DefaultFont => defaultFont ??= new Font("Segoe UI", 9f);

        public static float Measure(Face face, float px, float embolden, string text)
        {
            if (string.IsNullOrEmpty(text))
            {
                return 0;
            }
            float width = 0;
            for (int i = 0; i < text.Length; i++)
            {
                int code = text[i];
                if (char.IsHighSurrogate(text[i]) && i + 1 < text.Length && char.IsLowSurrogate(text[i + 1]))
                {
                    code = char.ConvertToUtf32(text[i], text[i + 1]);
                    i++;
                }
                width += Advance(face, px, embolden, code);
            }
            return width;
        }

        public static float Advance(Face face, float px, float embolden, int code)
        {
            if (face == null)
            {
                return px * 0.55f;
            }
            if (code == '\t')
            {
                return Advance(face, px, embolden, ' ') * 4;
            }
            int glyph = face.Font.GlyphIndex(code);
            if (glyph == 0 && code >= 32)
            {
                Face fallback = Fallback;
                if (fallback != null && fallback != face)
                {
                    int other = fallback.Font.GlyphIndex(code);
                    if (other != 0)
                    {
                        return fallback.Font.Advance(other, px) + embolden;
                    }
                }
            }
            return face.Font.Advance(glyph, px) + embolden;
        }

        // Растр знака; null - знака нет ни в одном шрифте (рисуется рамкой).
        public static GlyphBitmap Glyph(Face face, float px, float embolden, int code)
        {
            if (face == null || code < 32)
            {
                return null;
            }
            Face use = face;
            int glyph = face.Font.GlyphIndex(code);
            if (glyph == 0)
            {
                Face fallback = Fallback;
                int other = fallback != null ? fallback.Font.GlyphIndex(code) : 0;
                if (other == 0)
                {
                    return null;
                }
                use = fallback;
                glyph = other;
            }
            int pxKey = (int)Math.Round(px * 64);
            var key = (use, pxKey, glyph, embolden > 0);
            lock (Sync)
            {
                if (Glyphs.TryGetValue(key, out GlyphBitmap known))
                {
                    return known;
                }
            }
            GlyphBitmap bitmap = use.Font.Rasterize(glyph, pxKey / 64f, embolden);
            lock (Sync)
            {
                if (Glyphs.Count >= MaxCachedGlyphs)
                {
                    Glyphs.Clear();
                }
                Glyphs[key] = bitmap;
            }
            return bitmap;
        }
    }
}
