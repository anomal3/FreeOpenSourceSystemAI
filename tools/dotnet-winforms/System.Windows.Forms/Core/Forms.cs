// System.Windows.Forms (фаза N6a): Application.Run, Form и её события, дерево
// элементов, рисование через Paint и щелчки мышью поверх окна программы FreeOS.
//
// Цикл сообщений — здесь, на C#: окно и его события даёт среда
// (`FreeOsWindow`), всё остальное — порядок событий, отсечение, кто получил
// щелчок — повторяет WinForms. Порядок проверен образцом `form` против
// настоящего WinForms: Load, Shown, первый Paint после Shown, FormClosing,
// FormClosed.

using System.Collections.Generic;
using System.ComponentModel;
using System.Drawing;
using System.Runtime.CompilerServices;
using System.Threading;

namespace System.Windows.Forms
{
    // Окно программы, как его даёт среда. Номер окна — неотрицательный,
    // отрицательное — отказ.
    internal static partial class FreeOsWindow
    {
        internal const int EventNone = 0;
        internal const int EventKey = 1;
        internal const int EventPointer = 2;
        internal const int EventClose = 3;
        internal const int EventMove = 4;
        internal const int EventLeave = 5;

    }

    [Flags]
    public enum AnchorStyles
    {
        None = 0,
        Top = 1,
        Bottom = 2,
        Left = 4,
        Right = 8,
    }

    public enum DockStyle
    {
        None = 0,
        Top = 1,
        Bottom = 2,
        Left = 3,
        Right = 4,
        Fill = 5,
    }

    public enum HighDpiMode
    {
        DpiUnaware = 0,
        SystemAware = 1,
        PerMonitor = 2,
        PerMonitorV2 = 3,
        DpiUnawareGdiScaled = 4,
    }

    public enum AutoScaleMode
    {
        None = 0,
        Font = 1,
        Dpi = 2,
        Inherit = 3,
    }

    [Flags]
    public enum MouseButtons
    {
        None = 0,
        Left = 0x100000,
        Right = 0x200000,
        Middle = 0x400000,
        XButton1 = 0x800000,
        XButton2 = 0x1000000,
    }

    public enum CloseReason
    {
        None = 0,
        WindowsShutDown = 1,
        MdiFormClosing = 2,
        UserClosing = 3,
        TaskManagerClosing = 4,
        FormOwnerClosing = 5,
        ApplicationExitCall = 6,
    }

    public enum FormStartPosition
    {
        Manual = 0,
        CenterScreen = 1,
        WindowsDefaultLocation = 2,
        WindowsDefaultBounds = 3,
        CenterParent = 4,
    }

    public enum FormBorderStyle
    {
        None = 0,
        FixedSingle = 1,
        Fixed3D = 2,
        FixedDialog = 3,
        Sizable = 4,
        FixedToolWindow = 5,
        SizableToolWindow = 6,
    }

    public class PaintEventArgs : EventArgs, IDisposable
    {
        public PaintEventArgs(Graphics graphics, Rectangle clipRect)
        {
            Graphics = graphics;
            ClipRectangle = clipRect;
        }

        public Graphics Graphics { get; }

        public Rectangle ClipRectangle { get; }

        public void Dispose()
        {
        }
    }

    public delegate void PaintEventHandler(object sender, PaintEventArgs e);

    public class MouseEventArgs : EventArgs
    {
        public MouseEventArgs(MouseButtons button, int clicks, int x, int y, int delta)
        {
            Button = button;
            Clicks = clicks;
            X = x;
            Y = y;
            Delta = delta;
        }

        public MouseButtons Button { get; }

        public int Clicks { get; }

        public int X { get; }

        public int Y { get; }

        public int Delta { get; }

        public Point Location => new Point(X, Y);
    }

    public delegate void MouseEventHandler(object sender, MouseEventArgs e);

    public class KeyPressEventArgs : EventArgs
    {
        public KeyPressEventArgs(char keyChar)
        {
            KeyChar = keyChar;
        }

        public char KeyChar { get; set; }

        public bool Handled { get; set; }
    }

    public delegate void KeyPressEventHandler(object sender, KeyPressEventArgs e);

    public class ControlEventArgs : EventArgs
    {
        public ControlEventArgs(Control control)
        {
            Control = control;
        }

        public Control Control { get; }
    }

    public delegate void ControlEventHandler(object sender, ControlEventArgs e);

    public class FormClosingEventArgs : CancelEventArgs
    {
        public FormClosingEventArgs(CloseReason closeReason, bool cancel)
            : base(cancel)
        {
            CloseReason = closeReason;
        }

        public CloseReason CloseReason { get; }
    }

    public delegate void FormClosingEventHandler(object sender, FormClosingEventArgs e);

    public class FormClosedEventArgs : EventArgs
    {
        public FormClosedEventArgs(CloseReason closeReason)
        {
            CloseReason = closeReason;
        }

        public CloseReason CloseReason { get; }
    }

    public delegate void FormClosedEventHandler(object sender, FormClosedEventArgs e);

    public static class Application
    {
        private static readonly List<Form> openForms = new List<Form>();
        private static readonly Queue<Action> posted = new Queue<Action>();

        // Включённые таймеры (фаза N7c) и стопка модальных форм: ввод получает
        // только верхняя из них.
        private static readonly List<Timer> timers = new List<Timer>();
        private static readonly List<Form> modal = new List<Form>();

        // Сколько спать, когда делать нечего (22.12, CoreCLR): событий окон стол не
        // будит, поэтому цикл опрашивает их - 10 мс в первую секунду после ввода, 20 мс
        // до десяти секунд, затем 50 мс (как диспетчер Avalonia.FossAi).
        private static long lastBusy;

        private static int IdleSleep()
        {
            long quiet = Environment.TickCount64 - lastBusy;
            return quiet < 1000 ? 10 : quiet < 10000 ? 20 : 50;
        }

        public static void EnableVisualStyles()
        {
        }

        public static void SetCompatibleTextRenderingDefault(bool defaultValue)
        {
        }

        // Режим процесса (22.12, CoreCLR): решает, знает ли программа о масштабе стола
        // (FossAi.WinForms.Dpi). Как у WinForms: менять можно до первого окна.
        private static HighDpiMode highDpiMode = HighDpiMode.DpiUnaware;
        private static bool windowShown;

        public static HighDpiMode HighDpiMode => highDpiMode;

        public static bool SetHighDpiMode(HighDpiMode highDpiMode)
        {
            if (windowShown)
            {
                return false;
            }
            Application.highDpiMode = highDpiMode;
            return true;
        }

        internal static void WindowShown() => windowShown = true;

        // Отложенное из любого потока (Control.BeginInvoke, продолжения await).
        internal static void Post(Action action)
        {
            lock (posted)
            {
                posted.Enqueue(action);
            }
        }

        private static bool TakePosted(out Action action)
        {
            lock (posted)
            {
                if (posted.Count > 0)
                {
                    action = posted.Dequeue();
                    return true;
                }
            }
            action = null;
            return false;
        }

        // Продолжения async-методов возвращаются в поток форм, как у
        // WindowsFormsSynchronizationContext.
        private sealed class FormsSynchronizationContext : SynchronizationContext
        {
            public override void Post(SendOrPostCallback d, object state) => Application.Post(() => d(state));

            public override void Send(SendOrPostCallback d, object state)
            {
                if (Thread.CurrentThread == uiThread)
                {
                    d(state);
                    return;
                }
                using var done = new ManualResetEventSlim(false);
                Exception failure = null;
                Application.Post(() =>
                {
                    try
                    {
                        d(state);
                    }
                    catch (Exception e)
                    {
                        failure = e;
                    }
                    finally
                    {
                        done.Set();
                    }
                });
                done.Wait();
                if (failure != null)
                {
                    throw failure;
                }
            }

            public override SynchronizationContext CreateCopy() => this;
        }

        private static Thread uiThread;

        internal static void EnsureContext()
        {
            if (uiThread == null)
            {
                uiThread = Thread.CurrentThread;
            }
            if (!(SynchronizationContext.Current is FormsSynchronizationContext))
            {
                SynchronizationContext.SetSynchronizationContext(new FormsSynchronizationContext());
            }
        }

        internal static bool OnUiThread => uiThread == null || Thread.CurrentThread == uiThread;

        public static void Run(Form mainForm)
        {
            if (mainForm == null)
            {
                throw new ArgumentNullException("mainForm");
            }
            if (mainForm.IsDisposed)
            {
                throw new ObjectDisposedException("Form");
            }
            EnsureContext();
            mainForm.Show();
            while (!mainForm.IsDisposed)
            {
                if (!DoEventsOnce())
                {
                    Thread.Sleep(IdleSleep());
                }
            }
            lock (posted)
            {
                posted.Clear();
            }
        }

        public static void DoEvents() => DoEventsOnce();

        // Один оборот цикла: отложенное, таймеры, события окон, перерисовка.
        // `false` — делать было нечего.
        private static bool DoEventsOnce()
        {
            bool busy = false;
            // Отложенное и продолжения async-методов (контекст синхронизации форм):
            // обработчик, дошедший до await, продолжается отсюда, между событиями.
            while (TakePosted(out Action action))
            {
                action();
                busy = true;
            }
            if (timers.Count > 0)
            {
                // Копия: обработчик тика вправе остановить и запустить таймеры.
                Timer[] due = timers.ToArray();
                long now = NowMs();
                for (int i = 0; i < due.Length; i++)
                {
                    if (due[i].FireIfDue(now))
                    {
                        busy = true;
                    }
                }
            }
            for (int i = openForms.Count - 1; i >= 0; i--)
            {
                if (i >= openForms.Count)
                {
                    continue;
                }
                Form form = openForms[i];
                // Под модальным окном форма рисуется, но ввода не получает:
                // её события выбираются и выбрасываются.
                bool blocked = modal.Count > 0 && modal[modal.Count - 1] != form;
                while (blocked ? form.DiscardEvent() : form.PumpEvent())
                {
                    busy = true;
                }
            }
            for (int i = openForms.Count - 1; i >= 0; i--)
            {
                if (i < openForms.Count && openForms[i].PaintIfNeeded())
                {
                    busy = true;
                }
            }
            if (busy)
            {
                lastBusy = Environment.TickCount64;
            }
            return busy;
        }

        public static void Exit()
        {
            for (int i = openForms.Count - 1; i >= 0; i--)
            {
                if (i < openForms.Count)
                {
                    openForms[i].CloseFor(CloseReason.ApplicationExitCall);
                }
            }
        }

        internal static void Opened(Form form) => openForms.Add(form);

        internal static void Closed(Form form) => openForms.Remove(form);

        internal static long NowMs() => Environment.TickCount64;

        internal static void AddTimer(Timer timer)
        {
            if (!timers.Contains(timer))
            {
                timers.Add(timer);
            }
        }

        internal static void RemoveTimer(Timer timer) => timers.Remove(timer);

        internal static bool IsModal(Form form) => modal.Contains(form);

        // Форма, над которой встанет системное окно выбора файла (20.11):
        // верхняя модальная, иначе последняя открытая.
        internal static Form DialogOwner()
        {
            for (int i = modal.Count - 1; i >= 0; i--)
            {
                if (modal[i] != null && !modal[i].IsDisposed)
                {
                    return modal[i];
                }
            }
            for (int i = openForms.Count - 1; i >= 0; i--)
            {
                if (!openForms[i].IsDisposed)
                {
                    return openForms[i];
                }
            }
            return null;
        }

        // Системное окно выбора файла (20.11, `/bin/filedlg`): отдельное окно
        // стола, модальное к форме `owner`. Пока оно открыто, формы рисуются,
        // но ввода не получают (null на вершине `modal` — «ничья»); путь или
        // null — отмена.
        internal static string RunFileDialog(string request, Form owner)
        {
            int handle = FreeOsFileDialog.Start(request, owner != null ? owner.WindowHandle : -1);
            if (handle < 0)
            {
                return null;
            }
            modal.Add(null);
            try
            {
                while (true)
                {
                    int state = FreeOsFileDialog.Poll(handle, out string path);
                    if (state == 1)
                    {
                        return path;
                    }
                    if (state == 2)
                    {
                        return null;
                    }
                    if (!DoEventsOnce())
                    {
                        Thread.Sleep(IdleSleep());
                    }
                }
            }
            finally
            {
                modal.Remove(null);
            }
        }

        // Свой цикл событий для ShowDialog: пока форма открыта. Кнопка с
        // DialogResult закрывает её после обработчика, как в WinForms; отказ в
        // FormClosing возвращает DialogResult к None.
        internal static void RunModal(Form form)
        {
            modal.Add(form);
            try
            {
                while (!form.IsDisposed)
                {
                    bool busy = DoEventsOnce();
                    if (!form.IsDisposed && form.DialogResult != DialogResult.None)
                    {
                        form.CloseFor(CloseReason.None);
                        if (!form.IsDisposed)
                        {
                            form.DialogResult = DialogResult.None;
                        }
                        continue;
                    }
                    if (!busy)
                    {
                        Thread.Sleep(IdleSleep());
                    }
                }
            }
            finally
            {
                modal.Remove(form);
            }
        }
    }

    // Сообщение окна (фаза N7h). Сообщений Windows у FreeOS нет; структура нужна
    // подписи ProcessCmdKey, которую программы переопределяют.
    public struct Message
    {
        public int Msg { get; set; }

        public static Message Create(IntPtr hWnd, int msg, IntPtr wparam, IntPtr lparam)
        {
            var message = new Message();
            message.Msg = msg;
            return message;
        }
    }

    public class Control : Component, IWin32Window
    {
        private static readonly Font defaultFont = new Font("Segoe UI", 9F);

        private string text = string.Empty;
        private int x;
        private int y;
        private int width;
        private int height;
        private Color backColor;
        private Color foreColor;
        private Font font;
        private int layoutSuspended;

        // Раскладка (фаза N7d). Расстояния до правого и нижнего края родителя
        // запоминаются, когда место задаёт код, а не раскладка: так делает
        // WinForms, и элемент, поставленный кодом, не уезжает при следующей
        // раскладке.
        private AnchorStyles anchor = AnchorStyles.Top | AnchorStyles.Left;
        private DockStyle dock = DockStyle.None;
        private int anchorRight;
        private int anchorBottom;

        public Control()
        {
            Controls = new ControlCollection(this);
            // Флаг, а не свойство: свойство зовёт SetVisibleCore, а у формы это
            // показ окна, которого из базового конструктора быть не должно.
            VisibleState = true;
            Enabled = true;
            Size = DefaultSize;
        }

        public static Font DefaultFont => defaultFont;

        protected virtual Size DefaultSize => Size.Empty;

        public Control Parent { get; private set; }

        public ControlCollection Controls { get; }

        public string Name { get; set; } = string.Empty;

        public int TabIndex { get; set; }

        public bool TabStop { get; set; } = true;

        public object Tag { get; set; }

        public bool Enabled { get; set; }

        public virtual bool AutoSize { get; set; }

        public bool IsDisposed => disposedControl;

        private bool disposedControl;

        // Масштаб стола (22.12, FossAi.WinForms.Dpi): DPI, которое видит программа.
        public int DeviceDpi => FossAi.WinForms.Dpi.DeviceDpi;

        public int LogicalToDeviceUnits(int value) => (int)Math.Round(value * (double)DeviceDpi / 96);

        public Size LogicalToDeviceUnits(Size value) => new Size(LogicalToDeviceUnits(value.Width), LogicalToDeviceUnits(value.Height));

        public void Scale(SizeF factor) => ScaleTree(factor.Width, factor.Height);

        // Места и размеры элемента и всех потомков в factor раз - как
        // ContainerControl.PerformAutoScale: сначала свой размер (раскладка потомков
        // отложена), потом потомки, и только затем раскладка - расстояния Anchor
        // запомнены уже в новом масштабе, ничего не сдвигается дважды.
        internal void ScaleTree(float fx, float fy)
        {
            layoutSuspended++;
            try
            {
                int w = AutoSize && Parent != null ? width : (int)Math.Round(width * fx);
                int h = AutoSize && Parent != null ? height : (int)Math.Round(height * fy);
                int nx = Parent != null ? (int)Math.Round(x * fx) : x;
                int ny = Parent != null ? (int)Math.Round(y * fy) : y;
                Place(nx, ny, w, h);
                RememberAnchor();
                for (int i = 0; i < Controls.Count; i++)
                {
                    Controls[i].ScaleTree(fx, fy);
                }
            }
            finally
            {
                layoutSuspended--;
            }
            for (int i = 0; i < Controls.Count; i++)
            {
                Controls[i].RememberAnchor();
            }
            LayoutChildren();
        }

        internal bool VisibleState { get; set; }

        public bool Visible
        {
            get => VisibleState && (Parent == null || Parent.Visible);
            set
            {
                if (VisibleState != value)
                {
                    SetVisibleCore(value);
                }
            }
        }

        protected virtual void SetVisibleCore(bool value)
        {
            VisibleState = value;
            Invalidate();
            // Скрытый элемент места в раскладке родителя не занимает.
            if (Parent != null)
            {
                Parent.PerformLayout();
            }
        }

        public virtual string Text
        {
            get => text;
            set
            {
                value = value ?? string.Empty;
                if (text == value)
                {
                    return;
                }
                text = value;
                OnTextChanged(EventArgs.Empty);
                Invalidate();
            }
        }

        public Color BackColor
        {
            get
            {
                if (!backColor.IsEmpty)
                {
                    return backColor;
                }
                return AmbientBackColor;
            }
            set
            {
                backColor = value;
                Invalidate();
            }
        }

        public Color ForeColor
        {
            get
            {
                if (!foreColor.IsEmpty)
                {
                    return foreColor;
                }
                return Parent != null ? Parent.ForeColor : SystemColors.ControlText;
            }
            set
            {
                foreColor = value;
                Invalidate();
            }
        }

        public Font Font
        {
            get => font ?? (Parent != null ? Parent.Font : defaultFont);
            set
            {
                font = value;
                Invalidate();
            }
        }

        public int Left
        {
            get => x;
            set => SetBounds(value, y, width, height);
        }

        public int Top
        {
            get => y;
            set => SetBounds(x, value, width, height);
        }

        public int Width
        {
            get => width;
            set => SetBounds(x, y, value, height);
        }

        public int Height
        {
            get => height;
            set => SetBounds(x, y, width, value);
        }

        public int Right => x + width;

        public int Bottom => y + height;

        public Point Location
        {
            get => new Point(x, y);
            set => SetBounds(value.X, value.Y, width, height);
        }

        public Size Size
        {
            get => new Size(width, height);
            set => SetBounds(x, y, value.Width, value.Height);
        }

        public Rectangle Bounds
        {
            get => new Rectangle(x, y, width, height);
            set => SetBounds(value.X, value.Y, value.Width, value.Height);
        }

        public virtual Size ClientSize
        {
            get => new Size(width, height);
            set => SetBounds(x, y, value.Width, value.Height);
        }

        public Rectangle ClientRectangle => new Rectangle(0, 0, ClientSize.Width, ClientSize.Height);

        public virtual Rectangle DisplayRectangle => ClientRectangle;

        // Поля внутри элемента (фаза N7f). Раскладка их пока не учитывает:
        // дизайнер ставит их страницам вкладок, а страницы ставит TabControl.
        public Padding Padding { get; set; }

        // Место, заданное кодом: раскладка родителя это запоминает.
        public void SetBounds(int x, int y, int width, int height)
        {
            Place(x, y, width, height);
            RememberAnchor();
            if (dock != DockStyle.None && Parent != null)
            {
                Parent.PerformLayout();
            }
        }

        public virtual AnchorStyles Anchor
        {
            get => anchor;
            set
            {
                anchor = value;
                dock = DockStyle.None;
                RememberAnchor();
            }
        }

        public virtual DockStyle Dock
        {
            get => dock;
            set
            {
                if (dock == value)
                {
                    return;
                }
                dock = value;
                if (value != DockStyle.None)
                {
                    anchor = AnchorStyles.Top | AnchorStyles.Left;
                }
                if (Parent != null)
                {
                    Parent.PerformLayout();
                }
            }
        }

        // Какой размер элемент согласен принять: меню, например, само знает свою
        // высоту.
        internal virtual Size ConstrainSize(int width, int height) => new Size(width, height);

        // После смены места, до Resize: у формы здесь растёт окно.
        internal virtual void OnBoundsChanged(bool resized)
        {
        }

        // Место от раскладки: расстояния для Anchor не пересчитываются.
        internal void Place(int x, int y, int width, int height)
        {
            Size size = ConstrainSize(Math.Max(0, width), Math.Max(0, height));
            width = size.Width;
            height = size.Height;
            if (this.x == x && this.y == y && this.width == width && this.height == height)
            {
                return;
            }
            bool resized = this.width != width || this.height != height;
            this.x = x;
            this.y = y;
            this.width = width;
            this.height = height;
            OnBoundsChanged(resized);
            if (resized)
            {
                // Как в WinForms: сначала раскладка потомков, потом Resize.
                LayoutChildren();
                OnResize(EventArgs.Empty);
            }
            Invalidate();
        }

        internal void RememberAnchor()
        {
            if (Parent == null)
            {
                return;
            }
            Size area = Parent.ClientSize;
            anchorRight = area.Width - x - width;
            anchorBottom = area.Height - y - height;
        }

        // Dock — в обратном порядке Controls, от краёв к середине; остальные
        // держат запомненные расстояния до краёв, к которым привязаны.
        internal void LayoutChildren()
        {
            if (layoutSuspended > 0 || Controls.Count == 0)
            {
                return;
            }
            Size area = ClientSize;
            int left = 0;
            int top = 0;
            int right = area.Width;
            int bottom = area.Height;
            for (int i = Controls.Count - 1; i >= 0; i--)
            {
                Control child = Controls[i];
                if (!child.VisibleState)
                {
                    continue;
                }
                switch (child.dock)
                {
                    case DockStyle.Top:
                        child.Place(left, top, right - left, child.height);
                        top += child.height;
                        break;
                    case DockStyle.Bottom:
                        child.Place(left, bottom - child.ConstrainSize(right - left, child.height).Height, right - left, child.height);
                        bottom -= child.height;
                        break;
                    case DockStyle.Left:
                        child.Place(left, top, child.width, bottom - top);
                        left += child.width;
                        break;
                    case DockStyle.Right:
                        child.Place(right - child.width, top, child.width, bottom - top);
                        right -= child.width;
                        break;
                    case DockStyle.Fill:
                        child.Place(left, top, right - left, bottom - top);
                        break;
                    default:
                        int nx = child.x;
                        int ny = child.y;
                        int nw = child.width;
                        int nh = child.height;
                        if ((child.anchor & AnchorStyles.Right) != 0)
                        {
                            if ((child.anchor & AnchorStyles.Left) != 0)
                            {
                                nw = area.Width - child.anchorRight - nx;
                            }
                            else
                            {
                                nx = area.Width - child.anchorRight - nw;
                            }
                        }
                        if ((child.anchor & AnchorStyles.Bottom) != 0)
                        {
                            if ((child.anchor & AnchorStyles.Top) != 0)
                            {
                                nh = area.Height - child.anchorBottom - ny;
                            }
                            else
                            {
                                ny = area.Height - child.anchorBottom - nh;
                            }
                        }
                        child.Place(nx, ny, nw, nh);
                        break;
                }
            }
        }

        public event EventHandler Click;

        public event EventHandler TextChanged;

        public event EventHandler Resize;

        public event MouseEventHandler MouseClick;

        public event MouseEventHandler MouseDown;

        public event MouseEventHandler MouseUp;

        public event PaintEventHandler Paint;

        public event KeyPressEventHandler KeyPress;

        protected virtual void OnClick(EventArgs e) => Click?.Invoke(this, e);

        protected virtual void OnTextChanged(EventArgs e) => TextChanged?.Invoke(this, e);

        protected virtual void OnResize(EventArgs e) => Resize?.Invoke(this, e);

        // Потомок добавлен или убран (фаза N7f): у TabControl так появляются и
        // исчезают страницы.
        public event ControlEventHandler ControlAdded;

        public event ControlEventHandler ControlRemoved;

        protected virtual void OnControlAdded(ControlEventArgs e) => ControlAdded?.Invoke(this, e);

        protected virtual void OnControlRemoved(ControlEventArgs e) => ControlRemoved?.Invoke(this, e);

        protected virtual void OnMouseClick(MouseEventArgs e) => MouseClick?.Invoke(this, e);

        protected virtual void OnMouseDown(MouseEventArgs e) => MouseDown?.Invoke(this, e);

        protected virtual void OnMouseUp(MouseEventArgs e) => MouseUp?.Invoke(this, e);

        protected virtual void OnKeyPress(KeyPressEventArgs e) => KeyPress?.Invoke(this, e);

        protected virtual void OnPaint(PaintEventArgs e) => Paint?.Invoke(this, e);

        protected virtual void OnPaintBackground(PaintEventArgs pevent) => pevent.Graphics.Clear(BackColor);

        public void SuspendLayout() => layoutSuspended++;

        public void ResumeLayout() => ResumeLayout(true);

        public void ResumeLayout(bool performLayout)
        {
            if (layoutSuspended > 0)
            {
                layoutSuspended--;
            }
            if (performLayout && layoutSuspended == 0)
            {
                PerformLayout();
            }
        }

        public void PerformLayout() => LayoutChildren();

        // Левый верхний угол элемента в точках окна формы.
        internal Point OriginInForm()
        {
            int ox = 0;
            int oy = 0;
            Control control = this;
            while (control != null && !(control is Form))
            {
                ox += control.x;
                oy += control.y;
                control = control.Parent;
            }
            return new Point(ox, oy);
        }

        public Form FindForm()
        {
            Control control = this;
            while (control != null && !(control is Form))
            {
                control = control.Parent;
            }
            return (Form)control;
        }

        public void Invalidate()
        {
            Form form = FindForm();
            if (form != null)
            {
                form.NeedsPaint = true;
            }
        }

        public void Invalidate(Rectangle rc) => Invalidate();

        // Нарисовать отложенное сейчас, не дожидаясь цикла.
        public void Update()
        {
            // Не `?.`: условный вызов метода, возвращающего bool, компилятор
            // собирает через Nullable<bool>, и без его конструктора падает сам
            // (см. память «Ловушки corelib»).
            Form form = FindForm();
            if (form != null)
            {
                form.PaintIfNeeded();
            }
        }

        public virtual void Refresh()
        {
            Invalidate();
            Update();
        }

        public void BringToFront()
        {
            if (Parent != null)
            {
                Parent.Controls.Remove(this);
                Parent.Controls.Insert(0, this);
            }
        }

        // Точка окна → самый верхний видимый потомок под ней.
        internal Control ChildAt(int px, int py, out int localX, out int localY)
        {
            for (int i = 0; i < Controls.Count; i++)
            {
                Control child = Controls[i];
                if (child.VisibleState && child.Bounds.Contains(px, py))
                {
                    return child.ChildAt(px - child.x, py - child.y, out localX, out localY);
                }
            }
            localX = px;
            localY = py;
            return this;
        }

        // Доходит ли до Click щелчок не левой кнопкой (у кнопки — нет).
        internal virtual bool ClicksWithLeftOnly => false;

        // Щелчок в порядке WinForms: MouseDown, Click, MouseClick, MouseUp.
        internal void DeliverClick(MouseButtons button, int localX, int localY)
        {
            if (!Enabled)
            {
                return;
            }
            var args = new MouseEventArgs(button, 1, localX, localY, 0);
            OnMouseDown(args);
            if (button == MouseButtons.Left || !ClicksWithLeftOnly)
            {
                OnClick(EventArgs.Empty);
            }
            OnMouseClick(args);
            OnMouseUp(args);
        }

        // Фон, если его не задали: у большинства элементов — родительский, у
        // поля ввода — белый.
        internal virtual Color AmbientBackColor => Parent != null ? Parent.BackColor : SystemColors.Control;

        // Всплывающее поверх формы (фазы N7b, N7d) — открытый выпадающий список
        // или меню. Координаты — в точках окна формы; форма рисует его после
        // всех элементов и отдаёт ему щелчок первым.
        internal virtual Rectangle PopupBounds => Rectangle.Empty;

        internal virtual void PaintPopup(int window)
        {
        }

        internal virtual void ClickPopup(int x, int y)
        {
        }

        // Клавиша, пока всплывающее открыто. `true` — разобрана.
        internal virtual bool KeyPopup(Keys key) => false;

        internal virtual void ClosePopup()
        {
        }

        // Указатель над всплывающим (фаза N7h): меню выбирает строку под ним.
        internal virtual void HoverPopup(int x, int y)
        {
        }

        // Забирает ли всплывающее ввод. Подсказка — нет: щелчок и клавиша её
        // убирают и идут форме дальше.
        internal virtual bool PopupTakesInput => true;

        // Фаза N7a: фокус. Принимают его только элементы, которые умеют ввод.
        internal virtual bool Selectable => false;

        public bool CanFocus => Selectable && Enabled && Visible;

        public bool CanSelect => CanFocus;

        public bool Focused
        {
            get
            {
                Form form = FindForm();
                return form != null && form.ActiveControl == this;
            }
        }

        public bool ContainsFocus => Focused;

        public bool Focus()
        {
            Form form = FindForm();
            if (form == null || !CanFocus)
            {
                return false;
            }
            form.ActiveControl = this;
            return form.ActiveControl == this;
        }

        public void Select() => Focus();

        // Своих окон Windows у элементов нет, номер окна FreeOS — дело формы.
        // Свойство нужно программе, чтобы передать элемент как IWin32Window.
        public IntPtr Handle => default(IntPtr);

        // Фаза N7h — путь клавиши, как у WinForms (Control.PreProcessMessage):
        // сначала сочетания (ProcessCmdKey), потом — если элемент не берёт
        // клавишу себе (IsInputKey) — клавиши диалога (ProcessDialogKey): Tab,
        // стрелки, Enter и Escape у формы. Не разобранное никем достаётся
        // элементу в фокусе событиями KeyDown и KeyPress.
        protected virtual bool IsInputKey(Keys keyData) => false;

        // Стрелки, Home, End и листание без Alt — их поля, списки и ползунки
        // разбирают сами.
        internal static bool IsNavigationKey(Keys keyData)
        {
            if ((keyData & Keys.Alt) != Keys.None)
            {
                return false;
            }
            switch (keyData & Keys.KeyCode)
            {
                case Keys.Left:
                case Keys.Right:
                case Keys.Up:
                case Keys.Down:
                case Keys.Home:
                case Keys.End:
                case Keys.PageUp:
                case Keys.PageDown:
                    return true;
                default:
                    return false;
            }
        }

        protected virtual bool ProcessDialogKey(Keys keyData) => Parent != null && Parent.ProcessDialogKey(keyData);

        protected virtual bool ProcessCmdKey(ref Message msg, Keys keyData) => Parent != null && Parent.ProcessCmdKey(ref msg, keyData);

        // Для формы: чужие protected-члены зовут только отсюда.
        internal bool IsInputKeyFor(Keys keyData) => IsInputKey(keyData);

        internal bool DialogKeyFor(Keys keyData) => ProcessDialogKey(keyData);

        internal bool CmdKeyFor(ref Message msg, Keys keyData) => ProcessCmdKey(ref msg, keyData);

        // Следующий элемент в порядке Tab (фаза N7h) — правило WinForms дословно:
        // TabIndex, при равных — порядок в Controls; вглубь контейнеров, кроме
        // тех, что сами управляют фокусом (ContainerControl — поле со стрелками
        // внутрь себя не пускает).
        public bool SelectNextControl(Control ctl, bool forward, bool tabStopOnly, bool nested, bool wrap)
        {
            if (!Contains(ctl) || (!nested && ctl.Parent != this))
            {
                ctl = null;
            }
            bool alreadyWrapped = false;
            Control start = ctl;
            do
            {
                ctl = GetNextControl(ctl, forward);
                if (ctl == null)
                {
                    if (!wrap)
                    {
                        break;
                    }
                    if (alreadyWrapped)
                    {
                        return false;
                    }
                    alreadyWrapped = true;
                }
                else if (ctl.CanSelect && (!tabStopOnly || ctl.TabStop) && (nested || ctl.Parent == this) && !(ctl.Parent is ToolStrip))
                {
                    ctl.Focus();
                    return true;
                }
            }
            while (ctl != start);
            return false;
        }

        public Control GetNextControl(Control ctl, bool forward)
        {
            if (!Contains(ctl))
            {
                ctl = this;
            }
            if (forward)
            {
                if (ctl.Controls.Count > 0 && (ctl == this || !(ctl is ContainerControl)))
                {
                    Control first = ctl.FirstInTabOrder(true);
                    if (first != null)
                    {
                        return first;
                    }
                }
                while (ctl != this)
                {
                    int targetIndex = ctl.TabIndex;
                    bool hitCtl = false;
                    Control found = null;
                    Control parent = ctl.Parent;
                    for (int c = 0; c < parent.Controls.Count; c++)
                    {
                        Control candidate = parent.Controls[c];
                        if (candidate == ctl)
                        {
                            hitCtl = true;
                        }
                        else if (candidate.TabIndex >= targetIndex && (found == null || found.TabIndex > candidate.TabIndex) && (candidate.TabIndex != targetIndex || hitCtl))
                        {
                            found = candidate;
                        }
                    }
                    if (found != null)
                    {
                        return found;
                    }
                    ctl = ctl.Parent;
                }
            }
            else
            {
                if (ctl != this)
                {
                    int targetIndex = ctl.TabIndex;
                    bool hitCtl = false;
                    Control found = null;
                    Control parent = ctl.Parent;
                    for (int c = parent.Controls.Count - 1; c >= 0; c--)
                    {
                        Control candidate = parent.Controls[c];
                        if (candidate == ctl)
                        {
                            hitCtl = true;
                        }
                        else if (candidate.TabIndex <= targetIndex && (found == null || found.TabIndex < candidate.TabIndex) && (candidate.TabIndex != targetIndex || hitCtl))
                        {
                            found = candidate;
                        }
                    }
                    if (found != null)
                    {
                        ctl = found;
                    }
                    else
                    {
                        return parent == this ? null : parent;
                    }
                }
                while (ctl.Controls.Count > 0 && (ctl == this || !(ctl is ContainerControl)))
                {
                    Control last = ctl.FirstInTabOrder(false);
                    if (last == null)
                    {
                        break;
                    }
                    ctl = last;
                }
            }
            return ctl == this ? null : ctl;
        }

        // Первый по TabIndex потомок вперёд, последний — назад.
        private Control FirstInTabOrder(bool forward)
        {
            Control found = null;
            if (forward)
            {
                for (int c = 0; c < Controls.Count; c++)
                {
                    if (found == null || found.TabIndex > Controls[c].TabIndex)
                    {
                        found = Controls[c];
                    }
                }
            }
            else
            {
                for (int c = Controls.Count - 1; c >= 0; c--)
                {
                    if (found == null || found.TabIndex < Controls[c].TabIndex)
                    {
                        found = Controls[c];
                    }
                }
            }
            return found;
        }

        public bool Contains(Control ctl)
        {
            while (ctl != null)
            {
                ctl = ctl.Parent;
                if (ctl == this)
                {
                    return true;
                }
            }
            return false;
        }

        public event EventHandler Enter;

        public event EventHandler Leave;

        public event EventHandler GotFocus;

        public event EventHandler LostFocus;

        public event KeyEventHandler KeyDown;

        public event KeyEventHandler KeyUp;

        protected virtual void OnEnter(EventArgs e) => Enter?.Invoke(this, e);

        protected virtual void OnLeave(EventArgs e) => Leave?.Invoke(this, e);

        protected virtual void OnGotFocus(EventArgs e) => GotFocus?.Invoke(this, e);

        protected virtual void OnLostFocus(EventArgs e) => LostFocus?.Invoke(this, e);

        protected virtual void OnKeyDown(KeyEventArgs e) => KeyDown?.Invoke(this, e);

        protected virtual void OnKeyUp(KeyEventArgs e) => KeyUp?.Invoke(this, e);

        // Мышь без нажатия (фаза N7h): стол присылает движения над окном, форма
        // находит элемент под указателем и говорит, кого указатель покинул.
        public event EventHandler MouseEnter;

        public event EventHandler MouseLeave;

        public event MouseEventHandler MouseMove;

        protected virtual void OnMouseEnter(EventArgs e) => MouseEnter?.Invoke(this, e);

        protected virtual void OnMouseLeave(EventArgs e) => MouseLeave?.Invoke(this, e);

        protected virtual void OnMouseMove(MouseEventArgs e) => MouseMove?.Invoke(this, e);

        internal void RaiseMouseEnter() => OnMouseEnter(EventArgs.Empty);

        internal void RaiseMouseLeave() => OnMouseLeave(EventArgs.Empty);

        internal void RaiseMouseMove(MouseEventArgs e) => OnMouseMove(e);

        // Проверка при уходе фокуса (фаза N7h): Validating, затем Validated —
        // после Enter у нового элемента, как в WinForms.
        public bool CausesValidation { get; set; } = true;

        public event CancelEventHandler Validating;

        public event EventHandler Validated;

        protected virtual void OnValidating(CancelEventArgs e) => Validating?.Invoke(this, e);

        protected virtual void OnValidated(EventArgs e) => Validated?.Invoke(this, e);

        // Что элемент делает с набранным, когда фокус ушёл: поле со стрелками
        // разбирает число.
        internal virtual void FocusLeft()
        {
        }

        internal void RaiseValidation()
        {
            FocusLeft();
            if (!CausesValidation)
            {
                return;
            }
            var args = new CancelEventArgs();
            OnValidating(args);
            if (!args.Cancel)
            {
                OnValidated(EventArgs.Empty);
            }
        }

        // Кнопки мыши и модификаторы в эту минуту, как у WinForms. Среда знает
        // их только на время разбора события — и этого хватает: спрашивают их
        // обработчики этого самого события.
        internal static MouseButtons PressedButtons;

        internal static Keys PressedModifiers;

        public static MouseButtons MouseButtons => PressedButtons;

        public static Keys ModifierKeys => PressedModifiers;

        // Для ContainerControl: чужие protected-члены зовут только отсюда.
        internal void RaiseFocus(bool entering)
        {
            if (entering)
            {
                OnEnter(EventArgs.Empty);
                OnGotFocus(EventArgs.Empty);
            }
            else
            {
                OnLeave(EventArgs.Empty);
                OnLostFocus(EventArgs.Empty);
            }
            Invalidate();
        }

        // Клавиша стола: KeyDown, то, что элемент делает с ней сам, KeyPress у
        // символа, ввод символа, KeyUp — порядок WinForms.
        internal void DeliverKey(int code, int mods, int latin)
        {
            if (!Enabled)
            {
                return;
            }
            Keys keys = KeyMap.ToKeys(code, mods, latin);
            var down = new KeyEventArgs(keys);
            OnKeyDown(down);
            if (!down.Handled)
            {
                ProcessKey(down);
            }
            if (!down.SuppressKeyPress && KeyMap.ToChar(code, mods, out char c))
            {
                var press = new KeyPressEventArgs(c);
                OnKeyPress(press);
                if (!press.Handled)
                {
                    ProcessChar(press.KeyChar);
                }
            }
            OnKeyUp(new KeyEventArgs(keys));
        }

        internal virtual void ProcessKey(KeyEventArgs e)
        {
        }

        internal virtual void ProcessChar(char c)
        {
        }

        // Первый в порядке Tab элемент с остановкой Tab — как при показе формы в
        // WinForms (SelectNextControl(null, true, true, true, false)). До фазы
        // N7h здесь сравнивался TabIndex вложенного элемента с TabIndex
        // элементов формы, и переключатель с TabIndex 0 внутри группы с
        // TabIndex 3 получал фокус раньше поля с TabIndex 1 — образец `keys`
        // это и поймал.
        internal Control FirstFocusable()
        {
            Control ctl = null;
            while (true)
            {
                ctl = GetNextControl(ctl, true);
                if (ctl == null)
                {
                    return null;
                }
                if (ctl.CanSelect && ctl.TabStop && !(ctl.Parent is ToolStrip))
                {
                    return ctl;
                }
            }
        }

        // Фон, Paint и потомки снизу вверх: первый в Controls — самый верхний.
        internal void PaintTree(int window, int originX, int originY, Rectangle visible)
        {
            Rectangle area = Rectangle.Intersect(visible, new Rectangle(originX, originY, ClientSize.Width, ClientSize.Height));
            if (area.Width <= 0 || area.Height <= 0)
            {
                return;
            }
            var graphics = new Graphics(window, originX, originY, area);
            var args = new PaintEventArgs(graphics, new Rectangle(area.X - originX, area.Y - originY, area.Width, area.Height));
            OnPaintBackground(args);
            OnPaint(args);
            for (int i = Controls.Count - 1; i >= 0; i--)
            {
                Control child = Controls[i];
                if (child.VisibleState)
                {
                    child.PaintTree(window, originX + child.x, originY + child.y, area);
                }
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && !disposedControl)
            {
                disposedControl = true;
                for (int i = Controls.Count - 1; i >= 0; i--)
                {
                    Controls[i].Dispose();
                }
            }
            base.Dispose(disposing);
        }

        // База — ArrangedElementCollection, как у WinForms: компилятор берёт
        // `Controls.Count` у неё, а индексатор — у этого класса.
        public class ControlCollection : Layout.ArrangedElementCollection
        {
            private readonly List<Control> items = new List<Control>();

            public ControlCollection(Control owner)
            {
                Owner = owner;
            }

            public Control Owner { get; }

            public override int Count => items.Count;

            public Control this[int index] => items[index];

            public virtual void Add(Control value)
            {
                if (value == null)
                {
                    return;
                }
                value.Parent?.Controls.Remove(value);
                items.Add(value);
                value.Parent = Owner;
                value.RememberAnchor();
                Owner.OnControlAdded(new ControlEventArgs(value));
                Owner.Invalidate();
                Owner.PerformLayout();
            }

            public void AddRange(Control[] controls)
            {
                for (int i = 0; i < controls.Length; i++)
                {
                    Add(controls[i]);
                }
            }

            internal void Insert(int index, Control value)
            {
                items.Insert(index, value);
                value.Parent = Owner;
                Owner.PerformLayout();
            }

            public virtual void Remove(Control value)
            {
                if (value != null && items.Remove(value))
                {
                    value.Parent = null;
                    Owner.OnControlRemoved(new ControlEventArgs(value));
                    Owner.Invalidate();
                    Owner.PerformLayout();
                }
            }

            public bool Contains(Control control) => items.Contains(control);

            public int IndexOf(Control control) => items.IndexOf(control);

            public void Clear()
            {
                for (int i = items.Count - 1; i >= 0; i--)
                {
                    Remove(items[i]);
                }
            }

            public IEnumerator<Control> GetEnumerator() => items.GetEnumerator();
        }
    }

    public class ScrollableControl : Control
    {
        public virtual bool AutoScroll { get; set; }
    }

    public class ContainerControl : ScrollableControl
    {
        public SizeF AutoScaleDimensions { get; set; }

        public AutoScaleMode AutoScaleMode { get; set; } = AutoScaleMode.Inherit;

        private Control active;

        // Смена фокуса: Leave и LostFocus у прежнего, Enter и GotFocus у нового,
        // затем проверка прежнего (фаза N7h) — в этом порядке у WinForms.
        public Control ActiveControl
        {
            get => active;
            set
            {
                if (active == value || (value != null && (!value.CanFocus || !Contains(value))))
                {
                    return;
                }
                Control previous = active;
                active = value;
                if (previous != null)
                {
                    previous.RaiseFocus(false);
                }
                if (value != null)
                {
                    value.RaiseFocus(true);
                }
                if (previous != null && !previous.IsDisposed)
                {
                    previous.RaiseValidation();
                }
            }
        }

        // Tab и стрелки (фаза N7h). Tab — следующий по TabIndex с остановкой Tab
        // во всей форме; стрелка — соседний элемент того же родителя, по кругу и
        // без оглядки на TabStop: так отметка в группе переключателей ходит за
        // стрелкой.
        protected override bool ProcessDialogKey(Keys keyData)
        {
            if ((keyData & (Keys.Alt | Keys.Control)) == Keys.None)
            {
                Keys keyCode = keyData & Keys.KeyCode;
                if (keyCode == Keys.Tab && ProcessTabKey((keyData & Keys.Shift) == Keys.None))
                {
                    return true;
                }
                if ((keyCode == Keys.Left || keyCode == Keys.Right || keyCode == Keys.Up || keyCode == Keys.Down)
                    && ProcessArrowKey(keyCode == Keys.Right || keyCode == Keys.Down))
                {
                    return true;
                }
            }
            return base.ProcessDialogKey(keyData);
        }

        protected virtual bool ProcessTabKey(bool forward) => SelectNextControl(ActiveControl, forward, true, true, false);

        private bool ProcessArrowKey(bool forward)
        {
            Control group = this;
            if (ActiveControl != null)
            {
                group = ActiveControl.Parent;
            }
            return group.SelectNextControl(ActiveControl, forward, false, false, true);
        }
    }

    public class Form : ContainerControl
    {
        private int window = -1;
        private bool closing;
        private bool loaded;

        public Form()
        {
            // Форма появляется только по Show или Application.Run.
            VisibleState = false;
        }

        protected override Size DefaultSize => new Size(300, 300);

        // Номер окна у среды (−1 — окна нет): им системное окно выбора файла
        // называет владельца (20.11).
        internal int WindowHandle => window;

        internal bool NeedsPaint { get; set; }

        // Открытое всплывающее — выпадающий список (N7b) или меню (N7d): чьё
        // оно, см. Control.PopupBounds.
        internal Control Popup { get; set; }

        // Где указатель стоял последним и над каким элементом (фаза N7h).
        internal Point PointerPosition { get; private set; }

        private Control hovered;

        public MenuStrip MainMenuStrip { get; set; }

        // Enter нажимает кнопку по умолчанию — кнопку в фокусе, а без неё
        // AcceptButton; Escape — CancelButton. Как у WinForms.
        protected override bool ProcessDialogKey(Keys keyData)
        {
            if ((keyData & (Keys.Alt | Keys.Control)) == Keys.None)
            {
                Keys keyCode = keyData & Keys.KeyCode;
                if (keyCode == Keys.Enter)
                {
                    IButtonControl button = ActiveControl as IButtonControl;
                    if (button == null)
                    {
                        button = AcceptButton;
                    }
                    if (button != null)
                    {
                        button.PerformClick();
                        return true;
                    }
                }
                else if (keyCode == Keys.Escape && CancelButton != null)
                {
                    CancelButton.PerformClick();
                    return true;
                }
            }
            return base.ProcessDialogKey(keyData);
        }

        // У формы Tab идёт по кругу.
        protected override bool ProcessTabKey(bool forward) => SelectNextControl(ActiveControl, forward, true, true, true);

        // Сочетания пунктов меню (фаза N7h): Ctrl+O нажимает пункт с
        // ShortcutKeys = Control | O, где бы тот ни лежал — хоть во вложенном
        // подменю. Годное сочетание — как у ToolStripManager.IsValidShortcut: с
        // Ctrl или Alt, либо Delete, Insert и F-ряд.
        protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
        {
            if (base.ProcessCmdKey(ref msg, keyData))
            {
                return true;
            }
            return IsValidShortcut(keyData) && ClickShortcut(this, keyData);
        }

        private static bool IsValidShortcut(Keys shortcut)
        {
            Keys keyCode = shortcut & Keys.KeyCode;
            Keys modifiers = shortcut & Keys.Modifiers;
            if (shortcut == Keys.None)
            {
                return false;
            }
            if (keyCode == Keys.Delete || keyCode == Keys.Insert || ((int)keyCode >= (int)Keys.F1 && (int)keyCode <= (int)Keys.F1 + 23))
            {
                return true;
            }
            return modifiers != Keys.None && modifiers != Keys.Shift;
        }

        private static bool ClickShortcut(Control parent, Keys keyData)
        {
            for (int i = 0; i < parent.Controls.Count; i++)
            {
                Control child = parent.Controls[i];
                var strip = child as ToolStrip;
                if (strip != null && ClickShortcut(strip.Items, keyData))
                {
                    return true;
                }
                if (ClickShortcut(child, keyData))
                {
                    return true;
                }
            }
            return false;
        }

        private static bool ClickShortcut(ToolStripItemCollection items, Keys keyData)
        {
            for (int i = 0; i < items.Count; i++)
            {
                var item = items[i] as ToolStripDropDownItem;
                if (item == null)
                {
                    continue;
                }
                var menuItem = item as ToolStripMenuItem;
                if (menuItem != null && menuItem.Enabled && menuItem.ShortcutKeys == keyData && !menuItem.HasDropDownItems)
                {
                    menuItem.PerformClick();
                    return true;
                }
                if (item.HasDropDownItems && ClickShortcut(item.DropDownItems, keyData))
                {
                    return true;
                }
            }
            return false;
        }

        // Путь клавиши до элемента (фаза N7h), как Control.PreProcessMessage у
        // WinForms: открытое всплывающее, сочетания, клавиши диалога. `true` —
        // клавиша разобрана, элементу она не достаётся.
        private bool PreProcessKey(Control focused, Keys key)
        {
            if (Popup != null && Popup.KeyPopup(key))
            {
                return true;
            }
            var message = new Message();
            if (focused.CmdKeyFor(ref message, key))
            {
                return true;
            }
            if (focused.IsInputKeyFor(key))
            {
                return false;
            }
            KeyMap.TabPressed = (key & Keys.KeyCode) == Keys.Tab;
            bool handled = focused.DialogKeyFor(key);
            KeyMap.TabPressed = false;
            return handled;
        }

        // Кто под указателем: прежний получает MouseLeave, новый — MouseEnter,
        // как у WinForms при переходе между окнами элементов.
        private void Hover(Control under)
        {
            if (hovered == under)
            {
                return;
            }
            Control was = hovered;
            hovered = under;
            if (was != null && !was.IsDisposed)
            {
                was.RaiseMouseLeave();
            }
            if (under != null)
            {
                under.RaiseMouseEnter();
            }
        }

        private static MouseButtons ButtonsOf(int code)
        {
            MouseButtons buttons = MouseButtons.None;
            if ((code & 1) != 0)
            {
                buttons |= MouseButtons.Left;
            }
            if ((code & 2) != 0)
            {
                buttons |= MouseButtons.Right;
            }
            return buttons;
        }

        // Диалог (фаза N7c). У модальной формы значение, отличное от None,
        // закрывает её — это проверяет цикл Application.RunModal.
        public DialogResult DialogResult { get; set; }

        public IButtonControl AcceptButton { get; set; }

        public IButtonControl CancelButton { get; set; }

        // Кому отдать фокус при показе вместо первого элемента по TabIndex.
        internal Control PreferredFocus { get; set; }

        public DialogResult ShowDialog() => ShowDialog(null);

        public DialogResult ShowDialog(IWin32Window owner)
        {
            if (Application.IsModal(this))
            {
                throw new InvalidOperationException("Form that is already displayed modally cannot be displayed as a modal dialog box. Close the form before calling showDialog.");
            }
            DialogResult = DialogResult.None;
            Show();
            Application.RunModal(this);
            return DialogResult;
        }

        public FormStartPosition StartPosition { get; set; } = FormStartPosition.WindowsDefaultLocation;

        public FormBorderStyle FormBorderStyle { get; set; } = FormBorderStyle.Sizable;

        public bool MaximizeBox { get; set; } = true;

        public bool MinimizeBox { get; set; } = true;

        public bool ShowInTaskbar { get; set; } = true;

        public event EventHandler Load;

        public event EventHandler Shown;

        public event FormClosingEventHandler FormClosing;

        public event FormClosedEventHandler FormClosed;

        protected virtual void OnLoad(EventArgs e) => Load?.Invoke(this, e);

        protected virtual void OnShown(EventArgs e) => Shown?.Invoke(this, e);

        protected virtual void OnFormClosing(FormClosingEventArgs e) => FormClosing?.Invoke(this, e);

        protected virtual void OnFormClosed(FormClosedEventArgs e) => FormClosed?.Invoke(this, e);

        public void Show() => Visible = true;

        // Первый показ: Load, окно, отложенный Shown — как у WinForms, где Shown
        // приходит сообщением и потому раньше первой перерисовки.
        protected override void SetVisibleCore(bool value)
        {
            if (!value || window >= 0)
            {
                base.SetVisibleCore(value);
                return;
            }
            if (!loaded)
            {
                loaded = true;
                AutoScaleOnShow();
                OnLoad(EventArgs.Empty);
            }
            Application.EnsureContext();
            Application.WindowShown();
            window = FreeOsWindow.Open(Text, ClientSize.Width, ClientSize.Height);
            if (window < 0)
            {
                throw new InvalidOperationException("FreeOS gave the form no window (code " + window + ").");
            }
            Application.Opened(this);
            base.SetVisibleCore(true);
            if (ActiveControl == null)
            {
                ActiveControl = PreferredFocus ?? FirstFocusable();
            }
            Application.Post(() => OnShown(EventArgs.Empty));
        }

        // Автомасштаб (22.12): программа, знающая о масштабе стола (SetHighDpiMode
        // SystemAware и др.), с AutoScaleMode.Dpi или Font получает элементы
        // крупнее в DeviceDpi / 96 раз. AutoScaleDimensions - во что форма
        // нарисована: Dpi - DPI дизайнера (96), Font - средняя ширина и высота
        // шрифта дизайнера (Segoe UI 9 pt при 96 dpi - 7 x 15).
        private void AutoScaleOnShow()
        {
            if (!FossAi.WinForms.Dpi.Aware)
            {
                return;
            }
            SizeF design = AutoScaleDimensions;
            float ts = FossAi.WinForms.Dpi.TextScale;
            float fx, fy;
            switch (AutoScaleMode)
            {
                case AutoScaleMode.Dpi:
                    fx = FossAi.WinForms.Dpi.DeviceDpi / (design.Width > 0 ? design.Width : 96f);
                    fy = FossAi.WinForms.Dpi.DeviceDpi / (design.Height > 0 ? design.Height : 96f);
                    break;
                case AutoScaleMode.Font:
                    fx = design.Width > 0 ? 7f * ts / design.Width : ts;
                    fy = design.Height > 0 ? 15f * ts / design.Height : ts;
                    break;
                default:
                    return;
            }
            if (Math.Abs(fx - 1) < 0.01f && Math.Abs(fy - 1) < 0.01f)
            {
                return;
            }
            var inv = Globalization.CultureInfo.InvariantCulture;
            FreeOsWindow.Log($"form '{Text}' scaled x{fx.ToString("0.##", inv)},{fy.ToString("0.##", inv)} ({AutoScaleMode} {design.Width.ToString(inv)}x{design.Height.ToString(inv)}, {FossAi.WinForms.Dpi.DeviceDpi} dpi)");
            ScaleTree(fx, fy);
        }

        public void Close() => CloseFor(CloseReason.UserClosing);

        internal void CloseFor(CloseReason reason)
        {
            if (closing || IsDisposed)
            {
                return;
            }
            if (window < 0)
            {
                Dispose();
                return;
            }
            // Модальную форму закрыли не кнопкой — как в WinForms, это Cancel.
            if (reason != CloseReason.None && DialogResult == DialogResult.None && Application.IsModal(this))
            {
                DialogResult = DialogResult.Cancel;
            }
            closing = true;
            var args = new FormClosingEventArgs(reason, false);
            OnFormClosing(args);
            if (args.Cancel)
            {
                closing = false;
                return;
            }
            OnFormClosed(new FormClosedEventArgs(reason));
            FreeOsWindow.Close(window);
            window = -1;
            Application.Closed(this);
            VisibleState = false;
            Dispose();
        }

        internal bool PumpEvent()
        {
            if (window < 0)
            {
                return false;
            }
            int kind = FreeOsWindow.NextEvent(window, out int px, out int py, out int code);
            switch (kind)
            {
                case FreeOsWindow.EventNone:
                    return false;
                case FreeOsWindow.EventPointer:
                {
                    PointerPosition = new Point(px, py);
                    if (Popup != null)
                    {
                        // Щелчок во всплывающем разбирает оно само; мимо него и
                        // мимо открывшего его элемента — только закрывает, как в
                        // Windows. Щелчок по самому элементу достаётся элементу.
                        // Подсказка ввода не забирает: она убирается, и щелчок
                        // идёт дальше (фаза N7h).
                        Control owner = Popup;
                        if (!owner.PopupTakesInput)
                        {
                            owner.ClosePopup();
                        }
                        else if (owner.PopupBounds.Contains(px, py))
                        {
                            owner.ClickPopup(px, py);
                            return true;
                        }
                        else
                        {
                            Point origin = owner.OriginInForm();
                            if (!new Rectangle(origin.X, origin.Y, owner.Width, owner.Height).Contains(px, py))
                            {
                                owner.ClosePopup();
                                return true;
                            }
                        }
                    }
                    Control target = ChildAt(px, py, out int localX, out int localY);
                    MouseButtons button = code == 2 ? MouseButtons.Right : MouseButtons.Left;
                    // Кнопка «нажата» на всё время разбора: переключатель,
                    // получивший фокус щелчком, узнаёт по MouseButtons, что в
                    // него вошли не стрелкой (фаза N7h).
                    PressedButtons = button;
                    // Фокус переходит при нажатии, до MouseDown, как в WinForms.
                    if (target.CanFocus)
                    {
                        ActiveControl = target;
                    }
                    target.DeliverClick(button, localX, localY);
                    PressedButtons = MouseButtons.None;
                    return true;
                }
                case FreeOsWindow.EventKey:
                {
                    // У клавиши `px` — модификаторы, `py` — латинская буква.
                    Control focused = ActiveControl != null && ActiveControl.CanFocus ? ActiveControl : this;
                    Keys key = KeyMap.ToKeys(code, px, py);
                    PressedModifiers = key & Keys.Modifiers;
                    if (!PreProcessKey(focused, key))
                    {
                        focused.DeliverKey(code, px, py);
                    }
                    PressedModifiers = Keys.None;
                    return true;
                }
                case FreeOsWindow.EventMove:
                {
                    PointerPosition = new Point(px, py);
                    PressedButtons = ButtonsOf(code);
                    if (Popup != null && Popup.PopupTakesInput && Popup.PopupBounds.Contains(px, py))
                    {
                        // Всплывающее — своё окно у Windows: элемент под ним
                        // указатель потерял.
                        Hover(null);
                        Popup.HoverPopup(px, py);
                    }
                    else
                    {
                        Control under = ChildAt(px, py, out int moveX, out int moveY);
                        Hover(under);
                        under.RaiseMouseMove(new MouseEventArgs(PressedButtons, 0, moveX, moveY, 0));
                    }
                    PressedButtons = MouseButtons.None;
                    return true;
                }
                case FreeOsWindow.EventLeave:
                    Hover(null);
                    return true;
                case FreeOsWindow.EventClose:
                    CloseFor(CloseReason.UserClosing);
                    return true;
                default:
                    return true;
            }
        }

        // Форма под модальным окном: событие выбрано и выброшено.
        internal bool DiscardEvent()
        {
            return window >= 0 && FreeOsWindow.NextEvent(window, out int px, out int py, out int code) != FreeOsWindow.EventNone;
        }

        internal bool PaintIfNeeded()
        {
            if (!NeedsPaint || window < 0 || !VisibleState)
            {
                return false;
            }
            NeedsPaint = false;
            PaintTree(window, 0, 0, new Rectangle(0, 0, ClientSize.Width, ClientSize.Height));
            if (Popup != null)
            {
                Popup.PaintPopup(window);
            }
            FreeOsWindow.Present(window);
            return true;
        }

        // Форма выросла или сжалась из кода — окно FreeOS меняет размер вместе
        // с ней (фаза N7d).
        internal override void OnBoundsChanged(bool resized)
        {
            if (resized && window >= 0)
            {
                FreeOsWindow.Resize(window, Width, Height);
                NeedsPaint = true;
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && window >= 0)
            {
                FreeOsWindow.Close(window);
                Application.Closed(this);
                window = -1;
            }
            base.Dispose(disposing);
        }
    }
}
