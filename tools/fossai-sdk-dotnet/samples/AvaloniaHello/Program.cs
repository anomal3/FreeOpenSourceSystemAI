// avalonia-hello: what the scenario `avalonia-hello` clicks and types, with a line in the log for
// every step (`hello: ...`). Layout is absolute (a Canvas) so the scenario knows where things are
// at 100 %: the window is 520x380 points.
using System;
using System.Diagnostics;
using System.Linq;
using System.Threading.Tasks;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Styling;
using Avalonia.Themes.Fluent;

namespace AvaloniaHello
{
    public static class Program
    {
        internal static readonly Stopwatch Clock = Stopwatch.StartNew();

        [STAThread]
        public static int Main(string[] args)
        {
            Clock.Restart(); // The clock counts from Main: a static field is set at its first use, which was the window - "opened in 0 ms".
            Say($"start, .NET {Environment.Version}, {(FossAiApplicationExtensions.IsFossAi ? "FossAi" : "not FossAi")}");
            return BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);
        }

        public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<App>()
            .UseFossAi()
            .WithInterFont();

        internal static void Say(string line) => Console.WriteLine("hello: " + line);

        internal static string Memory()
        {
            // The Linux layer does not count resident pages per process (VmRSS is 0): what the GC
            // holds, and MemAvailable of the machine (the scenario reads it before the start too).
            var info = GC.GetGCMemoryInfo();
            var available = System.IO.File.Exists("/proc/meminfo") ? System.Linq.Enumerable.FirstOrDefault(System.IO.File.ReadLines("/proc/meminfo"), l => l.StartsWith("MemAvailable:")) : null;
            return $"memory: GC committed {info.TotalCommittedBytes >> 20} MiB, managed heap {GC.GetTotalMemory(false) >> 20} MiB; {available}";
        }
    }

    public sealed class App : Application
    {
        public override void Initialize()
        {
            Styles.Add(new FluentTheme());
        }

        public override void OnFrameworkInitializationCompleted()
        {
            if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
            {
                desktop.MainWindow = new MainWindow();
            }
            base.OnFrameworkInitializationCompleted();
        }
    }

    public sealed class MainWindow : Window
    {
        private readonly TextBox _text;
        private int _clicks;

        public MainWindow()
        {
            Title = "Avalonia Hello";
            Width = 520;
            Height = 380;
            CanResize = true;
            var canvas = new Canvas();

            Place(canvas, new TextBlock { Text = "Привет из Avalonia на FossAi", FontSize = 18, FontWeight = FontWeight.SemiBold }, 16, 12);

            var click = new Button { Content = "Нажми", Width = 140, Height = 36, HorizontalContentAlignment = HorizontalAlignment.Center };
            click.Click += (_, _) => Program.Say($"clicked {++_clicks}");
            Place(canvas, click, 16, 48);

            _text = new TextBox { Width = 320, Height = 36, Watermark = "Текст" };
            _text.TextChanged += (_, _) => Program.Say($"text '{_text.Text}'");
            Place(canvas, _text, 176, 48);

            var list = new ListBox { Width = 220, Height = 200, ItemsSource = new[] { "Один", "Два", "Три", "Четыре", "Пять" } };
            list.SelectionChanged += (_, _) => Program.Say($"selected '{list.SelectedItem}'");
            Place(canvas, list, 16, 100);

            var second = new Button { Content = "Второе окно", Width = 240, Height = 36 };
            second.Click += (_, _) => OpenSecond();
            Place(canvas, second, 256, 100);

            var dialog = new Button { Content = "Диалог", Width = 240, Height = 36 };
            dialog.Click += async (_, _) => await AskDialog();
            Place(canvas, dialog, 256, 148);

            var file = new Button { Content = "Открыть файл", Width = 240, Height = 36 };
            file.Click += async (_, _) => await OpenFile();
            Place(canvas, file, 256, 196);

            var copy = new Button { Content = "Копировать текст", Width = 240, Height = 36 };
            copy.Click += async (_, _) => await CopyText();
            Place(canvas, copy, 256, 244);

            Content = canvas;
            Opened += (_, _) =>
            {
                Program.Say($"window opened in {Program.Clock.ElapsedMilliseconds} ms, theme {ActualThemeVariant}, scale {RenderScaling * 100:0} %");
                Program.Say(Program.Memory());
                // Where the controls are, in pixels of the window content (Aim::ProgramSpot of the harness).
                Avalonia.Threading.Dispatcher.UIThread.Post(() =>
                {
                    Spot(this, "button-click", click);
                    Spot(this, "text-field", _text);
                    for (var i = 0; i < 5; i++)
                    {
                        if (list.ContainerFromIndex(i) is Control item)
                        {
                            Spot(this, $"list-item-{i + 1}", item);
                        }
                    }
                    Spot(this, "button-second", second);
                    Spot(this, "button-dialog", dialog);
                    Spot(this, "button-file", file);
                    Spot(this, "button-copy", copy);
                }, Avalonia.Threading.DispatcherPriority.Background);
            };
            Closed += (_, _) => Program.Say($"closed after {_clicks} click(s); {Program.Memory()}");
        }

        internal static void Spot(Window window, string name, Control control)
        {
            var center = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), window);
            if (center is { } point)
            {
                Program.Say($"spot {name} at {(int)(point.X * window.RenderScaling)},{(int)(point.Y * window.RenderScaling)}");
            }
        }

        private static void Place(Canvas canvas, Control control, double x, double y)
        {
            Canvas.SetLeft(control, x);
            Canvas.SetTop(control, y);
            canvas.Children.Add(control);
        }

        private void OpenSecond()
        {
            var window = new Window
            {
                Title = "Второе окно",
                Width = 320,
                Height = 160,
                Content = new TextBlock { Text = "Второе окно той же программы", Margin = new Thickness(16), TextWrapping = TextWrapping.Wrap },
            };
            window.Opened += (_, _) => Program.Say("second window opened");
            window.Closed += (_, _) => Program.Say("second window closed");
            window.Show();
        }

        private async Task AskDialog()
        {
            var dialog = new Window
            {
                Title = "Вопрос",
                Width = 300,
                Height = 140,
                CanResize = false,
            };
            var panel = new Canvas();
            Place(panel, new TextBlock { Text = "Сохранить изменения?" }, 16, 16);
            var ok = new Button { Content = "Да", Width = 100, Height = 36 };
            ok.Click += (_, _) => dialog.Close("ok");
            Place(panel, ok, 16, 72);
            var no = new Button { Content = "Нет", Width = 100, Height = 36 };
            no.Click += (_, _) => dialog.Close("no");
            Place(panel, no, 132, 72);
            dialog.Content = panel;
            dialog.Opened += (_, _) =>
            {
                Program.Say("dialog opened");
                Avalonia.Threading.Dispatcher.UIThread.Post(() => Spot(dialog, "dialog-yes", ok), Avalonia.Threading.DispatcherPriority.Background);
            };
            var answer = await dialog.ShowDialog<string?>(this);
            Program.Say($"dialog answered {answer ?? "nothing"}");
        }

        private async Task OpenFile()
        {
            var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
            {
                Title = "Открыть текст",
                FileTypeFilter = new[] { new FilePickerFileType("Текстовые файлы") { Patterns = new[] { "*.txt" } }, FilePickerFileTypes.All },
            });
            var path = files.FirstOrDefault()?.TryGetLocalPath();
            Program.Say(path == null ? "file: none" : $"file: {path}");
        }

        private async Task CopyText()
        {
            if (Clipboard == null)
            {
                Program.Say("clipboard: none");
                return;
            }
            await Clipboard.SetTextAsync(_text.Text ?? string.Empty);
            var back = await Clipboard.TryGetTextAsync();
            Program.Say($"clipboard: '{back}'");
        }
    }
}
