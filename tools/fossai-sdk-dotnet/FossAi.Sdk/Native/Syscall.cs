using System;
using FossAi.Internal;

namespace FossAi.Native
{
    /// <summary>
    /// Raw FossAi kernel call - the counterpart of <c>DllImport</c> to a system library.
    /// <para>
    /// <b>Unstable.</b> Numbers and the meaning of arguments belong to the kernel
    /// (<c>crates/user-abi</c>) and change together with it; use this only when
    /// <c>FossAi.*</c> has nothing for your need, and check <see cref="FossAiRuntime.ApiVersion"/>
    /// and the OS version. Addresses (pointers) cannot be passed: the runtime does not
    /// expose memory addresses to C#, only numbers.
    /// </para>
    /// <para>
    /// On the real .NET (<see cref="FossAiRuntimeKind.CoreClr"/>) the call goes through the SDK gate
    /// of <c>libfossai.so</c>, which lets through only the calls the SDK itself makes
    /// (<c>SYS_NOTIFY</c>, <c>SYS_SYSTEXT</c>, <c>SYS_CLIPBOARD</c>).
    /// </para>
    /// </summary>
    public static class Syscall
    {
        /// <summary>
        /// Invokes system call <paramref name="number"/> with three numeric arguments.
        /// </summary>
        /// <param name="number">Call number (<c>user_abi::SYS_*</c>).</param>
        /// <param name="a0">First argument.</param>
        /// <param name="a1">Second argument.</param>
        /// <param name="a2">Third argument.</param>
        /// <returns>The kernel's answer (a negative value is an error code <c>user_abi::ERR_*</c>).</returns>
        /// <exception cref="PlatformNotSupportedException">The program is not running in FossAi.</exception>
        /// <exception cref="UnauthorizedAccessException">On the real .NET: the SDK gate does not let this call through.</exception>
        public static long Invoke(int number, long a0 = 0, long a1 = 0, long a2 = 0)
        {
            if (!FossAiRuntime.IsFossAi)
            {
                throw new PlatformNotSupportedException("Syscall.Invoke works only in FossAi.");
            }
            var result = Host.Syscall(number, a0, a1, a2);
            if (result == long.MinValue)
            {
                throw new PlatformNotSupportedException("The runtime provides no system calls.");
            }
            if (result == long.MinValue + 1)
            {
                throw new UnauthorizedAccessException("The real .NET reaches only the calls of the SDK gate (notification, system text, clipboard); call " + number + " is not among them.");
            }
            return result;
        }

        /// <summary>
        /// The same call, but outside FossAi it returns <c>false</c> instead of throwing.
        /// </summary>
        /// <param name="number">Call number.</param>
        /// <param name="result">The kernel's answer.</param>
        /// <param name="a0">First argument.</param>
        /// <param name="a1">Second argument.</param>
        /// <param name="a2">Third argument.</param>
        /// <returns><c>true</c> if the call was made and <paramref name="result"/> is valid.</returns>
        public static bool TryInvoke(int number, out long result, long a0 = 0, long a1 = 0, long a2 = 0)
        {
            result = 0;
            if (!FossAiRuntime.IsFossAi)
            {
                return false;
            }
            result = Host.Syscall(number, a0, a1, a2);
            return result != long.MinValue && result != long.MinValue + 1;
        }
    }
}
