// Keys of FossAi windows -> Avalonia keys.
//
// The desktop sends a key as the character it makes in the current layout (code), the Latin
// letter of the key in the US layout (y) and the modifier mask (x) - user_abi::WinEvent. The
// layout is the desktop's: Russian letters come as Russian characters (text input), and
// shortcuts are named by the US letter (Ctrl+C in any layout is Key.C with Control).
using System.Text;
using Avalonia.FossAi.Interop;
using Avalonia.Input;

namespace Avalonia.FossAi
{
    internal static class FossAiKeys
    {
        public static RawInputModifiers Modifiers(int mask)
        {
            var mods = RawInputModifiers.None;
            if ((mask & Abi.WIN_MOD_SHIFT) != 0)
            {
                mods |= RawInputModifiers.Shift;
            }
            if ((mask & Abi.WIN_MOD_CTRL) != 0)
            {
                mods |= RawInputModifiers.Control;
            }
            if ((mask & Abi.WIN_MOD_ALT) != 0)
            {
                mods |= RawInputModifiers.Alt;
            }
            return mods;
        }

        /// <summary>The text a key types, or null (named keys, control characters, shortcuts).</summary>
        public static string? Text(uint code, RawInputModifiers mods)
        {
            if (code >= Abi.WIN_KEY_NAMED || code < 0x20 || code == 0x7F || code > 0x10FFFF)
            {
                return null;
            }
            if ((mods & (RawInputModifiers.Control | RawInputModifiers.Alt)) != 0)
            {
                // Ctrl+key and Alt+key are shortcuts; AltGr characters come without Ctrl.
                return null;
            }
            return char.ConvertFromUtf32((int)code);
        }

        public static Key Key(uint code, int latin, out PhysicalKey physical)
        {
            physical = PhysicalKey.None;
            if (code >= Abi.WIN_KEY_NAMED)
            {
                var named = Named(code);
                physical = NamedPhysical(code);
                return named;
            }
            switch (code)
            {
                case 0x08:
                    physical = PhysicalKey.Backspace;
                    return Input.Key.Back;
                case 0x09:
                    physical = PhysicalKey.Tab;
                    return Input.Key.Tab;
                case 0x0A:
                case 0x0D:
                    physical = PhysicalKey.Enter;
                    return Input.Key.Enter;
                case 0x1B:
                    physical = PhysicalKey.Escape;
                    return Input.Key.Escape;
                case 0x20:
                    physical = PhysicalKey.Space;
                    return Input.Key.Space;
                case 0x7F:
                    physical = PhysicalKey.Delete;
                    return Input.Key.Delete;
            }
            var c = latin > 0 && latin < 0x80 ? char.ToLowerInvariant((char)latin) : (code < 0x80 ? char.ToLowerInvariant((char)code) : '\0');
            if (c >= 'a' && c <= 'z')
            {
                physical = PhysicalKey.A + (c - 'a');
                return Input.Key.A + (c - 'a');
            }
            if (c >= '0' && c <= '9')
            {
                physical = c == '0' ? PhysicalKey.Digit0 : PhysicalKey.Digit1 + (c - '1');
                return Input.Key.D0 + (c - '0');
            }
            switch (c)
            {
                case '-': physical = PhysicalKey.Minus; return Input.Key.OemMinus;
                case '=': physical = PhysicalKey.Equal; return Input.Key.OemPlus;
                case '[': physical = PhysicalKey.BracketLeft; return Input.Key.OemOpenBrackets;
                case ']': physical = PhysicalKey.BracketRight; return Input.Key.OemCloseBrackets;
                case ';': physical = PhysicalKey.Semicolon; return Input.Key.OemSemicolon;
                case '\'': physical = PhysicalKey.Quote; return Input.Key.OemQuotes;
                case ',': physical = PhysicalKey.Comma; return Input.Key.OemComma;
                case '.': physical = PhysicalKey.Period; return Input.Key.OemPeriod;
                case '/': physical = PhysicalKey.Slash; return Input.Key.OemQuestion;
                case '\\': physical = PhysicalKey.Backslash; return Input.Key.OemPipe;
                case '`': physical = PhysicalKey.Backquote; return Input.Key.OemTilde;
            }
            return Input.Key.None;
        }

        private static Key Named(uint code)
        {
            if (code >= Abi.WIN_KEY_F1 && code <= Abi.WIN_KEY_F12)
            {
                return Input.Key.F1 + (int)(code - Abi.WIN_KEY_F1);
            }
            return code switch
            {
                Abi.WIN_KEY_LEFT => Input.Key.Left,
                Abi.WIN_KEY_RIGHT => Input.Key.Right,
                Abi.WIN_KEY_UP => Input.Key.Up,
                Abi.WIN_KEY_DOWN => Input.Key.Down,
                Abi.WIN_KEY_HOME => Input.Key.Home,
                Abi.WIN_KEY_END => Input.Key.End,
                Abi.WIN_KEY_PAGE_UP => Input.Key.PageUp,
                Abi.WIN_KEY_PAGE_DOWN => Input.Key.PageDown,
                Abi.WIN_KEY_DELETE => Input.Key.Delete,
                Abi.WIN_KEY_MENU => Input.Key.Apps,
                Abi.WIN_KEY_INSERT => Input.Key.Insert,
                Abi.WIN_KEY_SHIFT => Input.Key.LeftShift,
                Abi.WIN_KEY_CTRL => Input.Key.LeftCtrl,
                Abi.WIN_KEY_ALT => Input.Key.LeftAlt,
                _ => Input.Key.None,
            };
        }

        private static PhysicalKey NamedPhysical(uint code)
        {
            if (code >= Abi.WIN_KEY_F1 && code <= Abi.WIN_KEY_F12)
            {
                return PhysicalKey.F1 + (int)(code - Abi.WIN_KEY_F1);
            }
            return code switch
            {
                Abi.WIN_KEY_LEFT => PhysicalKey.ArrowLeft,
                Abi.WIN_KEY_RIGHT => PhysicalKey.ArrowRight,
                Abi.WIN_KEY_UP => PhysicalKey.ArrowUp,
                Abi.WIN_KEY_DOWN => PhysicalKey.ArrowDown,
                Abi.WIN_KEY_HOME => PhysicalKey.Home,
                Abi.WIN_KEY_END => PhysicalKey.End,
                Abi.WIN_KEY_PAGE_UP => PhysicalKey.PageUp,
                Abi.WIN_KEY_PAGE_DOWN => PhysicalKey.PageDown,
                Abi.WIN_KEY_DELETE => PhysicalKey.Delete,
                Abi.WIN_KEY_MENU => PhysicalKey.ContextMenu,
                Abi.WIN_KEY_INSERT => PhysicalKey.Insert,
                Abi.WIN_KEY_SHIFT => PhysicalKey.ShiftLeft,
                Abi.WIN_KEY_CTRL => PhysicalKey.ControlLeft,
                Abi.WIN_KEY_ALT => PhysicalKey.AltLeft,
                _ => PhysicalKey.None,
            };
        }
    }
}
