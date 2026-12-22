// Системные цвета WinForms FossAi (22.12). SystemColors настоящей BCL вне Windows
// берёт старую тему Unix (Control - бежевый 0xECE9D8); программа, нарисованная под
// Windows, должна выглядеть как дома - поэтому при рисовании системный цвет
// (Color.IsSystemColor) заменяется значением темы Windows 10/11 по умолчанию, как у
// своей среды. Обычные цвета - как есть.

using System.Drawing;

namespace FossAi.WinForms
{
    internal static class SystemColorTable
    {
        public static int Argb(Color color)
        {
            if (!color.IsSystemColor)
            {
                return color.ToArgb();
            }
            uint value = color.ToKnownColor() switch
            {
                KnownColor.ActiveBorder => 0xFFB4B4B4,
                KnownColor.ActiveCaption => 0xFF99B4D1,
                KnownColor.ActiveCaptionText => 0xFF000000,
                KnownColor.AppWorkspace => 0xFFABABAB,
                KnownColor.ButtonFace => 0xFFF0F0F0,
                KnownColor.ButtonHighlight => 0xFFFFFFFF,
                KnownColor.ButtonShadow => 0xFFA0A0A0,
                KnownColor.Control => 0xFFF0F0F0,
                KnownColor.ControlDark => 0xFFA0A0A0,
                KnownColor.ControlDarkDark => 0xFF696969,
                KnownColor.ControlLight => 0xFFE3E3E3,
                KnownColor.ControlLightLight => 0xFFFFFFFF,
                KnownColor.ControlText => 0xFF000000,
                KnownColor.Desktop => 0xFF000000,
                KnownColor.GradientActiveCaption => 0xFFB9D1EA,
                KnownColor.GradientInactiveCaption => 0xFFD7E4F2,
                KnownColor.GrayText => 0xFF6D6D6D,
                KnownColor.Highlight => 0xFF0078D7,
                KnownColor.HighlightText => 0xFFFFFFFF,
                KnownColor.HotTrack => 0xFF0066CC,
                KnownColor.InactiveBorder => 0xFFF4F7FC,
                KnownColor.InactiveCaption => 0xFFBFCDDB,
                KnownColor.InactiveCaptionText => 0xFF000000,
                KnownColor.Info => 0xFFFFFFE1,
                KnownColor.InfoText => 0xFF000000,
                KnownColor.Menu => 0xFFF0F0F0,
                KnownColor.MenuBar => 0xFFF0F0F0,
                KnownColor.MenuHighlight => 0xFF3399FF,
                KnownColor.MenuText => 0xFF000000,
                KnownColor.ScrollBar => 0xFFC8C8C8,
                KnownColor.Window => 0xFFFFFFFF,
                KnownColor.WindowFrame => 0xFF646464,
                KnownColor.WindowText => 0xFF000000,
                _ => (uint)color.ToArgb(),
            };
            return unchecked((int)value);
        }
    }
}
