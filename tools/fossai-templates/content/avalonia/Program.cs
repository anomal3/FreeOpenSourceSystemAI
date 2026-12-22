using Avalonia;

namespace FossAiApp;

internal static class Program
{
    [STAThread]
    public static void Main(string[] args) => BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);

    // FossAi: Avalonia.FossAi; Windows, Linux, macOS (debugging): the usual Avalonia platform.
    // The designer of Visual Studio / Rider uses this method too.
    public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<App>()
        .UseFossAiOr(builder => builder.UsePlatformDetect())
        .WithInterFont()
        .LogToTrace();
}
