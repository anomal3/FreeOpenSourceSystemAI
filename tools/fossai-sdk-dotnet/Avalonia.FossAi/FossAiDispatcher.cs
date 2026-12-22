// The UI thread of an Avalonia program in FossAi.
//
// Every window call of a program is made by one thread: a FossAi window belongs to the task that
// opened it (user::syscall::own_window), so the dispatcher's loop thread opens the windows, reads
// their events and commits their frames (the render timer ticks on this thread too, see
// FossAiPlatform). SYS_WINEVENT does not wait: the loop asks the windows, runs what the dispatcher
// queued and the timer that came due, then sleeps - a few milliseconds while input flows, longer
// when the windows are quiet, as long as the next timer when the program has no window.
using System;
using System.Diagnostics;
using System.Threading;
using Avalonia.Threading;

namespace Avalonia.FossAi
{
    internal sealed class FossAiDispatcher : IControlledDispatcherImpl
    {
        private readonly Thread _loopThread = Thread.CurrentThread;
        private readonly Stopwatch _clock = Stopwatch.StartNew();
        private readonly AutoResetEvent _wake = new(false);
        private int _signaled;
        private long? _timerDue;
        private long _lastInput;

        /// <summary>Asks the open windows for their events; true - something came.</summary>
        public Func<bool>? PumpWindows { get; set; }

        /// <summary>Whether any window is open (then the loop keeps polling).</summary>
        public Func<bool>? HaveWindows { get; set; }

        public bool CurrentThreadIsLoopThread => Thread.CurrentThread == _loopThread;

        public long Now => _clock.ElapsedMilliseconds;

        public event Action? Signaled;

        public event Action? Timer;

        public bool CanQueryPendingInput => false;

        public bool HasPendingInput => false;

        public void Signal()
        {
            Interlocked.Exchange(ref _signaled, 1);
            _wake.Set();
        }

        public void UpdateTimer(long? dueTimeInMs)
        {
            _timerDue = dueTimeInMs;
            if (!CurrentThreadIsLoopThread)
            {
                _wake.Set();
            }
        }

        public void RunLoop(CancellationToken cancellationToken)
        {
            while (!cancellationToken.IsCancellationRequested)
            {
                var input = PumpWindows?.Invoke() ?? false;
                if (input)
                {
                    _lastInput = Now;
                }
                if (Interlocked.Exchange(ref _signaled, 0) == 1)
                {
                    Signaled?.Invoke();
                }
                var due = _timerDue;
                if (due.HasValue && due.Value <= Now)
                {
                    _timerDue = null;
                    Timer?.Invoke();
                }
                if (input || Volatile.Read(ref _signaled) == 1)
                {
                    continue;
                }
                var wait = Timeout.Infinite;
                if (HaveWindows?.Invoke() ?? false)
                {
                    // Input pace: 4 ms after a recent event (drag, typing), 16 ms after a second
                    // of quiet, 50 ms after ten seconds - a still window costs ~20 wakes a second.
                    var quiet = Now - _lastInput;
                    wait = quiet < 1000 ? 4 : quiet < 10_000 ? 16 : 50;
                }
                due = _timerDue;
                if (due.HasValue)
                {
                    var left = (int)Math.Clamp(due.Value - Now, 0, int.MaxValue);
                    wait = wait == Timeout.Infinite ? left : Math.Min(wait, left);
                }
                if (wait != 0)
                {
                    _wake.WaitOne(wait);
                }
            }
        }
    }
}
