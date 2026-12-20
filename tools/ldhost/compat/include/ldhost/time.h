/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: time and deferred work - jiffies (HZ = 1000, so a jiffy is a
 * millisecond of uptime), delays, timer_list, workqueues, tasklets,
 * completions and wait queues. sched.c.
 *
 * Nothing here runs concurrently: timers, work items and tasklets are run by
 * the host's loop (ldh_poll) between interrupts. A driver that waits for
 * something an interrupt or a work item will do (wait_event,
 * wait_for_completion) turns the loop itself until it happens.
 */
#ifndef LDHOST_TIME_H
#define LDHOST_TIME_H

#include <ldhost/types.h>

#define HZ 1000
#define USER_HZ 100
#define MSEC_PER_SEC 1000L
#define USEC_PER_MSEC 1000L
#define NSEC_PER_USEC 1000L
#define NSEC_PER_MSEC 1000000L
#define USEC_PER_SEC 1000000L
#define NSEC_PER_SEC 1000000000L
#define MAX_JIFFY_OFFSET ((LONG_MAX >> 1) - 1)
#define MAX_SCHEDULE_TIMEOUT LONG_MAX

/* The time in jiffies, read afresh. `jiffies` itself is a variable (Linux
 * structures have members of that name, 13.12) that ldh_jiffies() and every
 * delay, sleep and turn of the loop bring up to date. */
unsigned long ldh_jiffies(void);
extern volatile unsigned long ldh_jiffies_var;
#define jiffies ldh_jiffies_var
#define jiffies_64 ((u64)ldh_jiffies())
#define get_jiffies_64() ((u64)ldh_jiffies())
#define time_after(a, b) ((long)((b) - (a)) < 0)
#define time_before(a, b) time_after(b, a)
#define time_after_eq(a, b) ((long)((a) - (b)) >= 0)
#define time_before_eq(a, b) time_after_eq(b, a)
#define time_in_range(a, b, c) (time_after_eq(a, b) && time_before_eq(a, c))
#define time_after64 time_after
#define time_before64 time_before
#define time_is_before_jiffies(a) time_after(jiffies, a)
#define time_is_after_jiffies(a) time_before(jiffies, a)
#define time_is_before_eq_jiffies(a) time_after_eq(jiffies, a)
#define time_is_after_eq_jiffies(a) time_before_eq(jiffies, a)
#define msecs_to_jiffies(m) ((unsigned long)(m))
#define usecs_to_jiffies(u) ((unsigned long)DIV_ROUND_UP((unsigned long)(u), 1000UL))
#define nsecs_to_jiffies(n) ((unsigned long)((n) / NSEC_PER_MSEC))
#define jiffies_to_msecs(j) ((unsigned int)(j))
#define jiffies_to_usecs(j) ((unsigned int)(j) * 1000U)
#define jiffies_to_nsecs(j) ((u64)(j) * NSEC_PER_MSEC)
#define secs_to_jiffies(s) ((unsigned long)(s) * HZ)
#define round_jiffies(j) (j)
#define round_jiffies_up(j) (j)
#define round_jiffies_relative(j) (j)
#define round_jiffies_up_relative(j) (j)

typedef s64 ktime_t;
u64 ldh_ktime_ns(void);
#define ktime_get() ((ktime_t)ldh_ktime_ns())
#define ktime_get_ns() ldh_ktime_ns()
#define ktime_get_raw() ktime_get()
#define ktime_get_real() ktime_get()
#define ktime_get_real_ns() ktime_get_ns()
#define ktime_get_boottime() ktime_get()
#define ktime_get_boottime_ns() ktime_get_ns()
#define ktime_get_mono_fast_ns() ktime_get_ns()
#define ktime_get_seconds() ((time64_t)(ldh_ktime_ns() / NSEC_PER_SEC))
#define ktime_get_real_seconds() ktime_get_seconds()
#define ktime_set(s, ns) ((ktime_t)(s) * NSEC_PER_SEC + (ns))
#define ktime_add(a, b) ((a) + (b))
#define ktime_sub(a, b) ((a) - (b))
#define ktime_add_ns(k, n) ((k) + (n))
#define ktime_add_us(k, u) ((k) + (u) * NSEC_PER_USEC)
#define ktime_add_ms(k, m) ((k) + (m) * NSEC_PER_MSEC)
#define ktime_sub_ns(k, n) ((k) - (n))
#define ktime_compare(a, b) ((a) < (b) ? -1 : (a) > (b) ? 1 : 0)
#define ktime_after(a, b) ((a) > (b))
#define ktime_before(a, b) ((a) < (b))
#define ktime_to_ns(k) ((s64)(k))
#define ktime_to_us(k) ((s64)(k) / NSEC_PER_USEC)
#define ktime_to_ms(k) ((s64)(k) / NSEC_PER_MSEC)
#define ktime_us_delta(a, b) ktime_to_us((a) - (b))
#define ktime_ms_delta(a, b) ktime_to_ms((a) - (b))
#define ns_to_ktime(n) ((ktime_t)(n))
#define ms_to_ktime(m) ((ktime_t)(m) * NSEC_PER_MSEC)
#define us_to_ktime(u) ((ktime_t)(u) * NSEC_PER_USEC)
struct timespec64 { time64_t tv_sec; long tv_nsec; };
static inline struct timespec64 ns_to_timespec64(s64 ns)
{ struct timespec64 t = { ns / NSEC_PER_SEC, ns % NSEC_PER_SEC }; return t; }
#define timespec64_to_ns(t) ((s64)(t)->tv_sec * NSEC_PER_SEC + (t)->tv_nsec)
#define ktime_to_timespec64(k) ns_to_timespec64(k)
#define ktime_get_ts64(t) (*(t) = ns_to_timespec64(ktime_get_ns()))
#define ktime_get_real_ts64(t) ktime_get_ts64(t)

/* Delays: busy for short ones, sleep (the whole host waits) for long ones. */
void ldh_udelay(unsigned long usecs);
void ldh_msleep(unsigned int msecs);
#define udelay(u) ldh_udelay(u)
#define ndelay(n) ldh_udelay(DIV_ROUND_UP((unsigned long)(n), 1000UL))
#define mdelay(m) ldh_udelay((unsigned long)(m) * 1000UL)
#define msleep(m) ldh_msleep(m)
static inline unsigned long msleep_interruptible(unsigned int m) { ldh_msleep(m); return 0; }
#define ssleep(s) ldh_msleep((s) * 1000U)
#define usleep_range(lo, hi) ((lo) < 1000 ? ldh_udelay(lo) : ldh_msleep(DIV_ROUND_UP((lo), 1000)))
#define usleep_range_state(lo, hi, st) usleep_range(lo, hi)
#define fsleep(u) usleep_range(u, u)
#define read_poll_timeout(op, val, cond, sleep_us, timeout_us, sleep_before_read, args...) ({ \
	u64 __timeout_us = (timeout_us); unsigned long __sleep_us = (sleep_us); \
	ktime_t __timeout = ktime_add_us(ktime_get(), __timeout_us); \
	if ((sleep_before_read) && __sleep_us) usleep_range(__sleep_us, __sleep_us); \
	for (;;) { \
		(val) = op(args); \
		if (cond) break; \
		if (__timeout_us && ktime_compare(ktime_get(), __timeout) > 0) { (val) = op(args); break; } \
		if (__sleep_us) usleep_range(__sleep_us, __sleep_us); else cpu_relax(); \
	} \
	(cond) ? 0 : -ETIMEDOUT; })
#define read_poll_timeout_atomic(op, val, cond, delay_us, timeout_us, delay_before_read, args...) \
	read_poll_timeout(op, val, cond, delay_us, timeout_us, delay_before_read, args)
#define readx_poll_timeout(op, addr, val, cond, sleep_us, timeout_us) \
	read_poll_timeout(op, val, cond, sleep_us, timeout_us, false, addr)
#define readx_poll_timeout_atomic(op, addr, val, cond, delay_us, timeout_us) \
	read_poll_timeout(op, val, cond, delay_us, timeout_us, false, addr)
#define readl_poll_timeout(addr, val, cond, sleep_us, timeout_us) readx_poll_timeout(readl, addr, val, cond, sleep_us, timeout_us)
#define readl_poll_timeout_atomic(addr, val, cond, delay_us, timeout_us) readx_poll_timeout(readl, addr, val, cond, delay_us, timeout_us)
#define readw_poll_timeout(addr, val, cond, sleep_us, timeout_us) readx_poll_timeout(readw, addr, val, cond, sleep_us, timeout_us)
#define readb_poll_timeout(addr, val, cond, sleep_us, timeout_us) readx_poll_timeout(readb, addr, val, cond, sleep_us, timeout_us)

/* The scheduler: one task, the host; a kthread of a driver (wdrv.c) is a turn
 * of the event loop with its own task_struct. */
struct task_struct { char comm[16]; int pid; void *ldh_kthread; };
extern struct task_struct *ldh_current;
#define current ldh_current
#define TASK_RUNNING 0
#define TASK_INTERRUPTIBLE 1
#define TASK_UNINTERRUPTIBLE 2
#define TASK_IDLE 0x402
#define set_current_state(s) do { } while (0)
#define __set_current_state(s) do { } while (0)
#define signal_pending(t) 0
#define fatal_signal_pending(t) 0
static inline int cond_resched(void) { return 0; }
#define need_resched() 0
#define yield() ldh_msleep(0)
/* Outside a kthread: one turn of the event loop; inside one: "sleep" - the
 * thread function is to return (kthread_should_stop()) and is called again
 * by wake_up_process() (wdrv.c). */
void ldh_schedule(void);
#define schedule() ldh_schedule()
long ldh_schedule_timeout(long timeout);
#define schedule_timeout(t) ldh_schedule_timeout(t)
#define schedule_timeout_interruptible(t) ldh_schedule_timeout(t)
#define schedule_timeout_uninterruptible(t) ldh_schedule_timeout(t)
#define schedule_timeout_idle(t) ldh_schedule_timeout(t)
#define io_schedule_timeout(t) ldh_schedule_timeout(t)

/* One turn of the host's event loop: wait at most `ms` for an interrupt, then
 * run what is due (sched.c). */
void ldh_run_events(unsigned int ms);

/* timer_list. */
struct timer_list {
	struct list_head entry;
	unsigned long expires;
	void (*function)(struct timer_list *);
	u32 flags;
	bool ldh_pending;
};
#define TIMER_DEFERRABLE 0x00080000
#define TIMER_PINNED 0x00100000
#define TIMER_IRQSAFE 0x00200000
void ldh_timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags);
int mod_timer(struct timer_list *t, unsigned long expires);
void add_timer(struct timer_list *t);
int timer_delete(struct timer_list *t);
#define timer_setup(t, fn, flags) ldh_timer_setup(t, fn, flags)
#define timer_setup_on_stack(t, fn, flags) ldh_timer_setup(t, fn, flags)
#define destroy_timer_on_stack(t) do { } while (0)
#define DEFINE_TIMER(name, fn) struct timer_list name = { .entry = { &name.entry, &name.entry }, .function = (fn) }
#define from_timer(var, callback_timer, field) container_of(callback_timer, typeof(*var), field)
#define timer_container_of from_timer
#define timer_delete_sync(t) timer_delete(t)
#define timer_shutdown_sync(t) timer_delete(t)
#define timer_shutdown(t) timer_delete(t)
#define del_timer(t) timer_delete(t)
#define del_timer_sync(t) timer_delete(t)
#define timer_pending(t) ((t)->ldh_pending)
#define mod_timer_pending(t, e) (timer_pending(t) ? mod_timer(t, e) : 0)
#define add_timer_on(t, cpu) add_timer(t)

/* hrtimer: kept as a timer of millisecond resolution. */
enum hrtimer_restart { HRTIMER_NORESTART, HRTIMER_RESTART };
enum hrtimer_mode { HRTIMER_MODE_ABS = 0, HRTIMER_MODE_REL = 1, HRTIMER_MODE_PINNED = 2, HRTIMER_MODE_SOFT = 4,
	HRTIMER_MODE_REL_PINNED = 3, HRTIMER_MODE_REL_SOFT = 5, HRTIMER_MODE_ABS_SOFT = 4 };
#define CLOCK_REALTIME 0
#define CLOCK_MONOTONIC 1
struct hrtimer { struct timer_list ldh_timer; enum hrtimer_restart (*function)(struct hrtimer *); ktime_t ldh_expires; };
void hrtimer_init(struct hrtimer *t, int clock, enum hrtimer_mode mode);
void hrtimer_start(struct hrtimer *t, ktime_t time, enum hrtimer_mode mode);
int hrtimer_cancel(struct hrtimer *t);
#define hrtimer_try_to_cancel(t) hrtimer_cancel(t)
#define hrtimer_active(t) timer_pending(&(t)->ldh_timer)
#define hrtimer_is_queued(t) timer_pending(&(t)->ldh_timer)
#define hrtimer_forward_now(t, interval) ((t)->ldh_expires = ktime_add(ktime_get(), interval), 1)
#define hrtimer_setup(t, fn, clock, mode) do { hrtimer_init(t, clock, mode); (t)->function = (fn); } while (0)

/* Workqueues. */
struct work_struct;
typedef void (*work_func_t)(struct work_struct *work);
struct workqueue_struct { const char *name; };
struct work_struct {
	struct list_head entry;
	work_func_t func;
	bool ldh_pending;
	unsigned long data;
};
struct delayed_work {
	struct work_struct work;
	struct timer_list timer;
	struct workqueue_struct *wq;
	int cpu;
};
struct rcu_work { struct work_struct work; };
extern struct workqueue_struct *system_wq;
extern struct workqueue_struct *system_highpri_wq;
extern struct workqueue_struct *system_long_wq;
extern struct workqueue_struct *system_unbound_wq;
extern struct workqueue_struct *system_freezable_wq;
extern struct workqueue_struct *system_power_efficient_wq;
extern struct workqueue_struct *system_bh_wq;
#define WQ_UNBOUND (1 << 1)
#define WQ_FREEZABLE (1 << 2)
#define WQ_MEM_RECLAIM (1 << 3)
#define WQ_HIGHPRI (1 << 4)
#define WQ_CPU_INTENSIVE (1 << 5)
#define WQ_SYSFS (1 << 6)
#define WQ_POWER_EFFICIENT (1 << 7)
#define WQ_BH (1 << 0)
#define WORK_CPU_UNBOUND 64
void ldh_init_work(struct work_struct *w, work_func_t fn);
void ldh_init_delayed_work(struct delayed_work *w, work_func_t fn);
#define INIT_WORK(w, fn) ldh_init_work(w, fn)
#define INIT_WORK_ONSTACK(w, fn) ldh_init_work(w, fn)
#define INIT_DELAYED_WORK(w, fn) ldh_init_delayed_work(w, fn)
#define INIT_DEFERRABLE_WORK(w, fn) ldh_init_delayed_work(w, fn)
#define INIT_DELAYED_WORK_ONSTACK(w, fn) ldh_init_delayed_work(w, fn)
#define DECLARE_WORK(n, fn) struct work_struct n = { .entry = { &n.entry, &n.entry }, .func = (fn) }
#define DECLARE_DELAYED_WORK(n, fn) struct delayed_work n = { .work = { .entry = { &n.work.entry, &n.work.entry }, .func = (fn) }, \
	.timer = { .entry = { &n.timer.entry, &n.timer.entry }, .function = ldh_delayed_work_timer, .flags = 0 } }
void ldh_delayed_work_timer(struct timer_list *t);
#define to_delayed_work(w) container_of(w, struct delayed_work, work)
#define work_pending(w) ((w)->ldh_pending)
#define delayed_work_pending(w) (work_pending(&(w)->work) || timer_pending(&(w)->timer))
#define destroy_work_on_stack(w) do { } while (0)
#define destroy_delayed_work_on_stack(w) do { } while (0)
bool queue_work(struct workqueue_struct *wq, struct work_struct *w);
bool queue_delayed_work(struct workqueue_struct *wq, struct delayed_work *w, unsigned long delay);
bool mod_delayed_work(struct workqueue_struct *wq, struct delayed_work *w, unsigned long delay);
bool cancel_work(struct work_struct *w);
bool cancel_delayed_work(struct delayed_work *w);
bool flush_work(struct work_struct *w);
bool flush_delayed_work(struct delayed_work *w);
void flush_workqueue(struct workqueue_struct *wq);
struct workqueue_struct *ldh_alloc_workqueue(const char *name);
void destroy_workqueue(struct workqueue_struct *wq);
#define queue_work_on(cpu, wq, w) queue_work(wq, w)
#define queue_delayed_work_on(cpu, wq, w, d) queue_delayed_work(wq, w, d)
#define schedule_work(w) queue_work(system_wq, w)
#define schedule_work_on(cpu, w) queue_work(system_wq, w)
#define schedule_delayed_work(w, d) queue_delayed_work(system_wq, w, d)
#define schedule_delayed_work_on(cpu, w, d) queue_delayed_work(system_wq, w, d)
#define cancel_work_sync(w) cancel_work(w)
#define cancel_delayed_work_sync(w) cancel_delayed_work(w)
#define disable_work_sync(w) cancel_work(w)
#define disable_delayed_work_sync(w) cancel_delayed_work(w)
#define flush_scheduled_work() flush_workqueue(system_wq)
#define drain_workqueue(wq) flush_workqueue(wq)
#define alloc_workqueue(fmt, flags, max, ...) ldh_alloc_workqueue(fmt)
#define alloc_ordered_workqueue(fmt, flags, ...) ldh_alloc_workqueue(fmt)
#define create_workqueue(name) ldh_alloc_workqueue(name)
#define create_singlethread_workqueue(name) ldh_alloc_workqueue(name)
#define create_freezable_workqueue(name) ldh_alloc_workqueue(name)
#define current_work() ((struct work_struct *)0)

/* Tasklets. */
struct tasklet_struct {
	struct list_head ldh_entry;
	bool ldh_pending;
	int ldh_disabled;
	bool use_callback;
	union {
		void (*func)(unsigned long data);
		void (*callback)(struct tasklet_struct *t);
	};
	unsigned long data;
};
void tasklet_init(struct tasklet_struct *t, void (*func)(unsigned long), unsigned long data);
void tasklet_setup(struct tasklet_struct *t, void (*callback)(struct tasklet_struct *));
void tasklet_schedule(struct tasklet_struct *t);
void tasklet_kill(struct tasklet_struct *t);
#define tasklet_hi_schedule(t) tasklet_schedule(t)
#define tasklet_disable(t) ((t)->ldh_disabled++)
#define tasklet_disable_nosync(t) ((t)->ldh_disabled++)
#define tasklet_enable(t) ((t)->ldh_disabled--)
#define from_tasklet(var, callback_tasklet, field) container_of(callback_tasklet, typeof(*var), field)

/* Completions and wait queues: the waiter turns the event loop. */
struct completion { unsigned int done; };
#define COMPLETION_INITIALIZER(w) { 0 }
#define DECLARE_COMPLETION(w) struct completion w = { 0 }
#define DECLARE_COMPLETION_ONSTACK(w) struct completion w = { 0 }
#define init_completion(c) ((c)->done = 0)
#define reinit_completion(c) ((c)->done = 0)
#define complete(c) ((c)->done++)
#define complete_all(c) ((c)->done = UINT_MAX / 2)
#define completion_done(c) ((c)->done != 0)
#define try_wait_for_completion(c) ((c)->done ? ((c)->done--, true) : false)
unsigned long wait_for_completion_timeout(struct completion *c, unsigned long timeout);
void wait_for_completion(struct completion *c);
#define wait_for_completion_interruptible(c) (wait_for_completion(c), 0)
#define wait_for_completion_killable(c) (wait_for_completion(c), 0)
#define wait_for_completion_io(c) wait_for_completion(c)
#define wait_for_completion_interruptible_timeout(c, t) ((long)wait_for_completion_timeout(c, t))
#define wait_for_completion_killable_timeout(c, t) ((long)wait_for_completion_timeout(c, t))
#define wait_for_completion_io_timeout(c, t) wait_for_completion_timeout(c, t)

typedef struct { int unused; } wait_queue_head_t;
struct wait_queue_entry { int unused; };
typedef struct wait_queue_entry wait_queue_entry_t;
#define DECLARE_WAIT_QUEUE_HEAD(n) wait_queue_head_t n = { 0 }
#define init_waitqueue_head(w) ((w)->unused = 0)
#define wake_up(w) do { (void)(w); } while (0)
#define wake_up_all(w) wake_up(w)
#define wake_up_interruptible(w) wake_up(w)
#define wake_up_interruptible_all(w) wake_up(w)
int ldh_wake_up_process(struct task_struct *t);
#define wake_up_process(t) ldh_wake_up_process(t)
#define waitqueue_active(w) 0
#define wait_event(wq, cond) do { while (!(cond)) ldh_run_events(1); } while (0)
#define wait_event_timeout(wq, cond, timeout) ({ \
	unsigned long __end = jiffies + (timeout); long __left = (long)(timeout); \
	while (!(cond)) { if (time_after_eq(jiffies, __end)) { __left = 0; break; } ldh_run_events(1); } \
	if (cond) { __left = (long)(__end - jiffies); if (__left < 1) __left = 1; } __left; })
#define wait_event_interruptible(wq, cond) ({ wait_event(wq, cond); 0; })
#define wait_event_killable(wq, cond) ({ wait_event(wq, cond); 0; })
#define wait_event_interruptible_timeout(wq, cond, timeout) wait_event_timeout(wq, cond, timeout)
#define wait_event_killable_timeout(wq, cond, timeout) wait_event_timeout(wq, cond, timeout)
#define wait_event_idle_timeout(wq, cond, timeout) wait_event_timeout(wq, cond, timeout)

/* Reboot notifiers: the host never sees the machine go down. */
struct notifier_block { int (*notifier_call)(struct notifier_block *, unsigned long, void *); struct notifier_block *next; int priority; };
#define NOTIFY_DONE 0
#define NOTIFY_OK 1
#define NOTIFY_BAD 0x8002
#define register_reboot_notifier(nb) 0
#define unregister_reboot_notifier(nb) 0
#define SYS_DOWN 1
#define SYS_RESTART SYS_DOWN
#define SYS_HALT 2
#define SYS_POWER_OFF 3
enum system_states { SYSTEM_BOOTING, SYSTEM_SCHEDULING, SYSTEM_FREEING_INITMEM, SYSTEM_RUNNING, SYSTEM_HALT,
	SYSTEM_POWER_OFF, SYSTEM_RESTART, SYSTEM_SUSPEND };
#define system_state SYSTEM_RUNNING

#endif /* LDHOST_TIME_H */
