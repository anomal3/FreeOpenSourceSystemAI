// Консольная программа для FossAi. Запуск в Терминале FossAi:
//   /bin/dotnet /opt/fossaipkgname/FossAiApp.dll [аргументы]

using FossAi;
using FossAi.SystemInfo;

Console.WriteLine("Привет из FossAiApp!");
Console.WriteLine("Аргументы: " + (args.Length == 0 ? "(нет)" : string.Join(" ", args)));
Console.WriteLine("Система: " + Machine.OsName + " " + Machine.OsVersion + " (" + Machine.Architecture + ")"
    + (FossAiRuntime.IsFossAi ? "" : " - запущено не в FossAi"));
