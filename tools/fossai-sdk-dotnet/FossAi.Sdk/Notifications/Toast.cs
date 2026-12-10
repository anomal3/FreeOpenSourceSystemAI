using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using FossAi.Internal;

namespace FossAi.Notifications
{
    /// <summary>
    /// FossAi desktop notifications: a card in the bottom-right corner.
    /// </summary>
    public static class Toast
    {
        /// <summary>
        /// Shows a notification. In FossAi it is a desktop card; on Windows it is
        /// <see cref="Debug.WriteLine(string)"/> plus a message box, if available.
        /// </summary>
        /// <param name="title">Title (a single line).</param>
        /// <param name="text">Notification text.</param>
        /// <returns><c>true</c> if FossAi showed it; <c>false</c> for the stub or a refusal.</returns>
        public static bool Show(string title, string text)
        {
            title ??= string.Empty;
            text ??= string.Empty;
            if (FossAiRuntime.IsFossAi)
            {
                return Interop.Notify(title, text) > 0;
            }
            Fallback(title, text);
            return false;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static void Fallback(string title, string text)
        {
            Debug.WriteLine("[Toast] " + title + ": " + text);
            try
            {
                // No reference to System.Windows.Forms: the box is looked up by name if the assembly exists.
                var box = Type.GetType("System.Windows.Forms.MessageBox, System.Windows.Forms");
                var show = box?.GetMethod("Show", new[] { typeof(string), typeof(string) });
                show?.Invoke(null, new object[] { text, title });
            }
            catch (Exception)
            {
                // No box - the debug output line remains.
            }
        }
    }
}
