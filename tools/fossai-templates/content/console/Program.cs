// A console program for FossAi. Run in the FossAi Terminal:
//   /bin/dotnet /opt/fossaipkgname/FossAiApp.dll [arguments]
// Консольная программа для FossAi. Запуск в Терминале FossAi:
//   /bin/dotnet /opt/fossaipkgname/FossAiApp.dll [аргументы]

using FossAi;
using FossAi.SystemInfo;

Console.WriteLine("Hello from FossAiApp!");
Console.WriteLine("Arguments: " + (args.Length == 0 ? "(none)" : string.Join(" ", args)));
Console.WriteLine("System: " + Machine.OsName + " " + Machine.OsVersion + " (" + Machine.Architecture + ")"
    + (FossAiRuntime.IsFossAi ? "" : " - not running in FossAi"));
