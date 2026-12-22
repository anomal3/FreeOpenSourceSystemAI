using FossAi.Notifications;
using FossAi.SystemInfo;

namespace FossAiApp;

// The main window. Sizes are numbers at 96 dpi; AutoScaleMode.Dpi makes them
// grow with the desktop scale of FossAi (150 % - one and a half times).
// Главное окно. Размеры - числа при 96 dpi; AutoScaleMode.Dpi увеличивает их
// вместе с масштабом стола FossAi (150 % - в полтора раза).
internal sealed class MainForm : Form
{
    private readonly Label label;
    private int clicks;

    public MainForm()
    {
        AutoScaleDimensions = new SizeF(96F, 96F);
        AutoScaleMode = AutoScaleMode.Dpi;
        Text = "FossAiApp";
        ClientSize = new Size(400, 200);

        label = new Label
        {
            Text = "Hello from FossAiApp!",
            Location = new Point(16, 16),
            Size = new Size(368, 24),
        };
        var button = new Button
        {
            Text = "Click me",
            Location = new Point(16, 60),
            Size = new Size(140, 32),
        };
        button.Click += (_, _) =>
        {
            clicks++;
            label.Text = $"Clicks: {clicks}";
            if (clicks == 3)
            {
                MessageBox.Show("Three clicks!", Text);
            }
        };

        // FossAi.Sdk: a desktop notification (a message box in Visual Studio on Windows)
        // and system information.
        // FossAi.Sdk: уведомление рабочего стола (в Visual Studio на Windows - окно сообщения)
        // и сведения о системе.
        var toast = new Button
        {
            Text = "Notify",
            Location = new Point(170, 60),
            Size = new Size(140, 32),
        };
        toast.Click += (_, _) => Toast.Show("FossAiApp", $"Hello from {Machine.OsName} {Machine.OsVersion}!");
        var info = new Label
        {
            Text = $"{Machine.OsName} {Machine.OsVersion} ({Machine.Architecture}), {Machine.UserName}@{Machine.MachineName}",
            Location = new Point(16, 110),
            Size = new Size(368, 24),
        };
        Console.WriteLine($"SdkInfo: {Machine.OsName} {Machine.OsVersion} {Machine.Architecture} {Machine.UserName}@{Machine.MachineName}");
        Controls.Add(label);
        Controls.Add(button);
        Controls.Add(toast);
        Controls.Add(info);
    }
}
