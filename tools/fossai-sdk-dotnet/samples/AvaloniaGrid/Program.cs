// avalonia-grid: a fragment of Avalonia's ControlCatalog on FossAi - a DataGrid of 200 rows with
// sorting and editing, and a tab of common controls. The scenario takes pictures of both tabs.
using System;
using System.Collections.ObjectModel;
using System.Diagnostics;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Controls.Primitives;
using Avalonia.Data;
using Avalonia.Layout;
using Avalonia.Markup.Xaml.Styling;
using Avalonia.Media;
using Avalonia.Themes.Fluent;

namespace AvaloniaGrid
{
    public static class Program
    {
        internal static readonly Stopwatch Clock = Stopwatch.StartNew();

        [STAThread]
        public static int Main(string[] args)
        {
            Clock.Restart(); // The clock counts from Main: a static field is set at its first use, which was the window - "opened in 0 ms".
            return AppBuilder.Configure<App>().UseFossAi().WithInterFont().StartWithClassicDesktopLifetime(args);
        }

        internal static void Say(string line) => Console.WriteLine("grid: " + line);
    }

    public sealed class Row
    {
        public int Id { get; set; }
        public string Name { get; set; } = "";
        public string Kind { get; set; } = "";
        public double Size { get; set; }
        public bool Done { get; set; }
        public DateTime Changed { get; set; }
    }

    public sealed class App : Application
    {
        public override void Initialize()
        {
            Styles.Add(new FluentTheme());
            Styles.Add(new StyleInclude(new Uri("avares://AvaloniaGrid/")) { Source = new Uri("avares://Avalonia.Controls.DataGrid/Themes/Fluent.xaml") });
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
        public MainWindow()
        {
            Title = "Avalonia DataGrid";
            Width = 760;
            Height = 500;
            var kinds = new[] { "Документ", "Таблица", "Рисунок", "Архив", "Программа" };
            var rows = new ObservableCollection<Row>();
            var start = new DateTime(2026, 12, 1);
            for (var i = 1; i <= 200; i++)
            {
                rows.Add(new Row { Id = i, Name = $"Файл {i:000}", Kind = kinds[i % kinds.Length], Size = Math.Round(i * 13.7 % 997, 1), Done = i % 3 == 0, Changed = start.AddHours(i * 7) });
            }
            var grid = new DataGrid
            {
                ItemsSource = rows,
                AutoGenerateColumns = false,
                CanUserSortColumns = true,
                CanUserResizeColumns = true,
                GridLinesVisibility = DataGridGridLinesVisibility.Horizontal,
                // Read-only: a two-way text binding of a double under the Russian culture
                // ("13,7") converted back invariantly loops forever (stack overflow).
                IsReadOnly = true,
            };
            grid.Columns.Add(new DataGridTextColumn { Header = "№", Binding = new Binding(nameof(Row.Id)) { Mode = BindingMode.OneWay }, Width = new DataGridLength(60) });
            grid.Columns.Add(new DataGridTextColumn { Header = "Имя", Binding = new Binding(nameof(Row.Name)) { Mode = BindingMode.OneWay }, Width = new DataGridLength(1, DataGridLengthUnitType.Star) });
            grid.Columns.Add(new DataGridTextColumn { Header = "Тип", Binding = new Binding(nameof(Row.Kind)) { Mode = BindingMode.OneWay }, Width = new DataGridLength(120) });
            grid.Columns.Add(new DataGridTextColumn { Header = "Размер, КБ", Binding = new Binding(nameof(Row.Size)) { Mode = BindingMode.OneWay }, Width = new DataGridLength(110) });
            grid.Columns.Add(new DataGridCheckBoxColumn { Header = "Готово", Binding = new Binding(nameof(Row.Done)) { Mode = BindingMode.OneWay }, Width = new DataGridLength(80) });
            grid.Columns.Add(new DataGridTextColumn { Header = "Изменён", Binding = new Binding(nameof(Row.Changed)) { Mode = BindingMode.OneWay, StringFormat = "dd.MM.yyyy HH:mm" }, Width = new DataGridLength(140) });
            grid.SelectionChanged += (_, _) => Program.Say($"row {(grid.SelectedItem as Row)?.Name}");

            var progress = new ProgressBar { Minimum = 0, Maximum = 100, Value = 40, Width = 300, HorizontalAlignment = HorizontalAlignment.Left };
            var slider = new Slider { Minimum = 0, Maximum = 100, Value = 40, Width = 300, HorizontalAlignment = HorizontalAlignment.Left };
            slider.PropertyChanged += (_, e) =>
            {
                if (e.Property == RangeBase.ValueProperty)
                {
                    progress.Value = slider.Value;
                }
            };
            var controls = new StackPanel
            {
                Margin = new Thickness(16),
                Spacing = 12,
                Children =
                {
                    new TextBlock { Text = "Элементы управления Avalonia", FontSize = 16, FontWeight = FontWeight.SemiBold },
                    new CheckBox { Content = "Флажок", IsChecked = true },
                    new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12, Children = { new RadioButton { Content = "Один", IsChecked = true, GroupName = "g" }, new RadioButton { Content = "Два", GroupName = "g" } } },
                    new ComboBox { Width = 200, ItemsSource = kinds, SelectedIndex = 1 },
                    slider,
                    progress,
                    new ToggleSwitch { Content = "Переключатель", IsChecked = true },
                    new Calendar { HorizontalAlignment = HorizontalAlignment.Left, DisplayDate = start, SelectedDate = start.AddDays(20) },
                },
            };
            var tableTab = new TabItem { Header = "Таблица", Content = grid };
            var controlsTab = new TabItem { Header = "Элементы", Content = new ScrollViewer { Content = controls } };
            var tabs = new TabControl { ItemsSource = new[] { tableTab, controlsTab } };
            tabs.SelectionChanged += (_, _) => Program.Say($"tab {(tabs.SelectedItem as TabItem)?.Header}");
            Content = tabs;
            Opened += (_, _) =>
            {
                using var self = Process.GetCurrentProcess();
                Program.Say($"window opened in {Program.Clock.ElapsedMilliseconds} ms, {rows.Count} rows; memory: working set {self.WorkingSet64 / (1024 * 1024)} MiB");
                Avalonia.Threading.Dispatcher.UIThread.Post(() =>
                {
                    Spot("tab-table", tableTab);
                    Spot("tab-controls", controlsTab);
                    Spot("grid-body", grid);
                }, Avalonia.Threading.DispatcherPriority.Background);
            };
            Closed += (_, _) => Program.Say("closed");
        }

        private void Spot(string name, Control control)
        {
            var center = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), this);
            if (center is { } point)
            {
                Program.Say($"spot {name} at {(int)(point.X * RenderScaling)},{(int)(point.Y * RenderScaling)}");
            }
        }
    }
}
