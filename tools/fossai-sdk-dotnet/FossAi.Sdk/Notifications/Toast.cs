using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using FossAi.Internal;

namespace FossAi.Notifications
{
    /// <summary>
    /// Уведомления рабочего стола FossAi: карточка в правом нижнем углу.
    /// </summary>
    public static class Toast
    {
        /// <summary>
        /// Показать уведомление. В FossAi это карточка стола; на Windows -
        /// <see cref="Debug.WriteLine(string)"/> и окно сообщения, если доступно.
        /// </summary>
        /// <param name="title">Заголовок (одна строка).</param>
        /// <param name="text">Текст уведомления.</param>
        /// <returns><c>true</c> - показала система FossAi; <c>false</c> - заглушка или отказ.</returns>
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
                // Без ссылки на System.Windows.Forms: окно - по имени, если сборка есть.
                var box = Type.GetType("System.Windows.Forms.MessageBox, System.Windows.Forms");
                var show = box?.GetMethod("Show", new[] { typeof(string), typeof(string) });
                show?.Invoke(null, new object[] { text, title });
            }
            catch (Exception)
            {
                // Нет окна - остаётся строка в отладочном выводе.
            }
        }
    }
}
