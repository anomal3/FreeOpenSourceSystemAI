// AspCheck: Kestrel and a minimal API on the real .NET in FossAi.
// Answers carry Content-Length (not chunked): `/bin/fetch` of FossAi reads only those.
using System.Text;
using System.Text.Json;

var startTicks = Environment.TickCount64;
var url = args.FirstOrDefault(a => a.StartsWith("http", StringComparison.Ordinal)) ?? "http://0.0.0.0:5000";
var builder = WebApplication.CreateSlimBuilder(args);
builder.Logging.ClearProviders();
var app = builder.Build();
var hits = 0;

static Task Send(HttpContext context, string type, string body)
{
    var bytes = Encoding.UTF8.GetBytes(body);
    context.Response.ContentType = type;
    context.Response.ContentLength = bytes.Length;
    return context.Response.Body.WriteAsync(bytes).AsTask();
}

app.MapGet("/", context => Send(context, "text/plain; charset=utf-8", $"hello from Kestrel on FossAi, .NET {Environment.Version}, request {Interlocked.Increment(ref hits)}\n"));
app.MapGet("/json", context =>
{
    Interlocked.Increment(ref hits);
    var body = JsonSerializer.Serialize(new Dictionary<string, object>
    {
        ["os"] = System.Runtime.InteropServices.RuntimeInformation.OSDescription,
        ["cpus"] = Environment.ProcessorCount,
        ["time"] = DateTime.UtcNow.ToString("O"),
    });
    return Send(context, "application/json", body);
});
app.MapGet("/quit", context =>
{
    Interlocked.Increment(ref hits);
    context.RequestServices.GetRequiredService<IHostApplicationLifetime>().StopApplication();
    return Send(context, "text/plain; charset=utf-8", "bye\n");
});
app.Lifetime.ApplicationStarted.Register(() => Console.WriteLine($"asp: listening on {url}, started in {Environment.TickCount64 - startTicks} ms since Main"));
app.Lifetime.ApplicationStopped.Register(() => Console.WriteLine($"asp: stopped after {hits} request(s)"));
app.Run(url);
