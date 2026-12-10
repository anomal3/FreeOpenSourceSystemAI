using System;
using FossAi.Internal;

namespace FossAi.Native
{
    /// <summary>
    /// Сырой вызов ядра FossAi - аналог <c>DllImport</c> к системной библиотеке.
    /// <para>
    /// <b>Нестабильно.</b> Номера и смысл аргументов принадлежат ядру
    /// (<c>crates/user-abi</c>) и меняются вместе с ним; пользуйтесь им, только
    /// если нужного в <c>FossAi.*</c> нет, и сверяйтесь с
    /// <see cref="FossAiRuntime.ApiVersion"/> и версией ОС. Адреса (указатели)
    /// передать нельзя: среда не даёт C# адресов своей памяти - только числа.
    /// </para>
    /// </summary>
    public static class Syscall
    {
        /// <summary>
        /// Вызвать системный вызов <paramref name="number"/> с тремя числовыми аргументами.
        /// </summary>
        /// <param name="number">Номер вызова (<c>user_abi::SYS_*</c>).</param>
        /// <param name="a0">Первый аргумент.</param>
        /// <param name="a1">Второй аргумент.</param>
        /// <param name="a2">Третий аргумент.</param>
        /// <returns>Ответ ядра (отрицательное - код ошибки <c>user_abi::ERR_*</c>).</returns>
        /// <exception cref="PlatformNotSupportedException">Программа работает не в FossAi.</exception>
        public static long Invoke(int number, long a0 = 0, long a1 = 0, long a2 = 0)
        {
            if (!FossAiRuntime.IsFossAi)
            {
                throw new PlatformNotSupportedException("Syscall.Invoke работает только в FossAi.");
            }
            var result = Interop.Syscall(number, a0, a1, a2);
            if (result == long.MinValue)
            {
                throw new PlatformNotSupportedException("Среда не даёт системных вызовов.");
            }
            return result;
        }

        /// <summary>
        /// То же, но без исключения вне FossAi: возвращает <c>false</c>.
        /// </summary>
        /// <param name="number">Номер вызова.</param>
        /// <param name="result">Ответ ядра.</param>
        /// <param name="a0">Первый аргумент.</param>
        /// <param name="a1">Второй аргумент.</param>
        /// <param name="a2">Третий аргумент.</param>
        public static bool TryInvoke(int number, out long result, long a0 = 0, long a1 = 0, long a2 = 0)
        {
            result = 0;
            if (!FossAiRuntime.IsFossAi)
            {
                return false;
            }
            result = Interop.Syscall(number, a0, a1, a2);
            return result != long.MinValue;
        }
    }
}
