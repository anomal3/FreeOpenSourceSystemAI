// Окна WinForms на CoreCLR (22.12): то, что в своей среде отвечал хост /bin/dotnet
// (crates/user-progs/src/bin/dotnet.rs, Host::window_*), - здесь вызовами окна FossAi
// из C#: SYS_WINOPEN / SYS_WINEVENT / SYS_WINCOMMIT / SYS_WINRESIZE / SYS_WINCLOSE через
// Gate (libfossai внутри родного dotnet или libfossai.so моста dotnet-linux, иначе
// ioctl шлюза /dev/fossai-sdk) - тот же нижний слой, что у Avalonia.FossAi.
//
// Строки журнала (поток ошибок) - те же, что у своей среды: «dotnet: window 'X'
// opened, WxH», «... closed after N frame(s)», - сценарии стенда одинаковы для обеих.
//
// Без стола (Windows, проверка на машине разработчика) и с FOSSAI_WINFORMS_HEADLESS=<каталог>
// окна живут в памяти: каждый кадр - <каталог>/<номер>-<заголовок>.png, ввод - из
// FOSSAI_WINFORMS_SCRIPT («wait 300; click 76 72; key a; shot имя; close»).

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Avalonia.FossAi.Interop;
using FossAi.WinForms;
using FossAi.WinForms.Text;

namespace System.Windows.Forms
{
    internal static unsafe partial class FreeOsWindow
    {
        private const long ErrAgain = -17;
        private const int OpenWaitMs = 30_000;

        private sealed class Slot
        {
            public long Id;
            public IntPtr Surface;
            public int Width;      // точки программы
            public int Height;
            public int PixelWidth; // точки экрана
            public int PixelHeight;
            public float Scale;
            public string Title;
            public long Frames;
            public uint[] Memory;  // окно без стола
            public GCHandle Pin;
        }

        private static readonly List<Slot> Slots = new List<Slot>();
        private static bool announced;
        private static bool redLow;

        private static string headlessDir;
        private static bool headlessChecked;
        private static Queue<string> script;
        private static long scriptWaitUntil;

        private static bool Headless
        {
            get
            {
                if (!headlessChecked)
                {
                    headlessChecked = true;
                    string dir = Environment.GetEnvironmentVariable("FOSSAI_WINFORMS_HEADLESS");
                    if (!string.IsNullOrEmpty(dir) || !Gate.HasWindows)
                    {
                        headlessDir = string.IsNullOrEmpty(dir) ? null : dir;
                        if (headlessDir != null)
                        {
                            Directory.CreateDirectory(headlessDir);
                        }
                        script = new Queue<string>();
                        foreach (string step in (Environment.GetEnvironmentVariable("FOSSAI_WINFORMS_SCRIPT") ?? string.Empty).Split(';'))
                        {
                            if (step.Trim().Length > 0)
                            {
                                script.Enqueue(step.Trim());
                            }
                        }
                    }
                }
                return script != null;
            }
        }

        internal static void Log(string text)
        {
            try
            {
                Console.Error.WriteLine("dotnet: " + text);
                Console.Error.Flush();
            }
            catch (IOException)
            {
            }
        }

        private static void Announce()
        {
            if (announced)
            {
                return;
            }
            announced = true;
            string host = Environment.ProcessPath ?? "?";
            string runtime = Headless ? "headless" : Gate.Route;
            Log($"WinForms on CoreCLR {Environment.Version} ({host}), windows: {runtime}, scale {Dpi.DesktopScale * 100:0} %, "
                + $"{(Dpi.Aware ? "dpi-aware " + Dpi.DeviceDpi + " dpi" : "dpi-unaware, drawn x" + Dpi.RenderScale.ToString("0.##", Globalization.CultureInfo.InvariantCulture))}");
            if (!Headless)
            {
                redLow = Gate.Desktop().PixelFormat == Abi.PIXEL_RGB;
            }
        }

        private static Slot Get(int window) => window >= 0 && window < Slots.Count ? Slots[window] : null;

        private static byte[] TitleBytes(string title)
        {
            byte[] bytes = Encoding.UTF8.GetBytes(title.Replace('\n', ' '));
            if (bytes.Length <= Abi.MAX_TITLE)
            {
                return bytes;
            }
            int length = Abi.MAX_TITLE;
            while (length > 0 && (bytes[length] & 0xC0) == 0x80)
            {
                length--;
            }
            return bytes.AsSpan(0, length).ToArray();
        }

        private static string ProgramName()
        {
            string name = Reflection.Assembly.GetEntryAssembly()?.GetName().Name;
            return string.IsNullOrEmpty(name) ? "dotnet" : name;
        }

        internal static int Open(string title, int width, int height)
        {
            Announce();
            if (string.IsNullOrEmpty(title))
            {
                title = ProgramName();
            }
            width = Math.Max(width, 1);
            height = Math.Max(height, 1);
            float scale = Dpi.RenderScale;
            int pw = Math.Max(1, (int)Math.Ceiling(width * scale));
            int ph = Math.Max(1, (int)Math.Ceiling(height * scale));
            var slot = new Slot { Width = width, Height = height, PixelWidth = pw, PixelHeight = ph, Scale = scale, Title = title };
            if (Headless)
            {
                slot.Memory = new uint[pw * ph];
                slot.Pin = GCHandle.Alloc(slot.Memory, GCHandleType.Pinned);
                slot.Surface = slot.Pin.AddrOfPinnedObject();
                slot.Id = Slots.Count + 1;
            }
            else
            {
                byte[] bytes = TitleBytes(title);
                long deadline = Environment.TickCount64 + OpenWaitMs;
                while (true)
                {
                    var spec = new WindowSpec { TitleLen = (ulong)bytes.Length, Width = (uint)pw, Height = (uint)ph };
                    long answer;
                    fixed (byte* p = bytes)
                    {
                        spec.Title = (ulong)p;
                        answer = Gate.Call(Abi.SYS_WINOPEN, (long)&spec, 0, 0);
                    }
                    if (answer >= 0 && spec.Id > 0)
                    {
                        slot.Id = spec.Id;
                        slot.Surface = new IntPtr((long)spec.Surface);
                        break;
                    }
                    if (answer != ErrAgain || Environment.TickCount64 >= deadline)
                    {
                        Log($"window '{title}' was refused (code {answer})");
                        return -1;
                    }
                    Thread.Sleep(30);
                }
            }
            Slots.Add(slot);
            string scaled = scale != 1f ? $" (drawn {pw}x{ph})" : string.Empty;
            Log($"window '{title}' opened, {width}x{height}{scaled}");
            return Slots.Count - 1;
        }

        internal static bool Pixels(int window, out uint* pixels, out int width, out int height, out bool rgb, out float scale)
        {
            Slot slot = Get(window);
            if (slot == null || slot.Surface == IntPtr.Zero)
            {
                pixels = null;
                width = height = 0;
                rgb = false;
                scale = 1;
                return false;
            }
            pixels = (uint*)slot.Surface;
            width = slot.PixelWidth;
            height = slot.PixelHeight;
            rgb = redLow;
            scale = slot.Scale;
            return true;
        }

        // Сплошной прямоугольник в точках программы (окно формы без Graphics).
        internal static void Fill(int window, int x, int y, int width, int height, int argb)
        {
            int index = window;
            System.Drawing.GdiNative.FillRect(new[] { index, 0, 0, x, y, width, height, 0 }, null, x, y, width, height, argb | unchecked((int)0xFF000000));
        }

        // Строка шрифтом форм по умолчанию, с отсечением.
        internal static void Text(int window, int x, int y, string text, int argb, int clipX, int clipY, int clipWidth, int clipHeight)
        {
            var target = new[] { window, 0, 0, clipX, clipY, clipWidth, clipHeight, 0 };
            System.Drawing.GdiNative.DrawText(target, null, null, null, null, text, FontSystem.DefaultFont, x, y, new System.Drawing.Drawing2D.Matrix(),
                null, null, null);
        }

        // Мерки шрифта форм по умолчанию (Segoe UI 9 pt -> Inter) в точках программы.
        internal static int TextWidth(string text) => (int)Math.Ceiling(FontSystem.Measure(FontSystem.DefaultFont, text));

        internal static int TextHeight() => (int)Math.Ceiling(FontSystem.LineHeight(FontSystem.DefaultFont));

        internal static void Present(int window)
        {
            Slot slot = Get(window);
            if (slot == null)
            {
                return;
            }
            if (slot.Memory != null)
            {
                slot.Frames++;
                if (headlessDir != null)
                {
                    Png.Save(Path.Combine(headlessDir, $"{window}-{Safe(slot.Title)}.png"), slot.Memory, slot.PixelWidth, slot.PixelHeight);
                }
                return;
            }
            if (Gate.Call(Abi.SYS_WINCOMMIT, slot.Id, 0, 0) >= 0)
            {
                slot.Frames++;
            }
        }

        private static string Safe(string title)
        {
            var b = new StringBuilder();
            foreach (char c in title)
            {
                b.Append(char.IsLetterOrDigit(c) ? c : '_');
            }
            return b.ToString();
        }

        // Вид события (Event*): щелчок и движение - точка и кнопки, клавиша - символ
        // в code, модификаторы в x и латинская буква клавиши в y.
        internal static int NextEvent(int window, out int x, out int y, out int code)
        {
            x = y = code = 0;
            Slot slot = Get(window);
            if (slot == null)
            {
                return EventNone;
            }
            if (slot.Memory != null)
            {
                return ScriptEvent(window, slot, out x, out y, out code);
            }
            while (true)
            {
                WinEvent ev;
                if (Gate.Call(Abi.SYS_WINEVENT, slot.Id, (long)&ev, 0) != 1)
                {
                    return EventNone;
                }
                switch (ev.Kind)
                {
                    case Abi.WIN_KEY:
                        x = ev.X;
                        y = ev.Y;
                        code = (int)ev.Code;
                        return EventKey;
                    case Abi.WIN_POINTER:
                        x = Logical(ev.X, slot);
                        y = Logical(ev.Y, slot);
                        code = (int)ev.Code;
                        return EventPointer;
                    case Abi.WIN_MOVE:
                        x = Logical(ev.X, slot);
                        y = Logical(ev.Y, slot);
                        code = (int)ev.Code;
                        return EventMove;
                    case Abi.WIN_LEAVE:
                        return EventLeave;
                    case Abi.WIN_CLOSE:
                        return EventClose;
                    default:
                        // Отпускание, колесо, фокус, размер - своя среда их не разбирала.
                        continue;
                }
            }
        }

        private static int Logical(int value, Slot slot) => slot.Scale == 1f ? value : (int)Math.Floor(value / slot.Scale);

        // Ввод окна без стола: шаги FOSSAI_WINFORMS_SCRIPT по очереди, последнему окну.
        private static int ScriptEvent(int window, Slot slot, out int x, out int y, out int code)
        {
            x = y = code = 0;
            if (window != Slots.Count - 1 || script == null || script.Count == 0 || Environment.TickCount64 < scriptWaitUntil)
            {
                return EventNone;
            }
            string step = script.Dequeue();
            string[] parts = step.Split(' ', 2, StringSplitOptions.RemoveEmptyEntries);
            string arg = parts.Length > 1 ? parts[1] : string.Empty;
            switch (parts[0])
            {
                case "wait":
                    scriptWaitUntil = Environment.TickCount64 + (int.TryParse(arg, out int ms) ? ms : 100);
                    return EventNone;
                case "click":
                {
                    string[] xy = arg.Split(' ');
                    x = int.Parse(xy[0]);
                    y = int.Parse(xy[1]);
                    code = 1;
                    Log($"script: click {x},{y} in '{slot.Title}'");
                    return EventPointer;
                }
                case "move":
                {
                    string[] xy = arg.Split(' ');
                    x = int.Parse(xy[0]);
                    y = int.Parse(xy[1]);
                    return EventMove;
                }
                case "key":
                    code = arg == "enter" ? '\n' : arg == "tab" ? '\t' : arg == "esc" ? 27 : arg == "back" ? 8 : arg.Length > 0 ? arg[0] : ' ';
                    y = code < 128 ? char.ToLowerInvariant((char)code) : 0;
                    return EventKey;
                case "type":
                    // Буквы по одной - в начало очереди.
                    var rest = new Queue<string>();
                    foreach (char c in arg)
                    {
                        rest.Enqueue("key " + c);
                    }
                    while (script.Count > 0)
                    {
                        rest.Enqueue(script.Dequeue());
                    }
                    script = rest;
                    return EventNone;
                case "shot":
                    if (headlessDir != null)
                    {
                        Png.Save(Path.Combine(headlessDir, Safe(arg) + ".png"), slot.Memory, slot.PixelWidth, slot.PixelHeight);
                        Log($"script: shot {arg}");
                    }
                    return EventNone;
                case "close":
                    return EventClose;
                default:
                    Log($"script: unknown step '{step}'");
                    return EventNone;
            }
        }

        internal static void Close(int window)
        {
            Slot slot = Get(window);
            if (slot == null)
            {
                return;
            }
            if (slot.Memory != null)
            {
                if (slot.Pin.IsAllocated)
                {
                    slot.Pin.Free();
                }
            }
            else if (slot.Id > 0)
            {
                Gate.Call(Abi.SYS_WINCLOSE, slot.Id);
            }
            Log($"window '{slot.Title}' closed after {slot.Frames} frame(s)");
            slot.Surface = IntPtr.Zero;
            slot.Id = 0;
            Slots[window] = null;
        }

        // Новый размер содержимого: форма выросла из кода. false - окно прежнее.
        internal static bool Resize(int window, int width, int height)
        {
            Slot slot = Get(window);
            if (slot == null)
            {
                return false;
            }
            if (slot.Width == width && slot.Height == height)
            {
                return true;
            }
            int pw = Math.Max(1, (int)Math.Ceiling(width * slot.Scale));
            int ph = Math.Max(1, (int)Math.Ceiling(height * slot.Scale));
            if (slot.Memory != null)
            {
                slot.Pin.Free();
                slot.Memory = new uint[pw * ph];
                slot.Pin = GCHandle.Alloc(slot.Memory, GCHandleType.Pinned);
                slot.Surface = slot.Pin.AddrOfPinnedObject();
            }
            else
            {
                long answer = Gate.Call(Abi.SYS_WINRESIZE, slot.Id, Abi.Pack(pw, ph), 0);
                if (answer <= 0)
                {
                    Log($"window '{slot.Title}' kept its size, the resize was refused (code {answer})");
                    return false;
                }
                slot.Surface = new IntPtr(answer);
            }
            slot.Width = width;
            slot.Height = height;
            slot.PixelWidth = pw;
            slot.PixelHeight = ph;
            Log($"window '{slot.Title}' resized to {width}x{height}");
            return true;
        }

        // Номер окна у стола (владелец окна выбора файла); 0 - нет.
        internal static long DesktopId(int window) => Get(window)?.Id ?? 0;
    }
}
