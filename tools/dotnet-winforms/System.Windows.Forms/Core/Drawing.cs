// System.Drawing (фаза N6a): точки, размеры, прямоугольники, цвета и шрифты.
// Кисти и перья — в Paint.cs, Graphics — в Graphics.cs (фаза N9): с N9 рисует
// растеризатор `raster`, и Graphics стал общим для окна и Bitmap.

using System.Globalization;
using System.Windows.Forms;

namespace System.Drawing
{
    [Flags]
    public enum FontStyle
    {
        Regular = 0,
        Bold = 1,
        Italic = 2,
        Underline = 4,
        Strikeout = 8,
    }

    public enum GraphicsUnit
    {
        World = 0,
        Display = 1,
        Pixel = 2,
        Point = 3,
        Inch = 4,
        Document = 5,
        Millimeter = 6,
    }

    // Шрифт — имя и кегль: рисует системный шрифт FreeOS, масштабированный под
    // кегль (фаза N9c, см. Fonts.cs). Имя и размер программа видит свои.
    public sealed class Font : IDisposable, ICloneable
    {
        // Кегль в точках, в котором системный шрифт рисуется без масштаба:
        // Segoe UI 9 pt при 96 dpi — шрифт форм по умолчанию.
        internal const float BasePixels = 12f;

        public Font(FontFamily family, float emSize)
            : this(family, emSize, FontStyle.Regular, GraphicsUnit.Point)
        {
        }

        public Font(FontFamily family, float emSize, FontStyle style)
            : this(family, emSize, style, GraphicsUnit.Point)
        {
        }

        public Font(FontFamily family, float emSize, GraphicsUnit unit)
            : this(family, emSize, FontStyle.Regular, unit)
        {
        }

        public Font(FontFamily family, float emSize, FontStyle style, GraphicsUnit unit)
            : this(family == null ? null : family.Name, emSize, style, unit)
        {
            if (family == null)
            {
                throw new ArgumentNullException("family");
            }
        }

        public Font(string familyName, float emSize, GraphicsUnit unit)
            : this(familyName, emSize, FontStyle.Regular, unit)
        {
        }

        public Font(Font prototype, float newSize)
            : this(prototype.Name, newSize, prototype.Style, prototype.Unit)
        {
        }

        public FontFamily FontFamily => new FontFamily(Name);

        // Кегль в точках устройства при DPI программы (22.12: FossAi.WinForms.Dpi).
        internal float PixelSize => FossAi.WinForms.Text.FontSystem.PixelSize(this);

        internal float Scale => PixelSize / BasePixels;

        // Высота строки шрифтом TrueType системы (FontSystem).
        public float GetHeight() => FossAi.WinForms.Text.FontSystem.LineHeight(this);

        public float GetHeight(Graphics graphics) => GetHeight();

        public float GetHeight(float dpi) => GetHeight() * dpi / FossAi.WinForms.Dpi.DeviceDpi;

        public IntPtr ToHfont() => IntPtr.Zero;

        public override bool Equals(object obj) => obj is Font other && other.Name == Name && other.Size == Size && other.Style == Style && other.Unit == Unit;

        public override int GetHashCode() => HashCode.Combine(Name, Size, Style, Unit);

        public object Clone() => new Font(Name, Size, Style, Unit);
        public Font(string familyName, float emSize)
            : this(familyName, emSize, FontStyle.Regular, GraphicsUnit.Point)
        {
        }

        public Font(string familyName, float emSize, FontStyle style)
            : this(familyName, emSize, style, GraphicsUnit.Point)
        {
        }

        public Font(string familyName, float emSize, FontStyle style, GraphicsUnit unit)
        {
            if (emSize <= 0 || float.IsInfinity(emSize) || float.IsNaN(emSize))
            {
                throw new ArgumentException("Value of '" + emSize + "' is not valid for 'emSize'. 'emSize' should be greater than 0 and less than or equal to System.Single.MaxValue.", "emSize");
            }
            Name = familyName;
            Size = emSize;
            Style = style;
            Unit = unit;
        }

        public Font(Font prototype, FontStyle newStyle)
            : this(prototype.Name, prototype.Size, newStyle, prototype.Unit)
        {
        }

        public string Name { get; }

        public float Size { get; }

        public float SizeInPoints => PixelSize * 72f / 96f;

        public FontStyle Style { get; }

        public GraphicsUnit Unit { get; }

        public bool Bold => (Style & FontStyle.Bold) != 0;

        public bool Italic => (Style & FontStyle.Italic) != 0;

        public bool Underline => (Style & FontStyle.Underline) != 0;

        public bool Strikeout => (Style & FontStyle.Strikeout) != 0;

        public int Height => (int)Math.Ceiling(GetHeight());

        public void Dispose()
        {
        }

        public override string ToString() =>
            "[Font: Name=" + Name + ", Size=" + Size + ", Units=" + (int)Unit + ", GdiCharSet=1, GdiVerticalFont=False]";
    }

}
