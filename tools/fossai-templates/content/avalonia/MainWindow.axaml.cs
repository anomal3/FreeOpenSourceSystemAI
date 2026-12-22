using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;

namespace FossAiApp;

public partial class MainWindow : Window
{
    public MainWindow() => InitializeComponent();

    private void OnHello(object? sender, RoutedEventArgs e)
    {
        var name = string.IsNullOrWhiteSpace(NameBox.Text) ? "мир" : NameBox.Text;
        Answer.Text = $"Привет, {name}!";
    }

    // In FossAi this is the system "Open" window (/bin/filedlg), modal over this window.
    private async void OnOpen(object? sender, RoutedEventArgs e)
    {
        var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions { Title = "Открыть" });
        Answer.Text = files.Count > 0 ? files[0].Name : "Ничего не выбрано";
    }
}
