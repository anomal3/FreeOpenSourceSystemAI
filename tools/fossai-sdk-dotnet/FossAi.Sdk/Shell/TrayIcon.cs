using System;

namespace FossAi.Shell
{
    /// <summary>
    /// A program's tray icon. <b>Not supported by the OS yet</b>: the FossAi desktop
    /// has no call for icons of third-party programs, so
    /// <see cref="IsSupported"/> is always <c>false</c> and the icon is not shown
    /// anywhere. The type exists so that a program can be written once and start
    /// showing the icon when the OS learns to (check <see cref="IsSupported"/>).
    /// </summary>
    public sealed class TrayIcon : IDisposable
    {
        private string tooltip;

        /// <summary>Creates an icon with a tooltip.</summary>
        /// <param name="tooltip">Text shown when the pointer hovers over the icon.</param>
        public TrayIcon(string tooltip)
        {
            this.tooltip = tooltip ?? string.Empty;
        }

        /// <summary>Whether this OS can show program icons in the tray.</summary>
        public static bool IsSupported => false;

        /// <summary>Whether the icon is visible on screen (always <c>false</c> for now).</summary>
        public bool IsVisible => false;

        /// <summary>The icon's tooltip.</summary>
        public string Tooltip
        {
            get => tooltip;
            set => tooltip = value ?? string.Empty;
        }

        /// <summary>Raised when the icon is clicked (on an OS that supports icons).</summary>
        public event EventHandler? Click;

        /// <summary>Shows the icon.</summary>
        /// <returns><c>false</c> if the OS cannot show it.</returns>
        public bool Show() => IsSupported;

        /// <summary>Hides the icon.</summary>
        public void Hide()
        {
        }

        /// <summary>Hides the icon and releases resources.</summary>
        public void Dispose() => Hide();

        /// <summary>Raises <see cref="Click"/> (to test your own code without the OS).</summary>
        public void RaiseClick() => Click?.Invoke(this, EventArgs.Empty);
    }
}
