// CoreCheck: the real .NET in FossAi (scenario dotnet-core-console). Every line
// starts with "core:" - the harness waits for them on the serial line.
using System.Diagnostics;
using System.Globalization;
using System.Net.Http;
using System.Reflection.Emit;
using System.Runtime.InteropServices;
using FossAi;
using FossAi.Notifications;
using FossAi.SystemInfo;
using Microsoft.Data.Sqlite;

static partial class Program
{
    [LibraryImport("libc", EntryPoint = "getpid")]
    private static partial int GetPid();

    private static int failures;

    private static void Check(string what, bool ok, string detail)
    {
        Console.WriteLine($"core: {what} {(ok ? "OK" : "FAILED")} {detail}");
        if (!ok)
        {
            failures++;
        }
    }

    private static long MemAvailable()
    {
        try
        {
            foreach (var line in File.ReadLines("/proc/meminfo"))
            {
                if (line.StartsWith("MemAvailable:", StringComparison.Ordinal))
                {
                    return long.Parse(line.Substring(13).Trim().Split(' ')[0], CultureInfo.InvariantCulture);
                }
            }
        }
        catch (Exception)
        {
        }
        return 0;
    }

    private static async Task<int> Main(string[] args)
    {
        long t0 = 0;
        long mem0 = 0;
        string? url = null;
        for (int i = 0; i < args.Length; i++)
        {
            if (args[i] == "--t0" && i + 1 < args.Length)
            {
                long.TryParse(args[++i], out t0);
            }
            else if (args[i] == "--mem0" && i + 1 < args.Length)
            {
                long.TryParse(args[++i], out mem0);
            }
            else if (args[i] == "--url" && i + 1 < args.Length)
            {
                url = args[++i];
            }
        }
        var started = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        // Peak memory: the Linux layer does not count resident pages per
        // process (VmRSS is 0), so the drop of MemAvailable of the machine from
        // before the start (`--mem0`, kB) to its lowest point while we run.
        long lowest = long.MaxValue;
        using var sampler = new Timer(_ => { var now = MemAvailable(); if (now > 0 && now < Interlocked.Read(ref lowest)) Interlocked.Exchange(ref lowest, now); }, null, 0, 20);
        Console.WriteLine($"core: {RuntimeInformation.FrameworkDescription} on {RuntimeInformation.OSDescription} {RuntimeInformation.ProcessArchitecture}, {Environment.ProcessorCount} cpu");
        if (t0 > 0)
        {
            Console.WriteLine($"core: startup to Main {started - t0} ms");
        }

        // Globalization: ICU of the package (not the invariant mode).
        var ru = new CultureInfo("ru-RU");
        var date = new DateTime(2026, 12, 21).ToString("D", ru);
        Check("icu", date.Contains("декабря"), date);

        // Threads.
        long sum = 0;
        Parallel.For(0, 1_000_000, () => 0L, (i, _, local) => local + i % 7, local => Interlocked.Add(ref sum, local));
        Check("parallel-for", sum == 2_999_997, sum.ToString(CultureInfo.InvariantCulture));
        int fromThread = 0;
        var thread = new Thread(() => fromThread = Environment.CurrentManagedThreadId);
        thread.Start();
        thread.Join();
        Check("thread", fromThread != 0 && fromThread != Environment.CurrentManagedThreadId, $"id {fromThread}");
        var tasks = Enumerable.Range(1, 16).Select(n => Task.Run(async () => { await Task.Delay(10 * (n % 4)); return n * n; }));
        var squares = await Task.WhenAll(tasks);
        Check("task-whenall", squares.Sum() == 1496, squares.Sum().ToString(CultureInfo.InvariantCulture));

        // Reflection.Emit: a DynamicMethod (JIT of generated IL).
        var method = new DynamicMethod("MulAdd", typeof(int), new[] { typeof(int), typeof(int) });
        var il = method.GetILGenerator();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Mul);
        il.Emit(OpCodes.Ldc_I4, 42);
        il.Emit(OpCodes.Add);
        il.Emit(OpCodes.Ret);
        var mulAdd = method.CreateDelegate<Func<int, int, int>>();
        Check("emit", mulAdd(6, 7) == 84, mulAdd(6, 7).ToString(CultureInfo.InvariantCulture));

        // P/Invoke into libc.
        var pid = OperatingSystem.IsWindows() ? Environment.ProcessId : GetPid();
        Check("pinvoke-getpid", pid == Environment.ProcessId, $"{pid} = {Environment.ProcessId}");

        // NuGet with a native library: SQLitePCLRaw's libe_sqlite3.so from runtimes/linux-x64/native.
        try
        {
            var file = Path.Combine(Path.GetTempPath(), $"corecheck-{pid}.db");
            using (var db = new SqliteConnection($"Data Source={file}"))
            {
                db.Open();
                using var create = db.CreateCommand();
                create.CommandText = "CREATE TABLE t(n INTEGER, s TEXT); INSERT INTO t VALUES (1,'one'),(2,'two'),(3,'three');";
                create.ExecuteNonQuery();
                using var query = db.CreateCommand();
                query.CommandText = "SELECT sum(n) || ':' || group_concat(s, ',') || ':' || sqlite_version() FROM t";
                var answer = (string)query.ExecuteScalar()!;
                Check("sqlite", answer.StartsWith("6:one,two,three:", StringComparison.Ordinal), answer);
            }
            SqliteConnection.ClearAllPools();
            File.Delete(file);
        }
        catch (Exception err)
        {
            Check("sqlite", false, err.GetType().Name + ": " + err.Message);
        }

        // 22.12: Process.Start with a redirected stdout (on the native CoreCLR:
        // SYS_LAUNCH with a pipe, the end of the child - SIGCHLD).
        try
        {
            var start = new ProcessStartInfo("/bin/coreutils", "echo process-ok") { RedirectStandardOutput = true, UseShellExecute = false };
            using var child = Process.Start(start)!;
            var output = child.StandardOutput.ReadToEnd().Trim();
            var exited = child.WaitForExit(60_000);
            Check("process", exited && child.ExitCode == 0 && output == "process-ok", $"'{output}' exit {(exited ? child.ExitCode.ToString(CultureInfo.InvariantCulture) : "timeout")}");
        }
        catch (Exception err)
        {
            Check("process", false, err.GetType().Name + ": " + err.Message);
        }

        // 22.12: FileSystemWatcher (inotify; on the native CoreCLR over SYS_FSWATCH).
        try
        {
            var dir = Path.Combine(Path.GetTempPath(), $"corecheck-watch-{pid}");
            Directory.CreateDirectory(dir);
            using var created = new ManualResetEventSlim();
            string? seen = null;
            using (var watcher = new FileSystemWatcher(dir))
            {
                watcher.Created += (_, e) => { seen = e.Name; created.Set(); };
                watcher.EnableRaisingEvents = true;
                File.WriteAllText(Path.Combine(dir, "new.txt"), "x");
                var ok = created.Wait(30_000);
                Check("fswatch", ok && seen == "new.txt", ok ? $"created {seen}" : "no event in 30 s");
            }
            Directory.Delete(dir, true);
        }
        catch (Exception err)
        {
            Check("fswatch", false, err.GetType().Name + ": " + err.Message);
        }

        // HttpClient over HTTPS (OpenSSL of the Debian root, the bench's root in the system store).
        if (url != null)
        {
            try
            {
                using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(60) };
                var watch = Stopwatch.StartNew();
                var body = await http.GetStringAsync(url);
                var shown = body.Trim();
                shown = shown.Length > 60 ? shown.Substring(0, 60) : shown;
                Check("https", body.Contains("\"ok\""), $"{shown} in {watch.ElapsedMilliseconds} ms");
            }
            catch (Exception err)
            {
                Check("https", false, err.GetType().Name + ": " + err.Message + (err.InnerException != null ? " / " + err.InnerException.Message : ""));
            }
        }

        // FossAi.Sdk on CoreCLR: P/Invoke into libfossai.so, the SDK gate of the kernel.
        Check("sdk-kind", FossAiRuntime.Kind == FossAiRuntimeKind.CoreClr, FossAiRuntime.Kind.ToString());
        Check("sdk-version", Machine.OsVersion != "unknown" && Machine.OsVersion.Length > 0, Machine.OsVersion + " " + Machine.Architecture + " user " + Machine.UserName);
        Check("sdk-toast", Toast.Show("CoreCheck", "Hello from .NET " + Environment.Version), "card");

        // Memory and time.
        var mainMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - started;
        var end = MemAvailable();
        var low = Math.Min(Interlocked.Read(ref lowest), end);
        var info = GC.GetGCMemoryInfo();
        Console.WriteLine(mem0 > 0 && low > 0
            ? $"core: memory peak {(mem0 - low) >> 10} MiB (MemAvailable {mem0 >> 10} -> lowest {low >> 10} MiB), at the end {(mem0 - end) >> 10} MiB; GC committed {info.TotalCommittedBytes >> 20} MiB, heap {GC.GetTotalMemory(false) >> 10} KiB"
            : $"core: memory GC committed {info.TotalCommittedBytes >> 20} MiB, heap {GC.GetTotalMemory(false) >> 10} KiB");
        Console.WriteLine($"core: checks took {mainMs} ms{(t0 > 0 ? $", total {DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - t0} ms" : "")}");
        Console.WriteLine(failures == 0 ? "core: all checks passed" : $"core: {failures} check(s) failed");
        return failures == 0 ? 0 : 1;
    }
}
