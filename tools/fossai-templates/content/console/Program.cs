// Консольная программа для FossAi. Запуск в Терминале FossAi:
//   /bin/dotnet /opt/fossaipkgname/FossAiApp.dll [аргументы]

Console.WriteLine("Привет из FossAiApp!");
Console.WriteLine("Аргументы: " + (args.Length == 0 ? "(нет)" : string.Join(" ", args)));
