// A window of an Avalonia program on the FossAi desktop: one FossAi window (SYS_WINOPEN) whose
// surface - pages of the program, owned by the compositor - is the framebuffer Avalonia.Skia
// draws into. A finished frame goes to the screen with SYS_WINCOMMIT; nothing is copied.
//
// Avalonia's units are layout points; the surface is in pixels of the desktop scale
// ("Параметры" -> scale, SysInfo), so a 400x300 window at 150 % has a 600x450 surface.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using Avalonia.Controls;
using Avalonia.Controls.Platform.Surfaces;
using Avalonia.FossAi.Interop;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Input.Raw;
using Avalonia.Platform;
using Avalonia.Platform.Storage;
using Avalonia.Rendering.Composition;

namespace Avalonia.FossAi
{
    internal sealed unsafe class FossAiWindow : IWindowImpl, IFramebufferPlatformSurface
    {
        private static readonly List<FossAiWindow> Windows = new();
        private static long _order;

        private readonly FossAiPlatform _platform;
        private readonly MouseDevice _mouse;
        private readonly IKeyboardDevice _keyboard;
        private IInputRoot? _root;
        private long _id;
        private IntPtr _surface;
        private int _pixelWidth;
        private int _pixelHeight;
        private IntPtr _scratch;
        private int _scratchBytes;
        private string _title = "Avalonia";
        private bool _resizable = true;
        private bool _enabled = true;
        private bool _closed;
        private bool _dialog;
        private FossAiWindow? _parent;
        private Size _minSize;
        private Size _maxSize = new(double.PositiveInfinity, double.PositiveInfinity);
        private WindowState _state = WindowState.Normal;
        private int _cursor = Abi.WIN_CURSOR_ARROW;
        private RawInputModifiers _keys;
        private RawInputModifiers _buttons;
        private Point _pointer;
        private long _zOrder;

        public FossAiWindow(FossAiPlatform platform)
        {
            _platform = platform;
            _mouse = new MouseDevice(new Avalonia.Input.Pointer(Avalonia.Input.Pointer.GetNextFreeId(), PointerType.Mouse, true));
            _keyboard = AvaloniaLocator.Current.GetRequiredService<IKeyboardDevice>();
            RenderScaling = platform.Scaling;
            ClientSize = new Size(800, 600);
            Surfaces = new object[] { this };
        }

        // ---- the loop of the UI thread --------------------------------------------------------

        /// <summary>Reads the events of every open window; true - there were some.</summary>
        internal static bool PumpAll()
        {
            var any = false;
            // A handler may open or close windows: walk a copy.
            foreach (var window in Windows.ToArray())
            {
                any |= window.Pump();
            }
            return any;
        }

        internal static bool AnyOpen => Windows.Count > 0;

        private bool Pump()
        {
            if (_id == 0)
            {
                return false;
            }
            var any = false;
            WinEvent ev;
            for (var n = 0; n < 256 && _id != 0; n++)
            {
                if (Gate.Call(Abi.SYS_WINEVENT, _id, (long)&ev) != 1)
                {
                    break;
                }
                any = true;
                OnEvent(ev);
            }
            return any;
        }

        // ---- ITopLevelImpl --------------------------------------------------------------------

        public Size ClientSize { get; private set; }
        public Size? FrameSize => null;
        public double RenderScaling { get; private set; }
        public double DesktopScaling => RenderScaling;
        public IEnumerable<object> Surfaces { get; }
        public Action<RawInputEventArgs>? Input { get; set; }
        public Action<Rect>? Paint { get; set; }
        public Action<Size, WindowResizeReason>? Resized { get; set; }
        public Action<double>? ScalingChanged { get; set; }
        public Action<WindowTransparencyLevel>? TransparencyLevelChanged { get; set; }
        public Compositor Compositor => _platform.Compositor;
        public Action? Closed { get; set; }
        public Action? LostFocus { get; set; }
        public WindowTransparencyLevel TransparencyLevel => WindowTransparencyLevel.None;
        public AcrylicPlatformCompensationLevels AcrylicCompensationLevels => new(1, 1, 1);
        public IPlatformHandle Handle => new PlatformHandle(new IntPtr(_id), "FossAiWindow");

        public void SetInputRoot(IInputRoot inputRoot) => _root = inputRoot;

        public Point PointToClient(PixelPoint point) => (point - Position).ToPoint(RenderScaling);

        public PixelPoint PointToScreen(Point point) => PixelPoint.FromPoint(point, RenderScaling) + Position;

        public void SetCursor(ICursorImpl? cursor)
        {
            var shape = (cursor as FossAiCursor)?.Shape ?? Abi.WIN_CURSOR_ARROW;
            if (shape == _cursor)
            {
                return;
            }
            _cursor = shape;
            if (_id != 0)
            {
                Gate.Call(Abi.SYS_WINCURSOR, _id, shape, 0);
            }
        }

        // Menus, lists and tooltips are drawn inside the window (overlay popups).
        public IPopupImpl? CreatePopup() => null;

        public void SetTransparencyLevelHint(IReadOnlyList<WindowTransparencyLevel> transparencyLevels)
        {
        }

        public void SetFrameThemeVariant(PlatformThemeVariant themeVariant)
        {
        }

        public object? TryGetFeature(Type featureType)
        {
            if (featureType == typeof(IClipboard))
            {
                return _platform.Clipboard;
            }
            if (featureType == typeof(IStorageProvider))
            {
                return _platform.StorageProvider(this);
            }
            if (featureType == typeof(IScreenImpl))
            {
                return _platform.Screens;
            }
            return null;
        }

        // ---- IWindowBaseImpl ------------------------------------------------------------------

        public PixelPoint Position { get; private set; }
        public Action<PixelPoint>? PositionChanged { get; set; }
        public Action? Deactivated { get; set; }
        public Action? Activated { get; set; }

        public Size MaxAutoSizeHint
        {
            get
            {
                var desktop = _platform.Desktop;
                return new Size(desktop.ScreenWidth / RenderScaling, (desktop.ScreenHeight - 80) / RenderScaling);
            }
        }

        public void Show(bool activate, bool isDialog)
        {
            _dialog = isDialog;
            if (_id == 0)
            {
                Open();
            }
        }

        public void Hide()
        {
            CloseNative();
        }

        public void Activate()
        {
        }

        public void SetTopmost(bool value)
        {
        }

        // ---- IWindowImpl ----------------------------------------------------------------------

        public WindowState WindowState
        {
            get => _state;
            set
            {
                if (_state == value)
                {
                    return;
                }
                var was = _state;
                _state = value;
                if (_id != 0)
                {
                    var style = Style();
                    if (value == WindowState.Minimized)
                    {
                        style |= Abi.WIN_STYLE_MINIMIZE;
                    }
                    Gate.Call(Abi.SYS_WINSTYLE, _id, style);
                    if (value == WindowState.Minimized)
                    {
                        // The desktop has no "restore" answer; the window is normal when it comes back.
                        _state = was == WindowState.FullScreen ? WindowState.FullScreen : WindowState.Normal;
                    }
                }
                WindowStateChanged?.Invoke(_state);
            }
        }

        public Action<WindowState>? WindowStateChanged { get; set; }
        public Action? GotInputWhenDisabled { get; set; }
        public Func<WindowCloseReason, bool>? Closing { get; set; }
        public bool IsClientAreaExtendedToDecorations => false;
        public Action<bool>? ExtendClientAreaToDecorationsChanged { get; set; }
        public bool NeedsManagedDecorations => false;
        public Thickness ExtendedMargins => default;
        public Thickness OffScreenMargin => default;

        public void SetTitle(string? title)
        {
            _title = string.IsNullOrWhiteSpace(title) ? "Avalonia" : title!;
            if (_id == 0)
            {
                return;
            }
            var bytes = TitleBytes(_title);
            fixed (byte* p = bytes)
            {
                Gate.Call(Abi.SYS_WINTITLE, _id, (long)p, bytes.Length);
            }
        }

        public void SetParent(IWindowImpl? parent)
        {
            _parent = parent as FossAiWindow;
            if (_id != 0)
            {
                Owner();
            }
        }

        public void SetEnabled(bool enable) => _enabled = enable;

        public void SetSystemDecorations(SystemDecorations enabled)
        {
        }

        public void SetIcon(IWindowIconImpl? icon)
        {
        }

        public void ShowTaskbarIcon(bool value)
        {
        }

        public void CanResize(bool value)
        {
            _resizable = value;
            if (_id != 0)
            {
                Gate.Call(Abi.SYS_WINSTYLE, _id, Style());
            }
        }

        public void SetCanMinimize(bool value)
        {
        }

        public void SetCanMaximize(bool value)
        {
        }

        public void BeginMoveDrag(PointerPressedEventArgs e)
        {
        }

        public void BeginResizeDrag(WindowEdge edge, PointerPressedEventArgs e)
        {
        }

        public void Resize(Size clientSize, WindowResizeReason reason = WindowResizeReason.Application)
        {
            var width = Math.Max(1, (int)Math.Ceiling(clientSize.Width * RenderScaling));
            var height = Math.Max(1, (int)Math.Ceiling(clientSize.Height * RenderScaling));
            if (_id != 0 && (width != _pixelWidth || height != _pixelHeight))
            {
                ResizeSurface(width, height);
            }
            else if (_id == 0)
            {
                _pixelWidth = width;
                _pixelHeight = height;
            }
            var size = new Size(_pixelWidth / RenderScaling, _pixelHeight / RenderScaling);
            if (size != ClientSize)
            {
                ClientSize = size;
                Resized?.Invoke(size, reason);
            }
        }

        public void Move(PixelPoint point)
        {
            // The desktop places the windows of programs; the program does not move them.
        }

        public void SetMinMaxSize(Size minSize, Size maxSize)
        {
            _minSize = minSize;
            _maxSize = maxSize;
            if (_id != 0)
            {
                Limits();
            }
        }

        public void SetExtendClientAreaToDecorationsHint(bool extendIntoClientAreaHint)
        {
        }

        public void SetExtendClientAreaChromeHints(ExtendClientAreaChromeHints hints)
        {
        }

        public void SetExtendClientAreaTitleBarHeightHint(double titleBarHeight)
        {
        }

        public void GetWindowsZOrder(Span<Window> windows, Span<long> zOrder)
        {
            for (var i = 0; i < windows.Length; i++)
            {
                zOrder[i] = windows[i].PlatformImpl is FossAiWindow w ? w._zOrder : 0;
            }
        }

        public void Dispose()
        {
            if (_closed)
            {
                return;
            }
            _closed = true;
            CloseNative();
            if (_scratch != IntPtr.Zero)
            {
                Marshal.FreeHGlobal(_scratch);
                _scratch = IntPtr.Zero;
            }
            Closed?.Invoke();
        }

        // ---- the framebuffer ------------------------------------------------------------------

        public IFramebufferRenderTarget CreateFramebufferRenderTarget() => new FuncFramebufferRenderTarget(Lock);

        private ILockedFramebuffer Lock()
        {
            if (_id != 0 && _surface != IntPtr.Zero)
            {
                return new Frame(this, _surface, _pixelWidth, _pixelHeight, commit: true);
            }
            // Not on the desktop yet (or hidden): a frame nobody sees.
            var width = Math.Max(1, (int)Math.Ceiling(ClientSize.Width * RenderScaling));
            var height = Math.Max(1, (int)Math.Ceiling(ClientSize.Height * RenderScaling));
            var bytes = width * height * 4;
            if (bytes > _scratchBytes)
            {
                if (_scratch != IntPtr.Zero)
                {
                    Marshal.FreeHGlobal(_scratch);
                }
                _scratch = Marshal.AllocHGlobal(bytes);
                _scratchBytes = bytes;
            }
            return new Frame(this, _scratch, width, height, commit: false);
        }

        private sealed class Frame : ILockedFramebuffer
        {
            private readonly FossAiWindow _window;
            private readonly bool _commit;

            public Frame(FossAiWindow window, IntPtr address, int width, int height, bool commit)
            {
                _window = window;
                _commit = commit;
                Address = address;
                Size = new PixelSize(width, height);
                RowBytes = width * 4;
                Dpi = new Vector(96, 96) * window.RenderScaling;
                Format = window._platform.PixelFormat;
            }

            public IntPtr Address { get; }
            public PixelSize Size { get; }
            public int RowBytes { get; }
            public Vector Dpi { get; }
            public PixelFormat Format { get; }

            public void Dispose()
            {
                if (_commit && _window._id != 0 && _window._surface == Address)
                {
                    Gate.Call(Abi.SYS_WINCOMMIT, _window._id, 0, 0);
                }
            }
        }

        // ---- the FossAi window ------------------------------------------------------------------

        private uint Style()
        {
            var style = 0u;
            if (_resizable && !_dialog)
            {
                style |= Abi.WIN_STYLE_RESIZABLE;
            }
            if (_dialog && !_resizable)
            {
                style |= Abi.WIN_STYLE_DIALOG;
            }
            if (_state == WindowState.FullScreen)
            {
                style |= Abi.WIN_STYLE_FULLSCREEN;
            }
            return style;
        }

        private static byte[] TitleBytes(string title)
        {
            var bytes = Encoding.UTF8.GetBytes(title.Replace('\n', ' '));
            if (bytes.Length <= Abi.MAX_TITLE)
            {
                return bytes.Length == 0 ? Encoding.UTF8.GetBytes("Avalonia") : bytes;
            }
            // The kernel refuses a longer title; cut it on a character boundary.
            var length = Abi.MAX_TITLE;
            while (length > 0 && (bytes[length] & 0xC0) == 0x80)
            {
                length--;
            }
            return bytes.AsSpan(0, length).ToArray();
        }

        private void Open()
        {
            if (_pixelWidth == 0)
            {
                _pixelWidth = Math.Max(1, (int)Math.Ceiling(ClientSize.Width * RenderScaling));
                _pixelHeight = Math.Max(1, (int)Math.Ceiling(ClientSize.Height * RenderScaling));
            }
            var title = TitleBytes(_title);
            var spec = new WindowSpec { TitleLen = (ulong)title.Length, Width = (uint)_pixelWidth, Height = (uint)_pixelHeight };
            long answer;
            fixed (byte* p = title)
            {
                spec.Title = (ulong)p;
                answer = Gate.Call(Abi.SYS_WINOPEN, (long)&spec, 0, 0);
            }
            if (answer != 0 || spec.Id <= 0)
            {
                var why = $"window '{_title}' not opened: {FossAiPlatform.Error(answer)}";
                FossAiPlatform.Log(why);
                // A window nobody sees would leave the program running with nothing on the screen.
                throw new InvalidOperationException("Avalonia.FossAi: " + why);
            }
            _id = spec.Id;
            _surface = new IntPtr((long)spec.Surface);
            _zOrder = ++_order;
            Windows.Add(this);
            Gate.Call(Abi.SYS_WINSTYLE, _id, Style());
            Limits();
            Owner();
            if (_cursor != Abi.WIN_CURSOR_ARROW)
            {
                Gate.Call(Abi.SYS_WINCURSOR, _id, _cursor, 0);
            }
            FossAiPlatform.Log($"window '{_title}' opened, {_pixelWidth}x{_pixelHeight} ({RenderScaling * 100:0} %{(_dialog ? ", dialog" : "")}{(_parent != null ? $", owner '{_parent._title}'" : "")})");
            Paint?.Invoke(new Rect(ClientSize));
        }

        private void Owner()
        {
            if (_parent == null || _parent._id == 0)
            {
                return;
            }
            var flags = _dialog ? Abi.WIN_OWNER_MODAL | Abi.WIN_OWNER_CENTER : 0;
            var answer = Gate.Call(Abi.SYS_WINOWNER, _id, _parent._id, flags);
            if (answer < 0)
            {
                FossAiPlatform.Log($"window '{_title}': owner not set: {FossAiPlatform.Error(answer)}");
            }
        }

        private void Limits()
        {
            static int Side(double value) => double.IsInfinity(value) || double.IsNaN(value) || value <= 0 ? 0 : (int)Math.Ceiling(value);
            if (_minSize == default && double.IsInfinity(_maxSize.Width) && double.IsInfinity(_maxSize.Height))
            {
                return;
            }
            Gate.Call(Abi.SYS_WINLIMITS, _id, Abi.PackSize(Side(_minSize.Width), Side(_minSize.Height)), Abi.PackSize(Side(_maxSize.Width), Side(_maxSize.Height)));
        }

        private void ResizeSurface(int width, int height)
        {
            var answer = Gate.Call(Abi.SYS_WINRESIZE, _id, Abi.Pack(width, height), 0);
            if (answer <= 0)
            {
                FossAiPlatform.Log($"window '{_title}': resize to {width}x{height} refused: {FossAiPlatform.Error(answer)}");
                return;
            }
            _surface = new IntPtr(answer);
            _pixelWidth = width;
            _pixelHeight = height;
        }

        private void CloseNative()
        {
            if (_id == 0)
            {
                return;
            }
            Gate.Call(Abi.SYS_WINCLOSE, _id);
            FossAiPlatform.Log($"window '{_title}' closed");
            _id = 0;
            _surface = IntPtr.Zero;
            Windows.Remove(this);
        }

        // ---- events -------------------------------------------------------------------------

        private ulong Timestamp => (ulong)Environment.TickCount64;

        private RawInputModifiers Modifiers => _keys | _buttons;

        private void OnEvent(WinEvent ev)
        {
            switch (ev.Kind)
            {
                case Abi.WIN_CLOSE:
                    if (Closing?.Invoke(WindowCloseReason.WindowClosing) != true)
                    {
                        Dispose();
                    }
                    return;
                case Abi.WIN_RESIZE:
                    if (ev.X > 0 && ev.Y > 0)
                    {
                        ResizeSurface(ev.X, ev.Y);
                        var size = new Size(_pixelWidth / RenderScaling, _pixelHeight / RenderScaling);
                        ClientSize = size;
                        Resized?.Invoke(size, WindowResizeReason.User);
                        Paint?.Invoke(new Rect(size));
                    }
                    return;
                case Abi.WIN_FOCUS:
                    if (ev.Code == 1)
                    {
                        Activated?.Invoke();
                    }
                    else
                    {
                        _keys = RawInputModifiers.None;
                        Deactivated?.Invoke();
                        LostFocus?.Invoke();
                    }
                    return;
            }
            if (_root == null || Input == null)
            {
                return;
            }
            if (!_enabled)
            {
                if (ev.Kind is Abi.WIN_POINTER or Abi.WIN_KEY)
                {
                    GotInputWhenDisabled?.Invoke();
                }
                return;
            }
            switch (ev.Kind)
            {
                case Abi.WIN_KEY:
                case Abi.WIN_KEYUP:
                    Key(ev);
                    return;
                case Abi.WIN_MODS:
                    _keys = FossAiKeys.Modifiers((int)ev.Code);
                    return;
                case Abi.WIN_MOVE:
                    _pointer = new Point(ev.X / RenderScaling, ev.Y / RenderScaling);
                    _buttons = Buttons(ev.Code);
                    SendPointer(RawPointerEventType.Move);
                    return;
                case Abi.WIN_POINTER:
                case Abi.WIN_RELEASE:
                {
                    _pointer = new Point(ev.X / RenderScaling, ev.Y / RenderScaling);
                    var down = ev.Kind == Abi.WIN_POINTER;
                    var (type, flag) = ev.Code switch
                    {
                        2 => (down ? RawPointerEventType.RightButtonDown : RawPointerEventType.RightButtonUp, RawInputModifiers.RightMouseButton),
                        4 => (down ? RawPointerEventType.MiddleButtonDown : RawPointerEventType.MiddleButtonUp, RawInputModifiers.MiddleMouseButton),
                        _ => (down ? RawPointerEventType.LeftButtonDown : RawPointerEventType.LeftButtonUp, RawInputModifiers.LeftMouseButton),
                    };
                    // The event carries the state before the change, as on the other platforms.
                    SendPointer(type);
                    _buttons = down ? _buttons | flag : _buttons & ~flag;
                    return;
                }
                case Abi.WIN_LEAVE:
                    SendPointer(RawPointerEventType.LeaveWindow);
                    return;
                case Abi.WIN_WHEEL:
                    Input(new RawMouseWheelEventArgs(_mouse, Timestamp, _root, _pointer, new Vector(0, ev.X), Modifiers));
                    return;
            }
        }

        private static RawInputModifiers Buttons(uint mask)
        {
            var buttons = RawInputModifiers.None;
            if ((mask & 1) != 0)
            {
                buttons |= RawInputModifiers.LeftMouseButton;
            }
            if ((mask & 2) != 0)
            {
                buttons |= RawInputModifiers.RightMouseButton;
            }
            if ((mask & 4) != 0)
            {
                buttons |= RawInputModifiers.MiddleMouseButton;
            }
            return buttons;
        }

        private void SendPointer(RawPointerEventType type)
        {
            Input!(new RawPointerEventArgs(_mouse, Timestamp, _root!, type, _pointer, Modifiers));
        }

        private void Key(WinEvent ev)
        {
            var down = ev.Kind == Abi.WIN_KEY;
            var key = FossAiKeys.Key(ev.Code, ev.Y, out var physical);
            // Modifier keys keep the state themselves; other keys bring the mask (x).
            switch (ev.Code)
            {
                case Abi.WIN_KEY_SHIFT:
                    _keys = down ? _keys | RawInputModifiers.Shift : _keys & ~RawInputModifiers.Shift;
                    break;
                case Abi.WIN_KEY_CTRL:
                    _keys = down ? _keys | RawInputModifiers.Control : _keys & ~RawInputModifiers.Control;
                    break;
                case Abi.WIN_KEY_ALT:
                    _keys = down ? _keys | RawInputModifiers.Alt : _keys & ~RawInputModifiers.Alt;
                    break;
                default:
                    _keys = FossAiKeys.Modifiers(ev.X);
                    break;
            }
            var text = FossAiKeys.Text(ev.Code, _keys);
            Input!(new RawKeyEventArgs(_keyboard, Timestamp, _root!, down ? RawKeyEventType.KeyDown : RawKeyEventType.KeyUp, key, Modifiers, physical, text));
            if (down && text != null && _id != 0)
            {
                Input!(new RawTextInputEventArgs(_keyboard, Timestamp, _root!, text));
            }
        }
    }
}
