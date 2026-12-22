// Масштаб стола FossAi и WinForms (22.12).
//
// Масштаб - из «Параметров» стола (SysInfo, scale percent), один на процесс:
// снимается при первом окне. Как WinForms на Windows, решает режим процесса
// (Application.SetHighDpiMode, его зовёт ApplicationConfiguration.Initialize шаблона):
//
// * SystemAware / PerMonitor / PerMonitorV2 - программа знает о масштабе:
//   DeviceDpi = 96 x масштаб, шрифты в пунктах растут вместе с ним (точки = пункты x
//   DeviceDpi / 72), формы с AutoScaleMode.Dpi или Font увеличивают при показе
//   места и размеры элементов (Form.PerformAutoScale). AutoScaleMode.None - как на
//   Windows: размеры в точках из кода, текст крупнее.
// * DpiUnaware / DpiUnawareGdiScaled (и без вызова - так по умолчанию у WinForms):
//   программа живёт в 96 dpi, а стол показывает её увеличенной - окно больше в
//   «масштаб» раз, вся графика (фигуры, текст TrueType, картинки) растеризуется сразу
//   в точках экрана, поэтому чётко, а не растянутой картинкой, как у Windows.
//
// FOSSAI_WINFORMS_SCALE=1.5 - масштаб для проверки (на Windows без стола).

using System;
using System.Globalization;
using System.Windows.Forms;
using Avalonia.FossAi.Interop;

namespace FossAi.WinForms
{
    internal static class Dpi
    {
        private static float scale;

        // Масштаб стола: 1, 1.25, 1.5, 2...
        public static float DesktopScale
        {
            get
            {
                if (scale > 0)
                {
                    return scale;
                }
                float s = 1;
                string forced = Environment.GetEnvironmentVariable("FOSSAI_WINFORMS_SCALE");
                if (!string.IsNullOrEmpty(forced) && float.TryParse(forced, NumberStyles.Float, CultureInfo.InvariantCulture, out float f) && f >= 0.5f && f <= 4)
                {
                    s = f;
                }
                else if (Gate.HasWindows)
                {
                    s = Math.Clamp(Gate.Desktop().ScalePercent, 50, 400) / 100f;
                }
                scale = s;
                return s;
            }
        }

        public static bool Aware
        {
            get
            {
                // FOSSAI_WINFORMS_DPI=unaware|aware - режим вместо выбранного программой.
                string forced = Environment.GetEnvironmentVariable("FOSSAI_WINFORMS_DPI");
                if (forced == "unaware" || forced == "aware")
                {
                    return forced == "aware";
                }
                HighDpiMode mode = Application.HighDpiMode;
                return mode == HighDpiMode.SystemAware || mode == HighDpiMode.PerMonitor || mode == HighDpiMode.PerMonitorV2;
            }
        }

        // DPI, которое видит программа (Control.DeviceDpi, Graphics.DpiX).
        public static int DeviceDpi => Aware ? (int)Math.Round(96 * DesktopScale) : 96;

        // Во сколько раз шрифты и мерки текста крупнее 96 dpi.
        public static float TextScale => DeviceDpi / 96f;

        // Во сколько раз окно на экране больше координат программы.
        public static float RenderScale => Aware ? 1f : DesktopScale;
    }
}
