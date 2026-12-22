// Small services of the platform: cursors, clipboard, screens, theme, icons.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using Avalonia.FossAi.Interop;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Media;
using Avalonia.Platform;

namespace Avalonia.FossAi
{
    /// <summary>A pointer shape of the desktop (SYS_WINCURSOR).</summary>
    internal sealed class FossAiCursor : ICursorImpl
    {
        public FossAiCursor(int shape) => Shape = shape;

        public int Shape { get; }

        public void Dispose()
        {
        }
    }

    internal sealed class FossAiCursorFactory : ICursorFactory
    {
        public ICursorImpl GetCursor(StandardCursorType cursorType) => new FossAiCursor(cursorType switch
        {
            StandardCursorType.Ibeam => Abi.WIN_CURSOR_TEXT,
            StandardCursorType.Hand => Abi.WIN_CURSOR_HAND,
            StandardCursorType.SizeAll or StandardCursorType.DragMove => Abi.WIN_CURSOR_MOVE,
            StandardCursorType.No => Abi.WIN_CURSOR_NOT_ALLOWED,
            StandardCursorType.SizeWestEast or StandardCursorType.LeftSide or StandardCursorType.RightSide => Abi.WIN_CURSOR_RESIZE_EW,
            StandardCursorType.SizeNorthSouth or StandardCursorType.TopSide or StandardCursorType.BottomSide => Abi.WIN_CURSOR_RESIZE_NS,
            StandardCursorType.None => Abi.WIN_CURSOR_HIDDEN,
            _ => Abi.WIN_CURSOR_ARROW,
        });

        // Own pictures: the arrow (WIN_CURSOR_IMAGE is for later).
        public ICursorImpl CreateCursor(IBitmapImpl cursor, PixelPoint hotSpot) => new FossAiCursor(Abi.WIN_CURSOR_ARROW);
    }

    /// <summary>The desktop clipboard (SYS_CLIPBOARD), text.</summary>
    internal sealed class FossAiClipboard : IClipboardImpl
    {
        public Task<IAsyncDataTransfer?> TryGetDataAsync()
        {
            var text = GetText();
            if (string.IsNullOrEmpty(text))
            {
                return Task.FromResult<IAsyncDataTransfer?>(null);
            }
            var data = new DataTransfer();
            data.Add(DataTransferItem.CreateText(text));
            return Task.FromResult<IAsyncDataTransfer?>(data);
        }

        public async Task SetDataAsync(IAsyncDataTransfer dataTransfer)
        {
            var text = await dataTransfer.TryGetTextAsync();
            SetText(text ?? string.Empty);
        }

        public Task ClearAsync()
        {
            SetText(string.Empty);
            return Task.CompletedTask;
        }

        internal static unsafe string? GetText()
        {
            var size = 4096;
            while (true)
            {
                var buffer = new byte[size];
                long total;
                fixed (byte* p = buffer)
                {
                    total = Gate.Call(Abi.SYS_CLIPBOARD, Abi.CLIP_GET, (long)p, size);
                }
                if (total < 0)
                {
                    return null;
                }
                if (total <= size)
                {
                    return Encoding.UTF8.GetString(buffer, 0, (int)total);
                }
                if (total > Abi.CLIP_MAX)
                {
                    return null;
                }
                size = (int)total;
            }
        }

        internal static unsafe void SetText(string text)
        {
            var bytes = Encoding.UTF8.GetBytes(text);
            if (bytes.Length > Abi.CLIP_MAX)
            {
                return;
            }
            fixed (byte* p = bytes)
            {
                Gate.Call(Abi.SYS_CLIPBOARD, Abi.CLIP_SET, (long)p, bytes.Length);
            }
        }
    }

    /// <summary>One screen: the desktop's primary monitor (SysInfo).</summary>
    internal sealed class FossAiScreens : IScreenImpl
    {
        private readonly FossAiPlatform _platform;
        private PlatformScreen? _screen;

        public FossAiScreens(FossAiPlatform platform) => _platform = platform;

        private Screen Primary
        {
            get
            {
                if (_screen == null)
                {
                    var desktop = _platform.Desktop;
                    var bounds = new PixelRect(0, 0, Math.Max(1, desktop.ScreenWidth), Math.Max(1, desktop.ScreenHeight));
                    _screen = new FossAiScreen(bounds, _platform.Scaling);
                }
                return _screen;
            }
        }

        public int ScreenCount => 1;
        public IReadOnlyList<Screen> AllScreens => new[] { Primary };
        public Action? Changed { get; set; }

        public Screen? ScreenFromWindow(IWindowBaseImpl window) => Primary;

        public Screen? ScreenFromTopLevel(ITopLevelImpl topLevel) => Primary;

        public Screen? ScreenFromPoint(PixelPoint point) => Primary;

        public Screen? ScreenFromRect(PixelRect rect) => Primary;

        public Task<bool> RequestScreenDetails() => Task.FromResult(true);

        private sealed class FossAiScreen : PlatformScreen
        {
            public FossAiScreen(PixelRect bounds, double scaling) : base(new PlatformHandle(IntPtr.Zero, "FossAiScreen"))
            {
                Bounds = bounds;
                // The taskbar takes the bottom of the screen.
                WorkingArea = new PixelRect(bounds.X, bounds.Y, bounds.Width, Math.Max(1, bounds.Height - (int)(48 * scaling)));
                Scaling = scaling;
                IsPrimary = true;
                DisplayName = "FossAi";
            }
        }
    }

    /// <summary>Theme of the desktop: light or dark ("Параметры" -> Персонализация), followed live.</summary>
    internal sealed class FossAiSettings : DefaultPlatformSettings
    {
        private readonly FossAiPlatform _platform;
        private bool _dark;

        public FossAiSettings(FossAiPlatform platform)
        {
            _platform = platform;
            _dark = platform.Desktop.Dark;
        }

        public override PlatformColorValues GetColorValues() => new()
        {
            ThemeVariant = _dark ? PlatformThemeVariant.Dark : PlatformThemeVariant.Light,
            ContrastPreference = ColorContrastPreference.NoPreference,
            // The accent of the FossAi desktop (mini_ui::theme, blue).
            AccentColor1 = Color.FromRgb(0x00, 0x67, 0xC0),
        };

        /// <summary>Asks the desktop again (every few seconds from the loop).</summary>
        public void Refresh()
        {
            var dark = _platform.ReadDesktop().Dark;
            if (dark != _dark)
            {
                _dark = dark;
                OnColorValuesChanged(GetColorValues());
            }
        }
    }

    internal sealed class FossAiIconLoader : IPlatformIconLoader
    {
        private sealed class Icon : IWindowIconImpl
        {
            public void Save(System.IO.Stream outputStream)
            {
            }
        }

        public IWindowIconImpl LoadIcon(string fileName) => new Icon();

        public IWindowIconImpl LoadIcon(System.IO.Stream stream) => new Icon();

        public IWindowIconImpl LoadIcon(IBitmapImpl bitmap) => new Icon();
    }
}
