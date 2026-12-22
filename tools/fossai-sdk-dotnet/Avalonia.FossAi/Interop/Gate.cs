// How the backend reaches the FossAi kernel from the real .NET (CoreCLR linux-x64 of the
// `dotnet` component, a program of the Linux layer): the SDK gate /dev/fossai-sdk
// (crates/kernel/src/linux/fossaisdk.rs). First choice - libfossai.so of the `dotnet`
// component (fossai_syscall, libc/linux/libfossai.c); if the library is not there (a
// self-contained program), the same ioctl straight from C#. Gate version 2 lets the window
// calls through.
using System;
using System.Runtime.InteropServices;

namespace Avalonia.FossAi.Interop
{
    internal static unsafe class Gate
    {
        /// <summary>No FossAi here (no gate).</summary>
        public const long NoHost = long.MinValue;
        /// <summary>The gate does not let this call through.</summary>
        public const long Refused = long.MinValue + 1;

        // _IOWR('S', 1, struct { u64 number; u64 args[3]; i64 result; }) and _IO('S', 2).
        private const ulong FOSSAI_SDK_CALL = 0xC028_5301;
        private const ulong FOSSAI_SDK_VERSION = 0x5302;
        private const int O_RDWR = 2;
        private const int O_CLOEXEC = 0x80000;
        private const int EPERM = 1;

        [StructLayout(LayoutKind.Sequential)]
        private struct SdkCall
        {
            public ulong Number;
            public ulong A0;
            public ulong A1;
            public ulong A2;
            public long Result;
        }

        [DllImport("fossai", EntryPoint = "fossai_syscall")]
        private static extern long fossai_syscall(int number, long a0, long a1, long a2);

        [DllImport("fossai", EntryPoint = "fossai_gate_version")]
        private static extern int fossai_gate_version();

        [DllImport("libc.so.6", EntryPoint = "open", SetLastError = true)]
        private static extern int sys_open([MarshalAs(UnmanagedType.LPUTF8Str)] string path, int flags);

        [DllImport("libc.so.6", EntryPoint = "ioctl", SetLastError = true)]
        private static extern int sys_ioctl(int fd, ulong request, SdkCall* call);

        [DllImport("libc.so.6", EntryPoint = "ioctl", SetLastError = true)]
        private static extern int sys_ioctl0(int fd, ulong request, IntPtr zero);

        private static readonly object Sync = new();
        private static int _state; // 0 unknown, 1 libfossai, 2 own ioctl, 3 none
        private static int _fd = -1;

        /// <summary>Which way the calls go: "libfossai", "ioctl" or "none".</summary>
        public static string Route
        {
            get
            {
                Probe();
                return _state switch { 1 => "libfossai", 2 => "ioctl", _ => "none" };
            }
        }

        /// <summary>Version of the kernel's gate; 0 - no gate.</summary>
        public static int Version { get; private set; }

        private static void Probe()
        {
            if (_state != 0)
            {
                return;
            }
            lock (Sync)
            {
                if (_state != 0)
                {
                    return;
                }
                if (!OperatingSystem.IsLinux())
                {
                    _state = 3;
                    return;
                }
                try
                {
                    Version = fossai_gate_version();
                    if (Version > 0)
                    {
                        _state = 1;
                        return;
                    }
                }
                catch (DllNotFoundException)
                {
                }
                catch (EntryPointNotFoundException)
                {
                }
                try
                {
                    var fd = sys_open("/dev/fossai-sdk", O_RDWR | O_CLOEXEC);
                    if (fd >= 0)
                    {
                        var version = sys_ioctl0(fd, FOSSAI_SDK_VERSION, IntPtr.Zero);
                        if (version > 0)
                        {
                            _fd = fd;
                            Version = version;
                            _state = 2;
                            return;
                        }
                    }
                }
                catch (DllNotFoundException)
                {
                }
                _state = 3;
            }
        }

        /// <summary>Whether the program runs in FossAi with a gate that has the window calls.</summary>
        public static bool HasWindows
        {
            get
            {
                Probe();
                return _state is 1 or 2 && Version >= 2;
            }
        }

        /// <summary>A native FossAi call; <see cref="NoHost"/> or <see cref="Refused"/> when it cannot be made.</summary>
        public static long Call(int number, long a0 = 0, long a1 = 0, long a2 = 0)
        {
            Probe();
            switch (_state)
            {
                case 1:
                    return fossai_syscall(number, a0, a1, a2);
                case 2:
                {
                    var call = new SdkCall { Number = (ulong)number, A0 = (ulong)a0, A1 = (ulong)a1, A2 = (ulong)a2 };
                    if (sys_ioctl(_fd, FOSSAI_SDK_CALL, &call) != 0)
                    {
                        return Marshal.GetLastPInvokeError() == EPERM ? Refused : NoHost;
                    }
                    return call.Result;
                }
                default:
                    return NoHost;
            }
        }

        /// <summary>SYS_SYSINFO: pixel format, screen, scale and theme.</summary>
        public static DesktopInfo Desktop()
        {
            var buffer = stackalloc byte[256];
            new Span<byte>(buffer, 256).Clear();
            var answer = Call(Abi.SYS_SYSINFO, (long)buffer);
            if (answer < 0)
            {
                return new DesktopInfo(0, Abi.PIXEL_BGR, 1280, 800);
            }
            // repr(C) SysInfo: 14 u64 counters, then windows, tasks_alive, flags, pixel_format,
            // screen_w, screen_h, cpus (u32).
            var words = (uint*)(buffer + 14 * 8);
            return new DesktopInfo(words[2], words[3], (int)words[4], (int)words[5]);
        }
    }
}
