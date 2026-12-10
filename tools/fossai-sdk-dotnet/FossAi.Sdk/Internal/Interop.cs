using System.Runtime.CompilerServices;

namespace FossAi.Internal
{
    /// <summary>
    /// Мост к среде выполнения FossAi. Каждый метод здесь - <c>InternalCall</c>:
    /// свою среду (<c>crates/clr-vm</c>) связывает его с Rust по полному имени
    /// (<c>FossAi.Internal.Interop::Notify(string,string)</c>), как члены базовой
    /// библиотеки. На Windows и в обычном .NET этих методов нет, поэтому каждый
    /// вызов закрыт проверкой <see cref="FossAiRuntime.IsFossAi"/>.
    /// Имена и подписи менять нельзя без правки <c>natives.rs</c>.
    /// </summary>
    internal static class Interop
    {
        /// <summary>Всегда <c>1</c>, когда программу исполняет среда FossAi.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern int IsHost();

        /// <summary>Карточка на столе; номер карточки или минус один.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern int Notify(string title, string text);

        /// <summary>Строка о системе по ключу (0 версия, 1 архитектура, 2 имя компьютера, 3 пользователь); <c>null</c> - нет.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern string? SystemText(int key);

        /// <summary>Сырой системный вызов; <c>long.MinValue</c> - у среды вызовов нет.</summary>
        [MethodImpl(MethodImplOptions.InternalCall)]
        internal static extern long Syscall(int number, long a0, long a1, long a2);
    }
}
