// The FossAi window contract (crates/user-abi/src/lib.rs): numbers and structures the backend
// uses. They are promises of the kernel - a number never changes its meaning.
using System.Runtime.InteropServices;

namespace Avalonia.FossAi.Interop
{
    internal static class Abi
    {
        public const int SYS_WINOPEN = 53;
        public const int SYS_WINCOMMIT = 54;
        public const int SYS_WINEVENT = 55;
        public const int SYS_WINCLOSE = 56;
        public const int SYS_SYSINFO = 57;
        public const int SYS_WINRESIZE = 62;
        public const int SYS_WINSTYLE = 74;
        public const int SYS_WINTITLE = 75;
        public const int SYS_WINOWNER = 76;
        public const int SYS_WINPOPUP = 77;
        public const int SYS_WINPLACE = 78;
        public const int SYS_CLIPBOARD = 85;
        public const int SYS_WINCURSOR = 89;
        public const int SYS_WINLIMITS = 96;

        public const int MAX_TITLE = 64;
        public const int MAX_WINDOWS = 8;

        // WinEvent.kind
        public const uint WIN_KEY = 1;
        public const uint WIN_POINTER = 2;
        public const uint WIN_CLOSE = 3;
        public const uint WIN_MOVE = 4;
        public const uint WIN_LEAVE = 5;
        public const uint WIN_RELEASE = 6;
        public const uint WIN_RESIZE = 7;
        public const uint WIN_FOCUS = 8;
        public const uint WIN_KEYUP = 9;
        public const uint WIN_WHEEL = 10;
        public const uint WIN_MODS = 11;

        public const int WIN_MOD_SHIFT = 1;
        public const int WIN_MOD_CTRL = 2;
        public const int WIN_MOD_ALT = 4;

        public const uint WIN_KEY_NAMED = 0x0100_0000;
        public const uint WIN_KEY_LEFT = WIN_KEY_NAMED + 1;
        public const uint WIN_KEY_RIGHT = WIN_KEY_NAMED + 2;
        public const uint WIN_KEY_UP = WIN_KEY_NAMED + 3;
        public const uint WIN_KEY_DOWN = WIN_KEY_NAMED + 4;
        public const uint WIN_KEY_HOME = WIN_KEY_NAMED + 5;
        public const uint WIN_KEY_END = WIN_KEY_NAMED + 6;
        public const uint WIN_KEY_PAGE_UP = WIN_KEY_NAMED + 7;
        public const uint WIN_KEY_PAGE_DOWN = WIN_KEY_NAMED + 8;
        public const uint WIN_KEY_DELETE = WIN_KEY_NAMED + 9;
        public const uint WIN_KEY_MENU = WIN_KEY_NAMED + 10;
        public const uint WIN_KEY_INSERT = WIN_KEY_NAMED + 11;
        public const uint WIN_KEY_F1 = WIN_KEY_NAMED + 12;
        public const uint WIN_KEY_F12 = WIN_KEY_F1 + 11;
        public const uint WIN_KEY_SHIFT = WIN_KEY_NAMED + 24;
        public const uint WIN_KEY_CTRL = WIN_KEY_NAMED + 25;
        public const uint WIN_KEY_ALT = WIN_KEY_NAMED + 26;

        // SYS_WINSTYLE
        public const uint WIN_STYLE_RESIZABLE = 1;
        public const uint WIN_STYLE_DIALOG = 2;
        public const uint WIN_STYLE_FULLSCREEN = 8;
        public const uint WIN_STYLE_MINIMIZE = 128;

        // SYS_WINOWNER
        public const uint WIN_OWNER_MODAL = 1;
        public const uint WIN_OWNER_CENTER = 2;

        // SYS_WINCURSOR
        public const int WIN_CURSOR_ARROW = 0;
        public const int WIN_CURSOR_TEXT = 1;
        public const int WIN_CURSOR_HAND = 2;
        public const int WIN_CURSOR_MOVE = 3;
        public const int WIN_CURSOR_NOT_ALLOWED = 4;
        public const int WIN_CURSOR_RESIZE_EW = 5;
        public const int WIN_CURSOR_RESIZE_NS = 6;
        public const int WIN_CURSOR_HIDDEN = 7;

        // SYS_CLIPBOARD
        public const int CLIP_SET = 1;
        public const int CLIP_GET = 2;
        public const int CLIP_SEQ = 5;
        public const int CLIP_MAX = 4 * 1024 * 1024;

        // SysInfo
        public const uint SYSINFO_DARK = 1;
        public const uint PIXEL_RGB = 1;
        public const uint PIXEL_BGR = 2;
        public const int SYSINFO_SCALE_PCT_SHIFT = 8;
        public const uint SYSINFO_SCALE_PCT_MASK = 0xFFu << SYSINFO_SCALE_PCT_SHIFT;
        public const uint SYSINFO_SCALE_100 = 2;
        public const uint SYSINFO_SCALE_200 = 4;

        public static long Pack(long hi, long lo) => (hi << 32) | (lo & 0xffff_ffffL);

        public static long PackSize(int w, int h) => ((long)System.Math.Clamp(w, 0, 0xFFFF) << 16) | (long)System.Math.Clamp(h, 0, 0xFFFF);
    }

    /// <summary>user_abi::WindowSpec.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct WindowSpec
    {
        public ulong Title;
        public ulong TitleLen;
        public ulong Surface;
        public uint Width;
        public uint Height;
        public long Id;
    }

    /// <summary>user_abi::WinEvent.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct WinEvent
    {
        public uint Kind;
        public uint Code;
        public int X;
        public int Y;
    }

    /// <summary>The part of user_abi::SysInfo the backend reads (offsets of the repr(C) structure).</summary>
    internal readonly struct DesktopInfo
    {
        public readonly uint Flags;
        public readonly uint PixelFormat;
        public readonly int ScreenWidth;
        public readonly int ScreenHeight;

        public DesktopInfo(uint flags, uint pixelFormat, int width, int height)
        {
            Flags = flags;
            PixelFormat = pixelFormat;
            ScreenWidth = width;
            ScreenHeight = height;
        }

        public bool Dark => (Flags & Abi.SYSINFO_DARK) != 0;

        /// <summary>The desktop scale, percent (user_abi::sysinfo_scale_percent).</summary>
        public int ScalePercent
        {
            get
            {
                var pct = (int)((Flags & Abi.SYSINFO_SCALE_PCT_MASK) >> Abi.SYSINFO_SCALE_PCT_SHIFT);
                if (pct != 0)
                {
                    return pct;
                }
                if ((Flags & Abi.SYSINFO_SCALE_200) != 0)
                {
                    return 200;
                }
                if ((Flags & Abi.SYSINFO_SCALE_100) != 0)
                {
                    return 100;
                }
                // "By the screen" (mini_ui::theme::geometry_scale): 4K and wider - 200 %.
                return ScreenWidth >= 3840 ? 200 : 100;
            }
        }
    }
}
