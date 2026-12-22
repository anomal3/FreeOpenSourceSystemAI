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
            // Причина - самое внутреннее исключение и где оно родилось.
            var inner = e;
            while (inner.InnerException != null) inner = inner.InnerException;
            if (inner != e)
            {
                Console.WriteLine($"native: {name} cause {inner.GetType().Name}: {inner.Message}");
            }
            foreach (var frame in (inner.StackTrace ?? "").Split('\n').Take(6))
            {
                Console.WriteLine($"native: {name} at {frame.Trim()}");
            }
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int Fib(int n) => n < 2 ? n : Fib(n - 1) + Fib(n - 2);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int LengthOf(string? s) => s!.Length;

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int Recurse(int depth)
    {
        Span<byte> pad = stackalloc byte[256];
        pad[depth & 255] = (byte)depth;
        return Recurse(depth + 1) + pad[(depth * 7) & 255];
    }

    static int stopSpin;
    static long spins;

    // Цикл без вызовов и без выделений: JIT делает метод полностью
    // прерываемым, и остановить поток для GC можно только сигналом. Предел
    // по счёту - чтобы сломанная доставка дала провал, а не вечное ожидание.
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void SpinWithoutCalls()
    {
        long n = 0;
        while (Volatile.Read(ref stopSpin) == 0 && n < 40_000_000_000L)
        {
            n++;
        }
        spins = n;
    }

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
        // Переполнение стека (22.12): SIGSEGV на сторожевой странице приходит
        // на запасной стек (sigaltstack), CoreCLR печатает «Stack overflow.»
        // и трассу и снимает программу. Только по имени - не в «all».
        if (only.Contains("overflow"))
        {
            Console.WriteLine("native: overflow starting");
            return Recurse(1);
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
        // Сборка мусора, пока соседний поток крутится в цикле без вызовов
        // (22.12): остановить его можно только сигналом активации (ядро
        // доставляет его на тике таймера). Без сигнала GC ждал бы конца цикла.
        if (Want("gcloop")) Check("gcloop", () =>
        {
            var spinning = new ManualResetEventSlim();
            var spinner = new Thread(() =>
            {
                spinning.Set();
                SpinWithoutCalls();
            }) { IsBackground = true };
            spinner.Start();
            spinning.Wait();
            Thread.Sleep(100);
            var watch = Stopwatch.StartNew();
            for (int i = 0; i < 5; i++)
            {
                GC.Collect();
            }
            long ms = watch.ElapsedMilliseconds;
            Volatile.Write(ref stopSpin, 1);
            spinner.Join();
            if (ms > 5000) throw new Exception($"5 collections took {ms} ms: the spinning thread was not suspended");
            return $"5 collections in {ms} ms while a thread spins";
        });
        // HttpClient к серверам стенда (адреса - аргументы http://... и
        // https://...): HTTP - сокеты и порт событий, HTTPS - ещё и OpenSSL
        // (System.Security.Cryptography.Native) с корнем стенда из /etc/ca.pem.
        foreach (string url in args.Where(a => a.StartsWith("http://") || a.StartsWith("https://")))
        {
            string name = url.StartsWith("https://") ? "https" : "http";
            if (Want(name)) Check(name, () =>
            {
                using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(60) };
                var watch = Stopwatch.StartNew();
                string body = client.GetStringAsync(url).Result;
                return $"{body.Length} bytes in {watch.ElapsedMilliseconds} ms: {body.Trim()}";
            });
        }
        // Хеш и случайность через OpenSSL (System.Security.Cryptography).
        if (Want("crypto")) Check("crypto", () =>
        {
            byte[] hash = System.Security.Cryptography.SHA256.HashData("abc"u8);
            byte[] random = System.Security.Cryptography.RandomNumberGenerator.GetBytes(32);
            string hex = Convert.ToHexString(hash).ToLowerInvariant();
            if (hex != "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad") throw new Exception("sha256 " + hex);
            return $"sha256 ok, {random.Length} random bytes, guid {Guid.NewGuid().ToString().Length}";
        });
        // Свой сервер: TcpListener (accept, async-сокеты на порту событий) и
        // HttpClient к нему же по петле - несколько запросов подряд.
        if (Want("server")) Check("server", () =>
        {
            var listener = new System.Net.Sockets.TcpListener(System.Net.IPAddress.Loopback, 0);
            listener.Start();
            int port = ((System.Net.IPEndPoint)listener.LocalEndpoint).Port;
            var serving = Task.Run(async () =>
            {
                for (int n = 0; n < 3; n++)
                {
                    using var peer = await listener.AcceptTcpClientAsync();
                    var stream = peer.GetStream();
                    var buffer = new byte[4096];
                    int got = 0;
                    while (true)
                    {
                        int r = await stream.ReadAsync(buffer.AsMemory(got));
                        if (r == 0) break;
                        got += r;
                        if (System.Text.Encoding.ASCII.GetString(buffer, 0, got).Contains("\r\n\r\n")) break;
                    }
                    string text = $"served {n + 1}";
                    byte[] answer = System.Text.Encoding.ASCII.GetBytes(
                        $"HTTP/1.1 200 OK\r\nContent-Length: {text.Length}\r\nConnection: close\r\n\r\n{text}");
                    await stream.WriteAsync(answer);
                }
            });
            using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(60) };
            var watch = Stopwatch.StartNew();
            var bodies = new List<string>();
            for (int n = 0; n < 3; n++)
            {
                bodies.Add(client.GetStringAsync($"http://127.0.0.1:{port}/n{n}").Result);
            }
            serving.Wait(TimeSpan.FromSeconds(30));
            listener.Stop();
            return $"port {port}, {string.Join(", ", bodies)} in {watch.ElapsedMilliseconds} ms";
        });

        var proc = Process.GetCurrentProcess();
        Console.WriteLine($"native: memory working set {Environment.WorkingSet / 1024 / 1024} MiB, managed heap {GC.GetTotalMemory(false) / 1024} KiB");
        Console.WriteLine($"native: total {clock.ElapsedMilliseconds} ms");
        Console.WriteLine(failures == 0 ? "native: all checks passed" : $"native: {failures} checks FAILED");
        return failures == 0 ? 0 : 1;
    }
}
