using System;

namespace FossAi.Shell
{
    /// <summary>
    /// Значок программы в трее. <b>Пока не поддерживается ОС</b>: в рабочем
    /// столе FossAi нет вызова для значков чужих программ, поэтому
    /// <see cref="IsSupported"/> всегда <c>false</c>, а значок никуда не
    /// попадает. Тип нужен, чтобы программа писалась один раз и начала
    /// показывать значок, когда ОС научится (проверяйте <see cref="IsSupported"/>).
    /// </summary>
    public sealed class TrayIcon : IDisposable
    {
        private string tooltip;

        /// <summary>Создать значок с подсказкой.</summary>
        /// <param name="tooltip">Подсказка при наведении.</param>
        public TrayIcon(string tooltip)
        {
            this.tooltip = tooltip ?? string.Empty;
        }

        /// <summary>Умеет ли эта ОС показывать значки программ в трее.</summary>
        public static bool IsSupported => false;

        /// <summary>Виден ли значок на экране (сейчас всегда <c>false</c>).</summary>
        public bool IsVisible => false;

        /// <summary>Подсказка значка.</summary>
        public string Tooltip
        {
            get => tooltip;
            set => tooltip = value ?? string.Empty;
        }

        /// <summary>Щелчок по значку (в поддерживающей ОС).</summary>
        public event EventHandler? Click;

        /// <summary>Показать значок. Возвращает <c>false</c>, если ОС не умеет.</summary>
        public bool Show() => IsSupported;

        /// <summary>Убрать значок.</summary>
        public void Hide()
        {
        }

        /// <summary>Убрать значок и освободить ресурсы.</summary>
        public void Dispose() => Hide();

        /// <summary>Вызвать <see cref="Click"/> (для проверки своего кода без ОС).</summary>
        public void RaiseClick() => Click?.Invoke(this, EventArgs.Empty);
    }
}
