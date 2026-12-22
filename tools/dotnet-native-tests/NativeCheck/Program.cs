// Проверки родного CoreCLR FossAi (путь 2). Каждая строка «native: <имя> OK …»
// ловится сценарием dotnet-native-hello; первая сломанная проверка печатает
// FAILED и причину, остальные идут дальше.
//
//   dotnet NativeCheck.dll [hello|all|<имя>...]
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

static class Program
{
    static int failures;

    static void Check(string name, Func<string> body)
    {
        try
        {
            string detail = body();
            Console.WriteLine($"native: {name} OK {detail}".TrimEnd());
        }
        catch (Exception e)
        {
            failures++;
            Console.WriteLine($"native: {name} FAILED {e.GetType().Name}: {e.Message}");
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int Fib(int n) => n < 2 ? n : Fib(n - 1) + Fib(n - 2);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int LengthOf(string? s) => s!.Length;

    static int Main(string[] args)
    {
        var clock = Stopwatch.StartNew();
        Console.WriteLine("Hello from native CoreCLR on FossAi!");
        Console.WriteLine($"native: .NET {Environment.Version} on {RuntimeInformation.OSDescription} ({RuntimeInformation.RuntimeIdentifier}), {Environment.ProcessorCount} CPU");
        var only = new HashSet<string>(args);
        bool Want(string name) => only.Count == 0 || only.Contains("all") || only.Contains(name);
        if (only.Contains("hello"))
        {
            return 0;
        }

        if (Want("jit")) Check("jit", () => $"fib(25)={Fib(25)}");
        if (Want("exception")) Check("exception", () =>
        {
            try { throw new InvalidOperationException("boom"); }
            catch (InvalidOperationException e) when (e.Message == "boom") { }
            finally { }
            return "try/catch/finally";
        });
        if (Want("nullref")) Check("nullref", () =>
        {
            try { LengthOf(null); }
            catch (NullReferenceException) { return "NullReferenceException caught"; }
            throw new Exception("no NullReferenceException");
        });
        if (Want("divzero")) Check("divzero", () =>
        {
            int zero = args.Length - args.Length;
            try { return (10 / zero).ToString(); }
            catch (DivideByZeroException) { return "DivideByZeroException caught"; }
        });
        if (Want("generics")) Check("generics", () =>
        {
            var d = new Dictionary<string, List<int>>();
            for (int i = 0; i < 1000; i++)
            {
                string k = (i % 7).ToString();
                if (!d.TryGetValue(k, out var l)) d[k] = l = new List<int>();
                l.Add(i);
            }
            var sum = d.Values.SelectMany(x => x).Where(x => x % 3 == 0).Sum();
            return $"linq {sum}";
        });
        if (Want("gc")) Check("gc", () =>
        {
            long before = GC.GetTotalAllocatedBytes();
            var keep = new List<byte[]>();
            for (int i = 0; i < 2000; i++)
            {
                var b = new byte[16 * 1024];
                if (i % 100 == 0) keep.Add(b);
            }
            GC.Collect();
            GC.WaitForPendingFinalizers();
            return $"collections {GC.CollectionCount(0)}, kept {keep.Count}, allocated {(GC.GetTotalAllocatedBytes() - before) / 1024 / 1024} MiB";
        });
        if (Want("threads")) Check("threads", () =>
        {
            int total = 0;
            var threads = Enumerable.Range(0, 4).Select(n => new Thread(() =>
            {
                for (int i = 0; i < 100000; i++) Interlocked.Increment(ref total);
            })).ToList();
            threads.ForEach(t => t.Start());
            threads.ForEach(t => t.Join());
            return $"4x100000={total}";
        });
        if (Want("tasks")) Check("tasks", () =>
        {
            var results = Task.WhenAll(Enumerable.Range(1, 8).Select(n => Task.Run(() => Fib(18) + n))).Result;
            int sum = Parallel.For(0, 100, _ => { }).IsCompleted ? results.Sum() : -1;
            return $"whenall {sum}";
        });
        if (Want("files")) Check("files", () =>
        {
            string dir = Path.Combine(Path.GetTempPath(), "nativecheck");
            Directory.CreateDirectory(dir);
            string file = Path.Combine(dir, "a.txt");
            File.WriteAllText(file, "первая строка\nвторая\n");
            File.AppendAllText(file, "третья\n");
            var lines = File.ReadAllLines(file);
            var names = Directory.GetFiles(dir).Select(Path.GetFileName);
            File.Delete(file);
            return $"{lines.Length} lines, '{lines[0]}', {string.Join(",", names)}";
        });
        if (Want("stacktrace")) Check("stacktrace", () =>
        {
            try { LengthOf(null); return "none"; }
            catch (Exception e) { return e.StackTrace!.Contains(nameof(LengthOf)) ? "has LengthOf" : "no frame"; }
        });
        if (Want("http")) Check("http", () =>
        {
            string url = Environment.GetEnvironmentVariable("NATIVECHECK_URL") ?? "";
            if (url.Length == 0) return "skipped";
            using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(60) };
            string body = client.GetStringAsync(url).Result;
            return $"{body.Length} bytes";
        });

        var proc = Process.GetCurrentProcess();
        Console.WriteLine($"native: memory working set {Environment.WorkingSet / 1024 / 1024} MiB, managed heap {GC.GetTotalMemory(false) / 1024} KiB");
        Console.WriteLine($"native: total {clock.ElapsedMilliseconds} ms");
        Console.WriteLine(failures == 0 ? "native: all checks passed" : $"native: {failures} checks FAILED");
        return failures == 0 ? 0 : 1;
    }
}
