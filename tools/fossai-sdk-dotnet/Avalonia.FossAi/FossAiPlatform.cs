// The FossAi platform of Avalonia: what UseFossAi() puts into Avalonia's locator.
using System;
using System.Collections.Generic;
using Avalonia.Controls;
using Avalonia.FossAi;
using Avalonia.FossAi.Interop;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Media;
using Avalonia.Platform;
using Avalonia.Platform.Storage;
using Avalonia.Rendering;
using Avalonia.Rendering.Composition;
using Avalonia.Threading;

namespace Avalonia
{
    /// <summary>Options of the FossAi platform.</summary>
    public sealed class FossAiPlatformOptions
    {
        /// <summary>Desktop scale override, percent (default: the scale of "Параметры").</summary>
        public int? ScalePercent { get; set; }

        /// <summary>Print what the backend does (windows, dialogs) to the standard output; on by default,
        /// FOSSAI_AVALONIA_QUIET=1 turns it off.</summary>
        public bool Log { get; set; } = Environment.GetEnvironmentVariable("FOSSAI_AVALONIA_QUIET") != "1";
    }

    /// <summary>Starting an Avalonia program on the FossAi desktop.</summary>
    public static class FossAiApplicationExtensions
    {
        /// <summary>Whether the program runs in FossAi (the SDK gate has the window calls).</summary>
        public static bool IsFossAi => Gate.HasWindows;

        /// <summary>
        /// Use the FossAi platform: FossAi windows, input, clipboard, file dialogs, scale and theme;
        /// drawing with Skia into the window surface. Call it only when <see cref="IsFossAi"/> -
        /// or use <see cref="UseFossAiOr"/>.
        /// </summary>
        public static AppBuilder UseFossAi(this AppBuilder builder, FossAiPlatformOptions? options = null)
        {
            options ??= new FossAiPlatformOptions();
            return builder
                .UseStandardRuntimePlatformSubsystem()
                .UseWindowingSubsystem(() => FossAiPlatform.Initialize(options), "FossAi")
                .UseSkia()
                .With(new SkiaOptions { MaxGpuResourceSizeBytes = 0 })
                .With(new FontManagerOptions { DefaultFamilyName = "fonts:Inter#Inter" });
        }

        /// <summary>
        /// <see cref="UseFossAi"/> in FossAi, otherwise <paramref name="otherwise"/> (usually
        /// <c>b => b.UsePlatformDetect()</c> - Windows, Linux, macOS while debugging).
        /// </summary>
        public static AppBuilder UseFossAiOr(this AppBuilder builder, Func<AppBuilder, AppBuilder> otherwise, FossAiPlatformOptions? options = null)
            => IsFossAi ? builder.UseFossAi(options) : otherwise(builder);
    }
}

namespace Avalonia.FossAi
{
    internal sealed class FossAiPlatform : IWindowingPlatform
    {
        private static FossAiPlatform? _current;
        private static bool _log = true;

        private readonly FossAiDispatcher _dispatcher;
        private readonly Dictionary<FossAiWindow, FossAiStorageProvider> _storage = new();
        private long _themeCheck;

        private FossAiPlatform(FossAiPlatformOptions options, FossAiDispatcher dispatcher)
        {
            _dispatcher = dispatcher;
            Desktop = ReadDesktop();
            Scaling = (options.ScalePercent ?? Desktop.ScalePercent) / 100.0;
            if (Scaling <= 0)
            {
                Scaling = 1;
            }
            PixelFormat = Desktop.PixelFormat == Abi.PIXEL_RGB ? PixelFormat.Rgba8888 : PixelFormat.Bgra8888;
            Clipboard = MakeClipboard(new FossAiClipboard());
            Screens = new FossAiScreens(this);
            Compositor = null!;
        }

        public DesktopInfo Desktop { get; }
        public double Scaling { get; }
        public PixelFormat PixelFormat { get; }
        public IClipboard Clipboard { get; }
        public FossAiScreens Screens { get; }
        public Compositor Compositor { get; private set; }
        internal FossAiSettings Settings { get; private set; } = null!;

        public DesktopInfo ReadDesktop() => Gate.Desktop();

        internal static void Initialize(FossAiPlatformOptions options)
        {
            _log = options.Log;
            if (!Gate.HasWindows)
            {
                throw new PlatformNotSupportedException($"Avalonia.FossAi: no FossAi window calls here (SDK gate: {Gate.Route}, version {Gate.Version}; version 2 is needed)");
            }
            var dispatcher = new FossAiDispatcher();
            var platform = new FossAiPlatform(options, dispatcher);
            _current = platform;
            platform.Settings = new FossAiSettings(platform);
            dispatcher.PumpWindows = platform.Pump;
            dispatcher.HaveWindows = () => FossAiWindow.AnyOpen;

            AvaloniaLocator.CurrentMutable
                .Bind<IDispatcherImpl>().ToConstant(dispatcher)
                .Bind<ICursorFactory>().ToConstant(new FossAiCursorFactory())
                .Bind<IPlatformSettings>().ToConstant(platform.Settings)
                .Bind<IPlatformIconLoader>().ToConstant(new FossAiIconLoader())
                .Bind<IKeyboardDevice>().ToConstant(new KeyboardDevice())
                .Bind<IRenderTimer>().ToConstant(new UiThreadRenderTimer(60))
                .Bind<IWindowingPlatform>().ToConstant(platform)
                .Bind<PlatformHotkeyConfiguration>().ToSingleton<PlatformHotkeyConfiguration>()
                .Bind<KeyGestureFormatInfo>().ToConstant(new KeyGestureFormatInfo(new Dictionary<Key, string>(), meta: "Win"));
            platform.Compositor = new Compositor(null);
            Log($"platform ready: gate {Gate.Route} v{Gate.Version}, screen {platform.Desktop.ScreenWidth}x{platform.Desktop.ScreenHeight}, scale {platform.Scaling * 100:0} %, {(platform.Desktop.Dark ? "dark" : "light")} theme, {platform.PixelFormat}");
        }

        private bool Pump()
        {
            var any = FossAiWindow.PumpAll();
            var now = Environment.TickCount64;
            if (now - _themeCheck > 3000)
            {
                _themeCheck = now;
                Settings.Refresh();
            }
            return any;
        }

        internal IStorageProvider StorageProvider(FossAiWindow window)
        {
            if (!_storage.TryGetValue(window, out var provider))
            {
                provider = new FossAiStorageProvider(window, window.Handle.Handle.ToInt64());
                _storage[window] = provider;
            }
            return provider;
        }

        private static IClipboard MakeClipboard(IClipboardImpl impl)
        {
            // Avalonia keeps its Clipboard (IClipboard over a platform IClipboardImpl) internal.
            var type = typeof(IClipboard).Assembly.GetType("Avalonia.Input.Platform.Clipboard", throwOnError: true)!;
            return (IClipboard)Activator.CreateInstance(type, impl)!;
        }

        public IWindowImpl CreateWindow() => new FossAiWindow(this);

        public ITopLevelImpl CreateEmbeddableTopLevel() => throw new PlatformNotSupportedException("FossAi: no embedded top levels");

        public IWindowImpl CreateEmbeddableWindow() => throw new PlatformNotSupportedException("FossAi: no embedded windows");

        public ITrayIconImpl? CreateTrayIcon() => null;

        internal static void Log(string line)
        {
            if (_log)
            {
                Console.WriteLine("avalonia-fossai: " + line);
            }
        }

        internal static string Error(long code) => code switch
        {
            Gate.NoHost => "no FossAi",
            Gate.Refused => "the SDK gate does not let the call through",
            -3 => "bad address",
            -4 => "not found",
            -5 => "no right (the package needs `windows`)",
            -9 => "unsupported",
            -24 => "limit (8 windows a program, title length)",
            _ => "error " + code,
        };
    }
}
