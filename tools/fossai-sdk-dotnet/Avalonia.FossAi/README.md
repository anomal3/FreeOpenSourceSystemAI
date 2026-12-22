# Avalonia.FossAi

The FossAi platform for [Avalonia](https://avaloniaui.net) 11: an Avalonia program runs on the
FossAi desktop as an ordinary FossAi program - its windows, the keyboard layouts of the desktop,
the clipboard, pointer shapes, the system "Open" / "Save as" windows, the desktop scale and the
light or dark theme.

```csharp
public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<App>()
    .UseFossAiOr(b => b.UsePlatformDetect())   // FossAi, or Windows/Linux/macOS while debugging
    .WithInterFont()
    .LogToTrace();
```

The program is built for `net10.0` and started by the `dotnet` component of FossAi
(`/opt/dotnet/bin/dotnet`); `dotnet new fossai-avalonia` makes a project whose build gives a
`.fpk` package. Details: `docs/sdk/DOTNET.md` of the FossAi tree.
