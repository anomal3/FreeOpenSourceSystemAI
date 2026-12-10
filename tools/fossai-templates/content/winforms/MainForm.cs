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
        ClientSize = new Size(400, 160);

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
        Controls.Add(label);
        Controls.Add(button);
    }
}
