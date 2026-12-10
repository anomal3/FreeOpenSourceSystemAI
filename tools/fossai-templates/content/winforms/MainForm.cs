using FossAi.Notifications;
using FossAi.SystemInfo;

namespace FossAiApp;

// Главное окно. Размеры заданы числами и масштабирование выключено:
// так окно одинаково на любом экране FossAi.
internal sealed class MainForm : Form
{
    private readonly Label label;
    private int clicks;

    public MainForm()
    {
        AutoScaleMode = AutoScaleMode.None;
        Text = "FossAiApp";
        ClientSize = new Size(400, 200);

        label = new Label
        {
            Text = "Привет из FossAiApp!",
            Location = new Point(16, 16),
            Size = new Size(368, 24),
        };
        var button = new Button
        {
            Text = "Нажми меня",
            Location = new Point(16, 60),
            Size = new Size(140, 32),
        };
        button.Click += (_, _) =>
        {
            clicks++;
            label.Text = $"Нажато: {clicks}";
            if (clicks == 3)
            {
                MessageBox.Show("Три нажатия!", Text);
            }
        };

        // FossAi.Sdk: уведомление рабочего стола (в Visual Studio на Windows - окно сообщения)
        // и сведения о системе.
        var toast = new Button
        {
            Text = "Уведомление",
            Location = new Point(170, 60),
            Size = new Size(140, 32),
        };
        toast.Click += (_, _) => Toast.Show("FossAiApp", $"Привет из {Machine.OsName} {Machine.OsVersion}!");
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
