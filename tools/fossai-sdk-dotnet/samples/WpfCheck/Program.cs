// WpfCheck: WPF through Proton in FossAi. Every step prints a `wpf:` line; the window prints where
// its buttons are (`spot <name> at X,Y`, pixels of the client area) for the harness.
using System;
using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Media;
using System.Windows.Threading;

namespace WpfCheck
{
    public sealed class Model : INotifyPropertyChanged
    {
        private string _name = "FossAi";
        private int _clicks;

        public event PropertyChangedEventHandler? PropertyChanged;

        public string Name
        {
            get => _name;
            set { _name = value; Changed(); Changed(nameof(Greeting)); Program.Say($"binding name '{value}'"); }
        }

        public int Clicks
        {
            get => _clicks;
            set { _clicks = value; Changed(); Changed(nameof(Greeting)); }
        }

        public string Greeting => $"Привет, {Name}! Нажатий: {Clicks}";

        public ObservableCollection<Item> Items { get; } = new();

        private void Changed([CallerMemberName] string? name = null) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
    }

    public sealed class Item
    {
        public int Id { get; set; }
        public string Title { get; set; } = "";
        public double Price { get; set; }
        public bool InStock { get; set; }
    }

    public static class Program
    {
        private static readonly Stopwatch Clock = Stopwatch.StartNew();

        internal static void Say(string line) => Console.WriteLine("wpf: " + line);

        [STAThread]
        public static int Main()
        {
            Clock.Restart(); // The clock counts from Main: a static field is set at its first use, which was the window - "opened in 0 ms".
            Say($"start, .NET {Environment.Version}, {Environment.OSVersion}");
            var app = new Application { ShutdownMode = ShutdownMode.OnMainWindowClose };
            app.DispatcherUnhandledException += (_, e) => { Say("unhandled " + e.Exception.GetType().Name + ": " + e.Exception.Message); };
            var model = new Model();
            for (var i = 1; i <= 50; i++)
            {
                model.Items.Add(new Item { Id = i, Title = $"Товар {i:00}", Price = Math.Round(i * 7.3, 2), InStock = i % 2 == 0 });
            }

            var name = new TextBox { Width = 220, Margin = new Thickness(0, 0, 8, 0) };
            name.SetBinding(TextBox.TextProperty, new Binding(nameof(Model.Name)) { Mode = BindingMode.TwoWay, UpdateSourceTrigger = UpdateSourceTrigger.PropertyChanged });
            var greeting = new TextBlock { FontSize = 16, FontWeight = FontWeights.SemiBold, Margin = new Thickness(0, 8, 0, 8) };
            greeting.SetBinding(TextBlock.TextProperty, new Binding(nameof(Model.Greeting)));
            var click = new Button { Content = "Нажми", Width = 120, Padding = new Thickness(4) };
            click.Click += (_, _) => { model.Clicks++; Say($"clicked {model.Clicks}"); };
            var message = new Button { Content = "MessageBox", Width = 120, Padding = new Thickness(4), Margin = new Thickness(8, 0, 0, 0) };
            message.Click += (_, _) =>
            {
                var answer = MessageBox.Show("WPF через Proton работает?", "Вопрос", MessageBoxButton.YesNo);
                Say($"messagebox {answer}");
            };
            var grid = new DataGrid { ItemsSource = model.Items, AutoGenerateColumns = true, Height = 260, Margin = new Thickness(0, 8, 0, 0) };
            grid.SelectionChanged += (_, _) => Say($"row {(grid.SelectedItem as Item)?.Title}");

            var top = new StackPanel { Orientation = Orientation.Horizontal, Children = { name, click, message } };
            var root = new StackPanel { Margin = new Thickness(12), Children = { new TextBlock { Text = "WPF на FossAi (Proton)", FontSize = 20 }, top, greeting, grid } };
            var window = new Window { Title = "WpfCheck", Width = 640, Height = 480, Content = root, DataContext = model, Background = Brushes.White };
            window.ContentRendered += (_, _) =>
            {
                var tier = RenderCapability.Tier >> 16;
                Say($"window rendered in {Clock.ElapsedMilliseconds} ms, render tier {tier}, {model.Items.Count} rows");
                window.Dispatcher.BeginInvoke(DispatcherPriority.Background, () =>
                {
                    Spot(window, "button-click", click);
                    Spot(window, "text-name", name);
                    Spot(window, "button-message", message);
                    Spot(window, "grid", grid, new Point(50, 60)); // a Title cell of row 2-3: the filler right of the columns does not select
                });
            };
            window.Closed += (_, _) => Say($"closed after {model.Clicks} click(s)");
            var code = app.Run(window);
            Say($"exit {code}");
            return code;
        }

        private static void Spot(Window window, string name, FrameworkElement element, Point? at = null)
        {
            var point = element.TranslatePoint(at ?? new Point(element.ActualWidth / 2, element.ActualHeight / 2), (UIElement)window.Content);
            var dpi = VisualTreeHelper.GetDpi(window);
            // Content of the window starts at the root panel; the client area adds nothing else.
            Say($"spot {name} at {(int)(point.X * dpi.DpiScaleX)},{(int)(point.Y * dpi.DpiScaleY)}");
        }
    }
}
