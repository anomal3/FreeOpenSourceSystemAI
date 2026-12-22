// An ASP.NET Core application for FossAi: a page (wwwroot/index.html) and a small JSON API.
// Address: the first argument, or ASPNETCORE_URLS, or http://0.0.0.0:5080 (the whole network;
// FossAi asks for the `net` right when the package is installed).
// Content (wwwroot, appsettings.json) next to the program, whatever directory it is started from.
var builder = WebApplication.CreateBuilder(new WebApplicationOptions { Args = args, ContentRootPath = AppContext.BaseDirectory });
var url = args.FirstOrDefault(a => a.StartsWith("http", StringComparison.OrdinalIgnoreCase))
    ?? Environment.GetEnvironmentVariable("ASPNETCORE_URLS")
    ?? "http://0.0.0.0:5080";
builder.WebHost.UseUrls(url);
var app = builder.Build();

var requests = 0;
app.UseDefaultFiles();
app.UseStaticFiles();
app.MapGet("/api/hello", (string? name) => new
{
    text = $"Привет, {(string.IsNullOrWhiteSpace(name) ? "мир" : name)}!",
    request = Interlocked.Increment(ref requests),
    dotnet = Environment.Version.ToString(),
    os = System.Runtime.InteropServices.RuntimeInformation.OSDescription,
    memoryMiB = Environment.WorkingSet >> 20,
});

app.Lifetime.ApplicationStarted.Register(() => Console.WriteLine($"FossAiWeb: listening on {url} (Ctrl+C - stop)"));
app.Lifetime.ApplicationStopped.Register(() => Console.WriteLine($"FossAiWeb: stopped after {requests} request(s)"));
app.Run();
