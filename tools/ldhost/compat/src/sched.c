// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: time and deferred work, and the host's event loop.
//
// ldh_poll() is one turn: interrupt handlers (if interrupts came), NAPI polls,
// due timers, work items, tasklets - until nothing is due. The Rust part calls
// it after every wait for the interrupt; a driver that waits for something
// (wait_event, wait_for_completion) turns it through ldh_run_events().

#include <ldhost/linux.h>
#include <ldhost/host.h>

void ldh_irq_dispatch(long count);
bool ldh_napi_run(void);
bool ldh_napi_run_pending(void);
void ldh_net_watchdog(void);

/* ---- Time ------------------------------------------------------------------------ */

volatile unsigned long ldh_jiffies_var;

unsigned long ldh_jiffies(void)
{
	ldh_jiffies_var = (unsigned long)ldh_host_uptime_ms();
	return ldh_jiffies_var;
}

u64 ldh_ktime_ns(void)
{
	return ldh_host_uptime_ns();
}

void ldh_udelay(unsigned long usecs)
{
	while (usecs > 100000) {
		ldh_host_udelay(100000);
		usecs -= 100000;
	}
	ldh_host_udelay((u32)usecs);
	ldh_jiffies();
}

void ldh_msleep(unsigned int msecs)
{
	ldh_host_sleep_ms(msecs);
	ldh_jiffies();
}

static struct task_struct host_task = { .comm = "ldhost", .pid = 1 };
struct task_struct *ldh_current = &host_task;

long ldh_schedule_timeout(long timeout)
{
	if (timeout <= 0)
		return 0;
	if (timeout == MAX_SCHEDULE_TIMEOUT)
		timeout = 1000;
	ldh_run_events((unsigned int)min_t(long, timeout, 1000));
	return 0;
}

/* ---- Timers ------------------------------------------------------------------------ */

static LIST_HEAD(timers);

void ldh_timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags)
{
	INIT_LIST_HEAD(&t->entry);
	t->function = fn;
	t->flags = flags;
	t->expires = 0;
	t->ldh_pending = false;
}

int mod_timer(struct timer_list *t, unsigned long expires)
{
	int was = t->ldh_pending;

	if (t->entry.next == NULL)
		INIT_LIST_HEAD(&t->entry);
	if (was)
		list_del(&t->entry);
	t->expires = expires;
	t->ldh_pending = true;
	list_add_tail(&t->entry, &timers);
	return was;
}

void add_timer(struct timer_list *t)
{
	mod_timer(t, t->expires);
}

int timer_delete(struct timer_list *t)
{
	if (!t->ldh_pending)
		return 0;
	list_del(&t->entry);
	t->ldh_pending = false;
	return 1;
}

/* Run every timer that is due; true if one ran. */
static bool run_timers(void)
{
	unsigned long now = jiffies;
	struct timer_list *t;
	bool ran = false;

again:
	list_for_each_entry(t, &timers, entry) {
		if (time_after_eq(now, t->expires)) {
			list_del(&t->entry);
			t->ldh_pending = false;
			t->function(t);
			ran = true;
			/* The list may have changed under us. */
			goto again;
		}
	}
	return ran;
}

/* Milliseconds until the next timer, at most `cap`. */
static u32 next_timer(u32 cap)
{
	unsigned long now = jiffies;
	struct timer_list *t;
	u32 best = cap;

	list_for_each_entry(t, &timers, entry) {
		long left = (long)(t->expires - now);
		if (left <= 0)
			return 0;
		if ((unsigned long)left < best)
			best = (u32)left;
	}
	return best;
}

/* hrtimer on top of a timer of millisecond resolution. */
static void hrtimer_fire(struct timer_list *t)
{
	struct hrtimer *h = container_of(t, struct hrtimer, ldh_timer);

	if (h->function && h->function(h) == HRTIMER_RESTART)
		mod_timer(&h->ldh_timer, jiffies + (unsigned long)DIV_ROUND_UP(max_t(s64, h->ldh_expires - ktime_get(), 0), NSEC_PER_MSEC));
}

void hrtimer_init(struct hrtimer *t, int clock, enum hrtimer_mode mode)
{
	(void)clock;
	(void)mode;
	ldh_timer_setup(&t->ldh_timer, hrtimer_fire, 0);
	t->function = NULL;
}

void hrtimer_start(struct hrtimer *t, ktime_t time, enum hrtimer_mode mode)
{
	ktime_t at = (mode & HRTIMER_MODE_REL) ? ktime_add(ktime_get(), time) : time;

	t->ldh_expires = at;
	mod_timer(&t->ldh_timer, jiffies + (unsigned long)DIV_ROUND_UP(max_t(s64, at - ktime_get(), 0), NSEC_PER_MSEC));
}

int hrtimer_cancel(struct hrtimer *t)
{
	return timer_delete(&t->ldh_timer);
}

/* ---- Workqueues ------------------------------------------------------------------- */

static struct workqueue_struct wq_system = { "events" };
struct workqueue_struct *system_wq = &wq_system;
struct workqueue_struct *system_highpri_wq = &wq_system;
struct workqueue_struct *system_long_wq = &wq_system;
struct workqueue_struct *system_unbound_wq = &wq_system;
struct workqueue_struct *system_freezable_wq = &wq_system;
struct workqueue_struct *system_power_efficient_wq = &wq_system;
struct workqueue_struct *system_bh_wq = &wq_system;
static LIST_HEAD(works);

void ldh_init_work(struct work_struct *w, work_func_t fn)
{
	INIT_LIST_HEAD(&w->entry);
	w->func = fn;
	w->ldh_pending = false;
	w->data = 0;
}

void ldh_delayed_work_timer(struct timer_list *t)
{
	struct delayed_work *dw = container_of(t, struct delayed_work, timer);

	queue_work(dw->wq ? dw->wq : system_wq, &dw->work);
}

void ldh_init_delayed_work(struct delayed_work *w, work_func_t fn)
{
	ldh_init_work(&w->work, fn);
	ldh_timer_setup(&w->timer, ldh_delayed_work_timer, 0);
	w->wq = NULL;
}

bool queue_work(struct workqueue_struct *wq, struct work_struct *w)
{
	(void)wq;
	if (w->ldh_pending)
		return false;
	if (w->entry.next == NULL)
		INIT_LIST_HEAD(&w->entry);
	w->ldh_pending = true;
	list_add_tail(&w->entry, &works);
	return true;
}

bool queue_delayed_work(struct workqueue_struct *wq, struct delayed_work *w, unsigned long delay)
{
	if (w->work.ldh_pending || w->timer.ldh_pending)
		return false;
	w->wq = wq;
	if (!delay)
		return queue_work(wq, &w->work);
	if (!w->timer.function)
		ldh_timer_setup(&w->timer, ldh_delayed_work_timer, 0);
	mod_timer(&w->timer, jiffies + delay);
	return true;
}

bool mod_delayed_work(struct workqueue_struct *wq, struct delayed_work *w, unsigned long delay)
{
	bool was = cancel_delayed_work(w);

	queue_delayed_work(wq, w, delay);
	return was;
}

bool cancel_work(struct work_struct *w)
{
	if (!w->ldh_pending)
		return false;
	list_del_init(&w->entry);
	w->ldh_pending = false;
	return true;
}

bool cancel_delayed_work(struct delayed_work *w)
{
	bool was = timer_delete(&w->timer) != 0;

	return cancel_work(&w->work) || was;
}

static void run_work(struct work_struct *w)
{
	list_del_init(&w->entry);
	w->ldh_pending = false;
	w->func(w);
}

bool flush_work(struct work_struct *w)
{
	if (!w->ldh_pending)
		return false;
	run_work(w);
	return true;
}

bool flush_delayed_work(struct delayed_work *w)
{
	if (timer_delete(&w->timer))
		queue_work(w->wq ? w->wq : system_wq, &w->work);
	return flush_work(&w->work);
}

static bool run_works(void)
{
	bool ran = false;

	while (!list_empty(&works)) {
		run_work(list_first_entry(&works, struct work_struct, entry));
		ran = true;
	}
	return ran;
}

void flush_workqueue(struct workqueue_struct *wq)
{
	(void)wq;
	run_works();
}

struct workqueue_struct *ldh_alloc_workqueue(const char *name)
{
	struct workqueue_struct *wq = kzalloc(sizeof(*wq), GFP_KERNEL);

	if (wq)
		wq->name = name;
	return wq;
}

void destroy_workqueue(struct workqueue_struct *wq)
{
	run_works();
	if (wq != &wq_system)
		kfree(wq);
}

/* ---- Tasklets ------------------------------------------------------------------------ */

static LIST_HEAD(tasklets);

void tasklet_init(struct tasklet_struct *t, void (*func)(unsigned long), unsigned long data)
{
	memset(t, 0, sizeof(*t));
	INIT_LIST_HEAD(&t->ldh_entry);
	t->func = func;
	t->data = data;
}

void tasklet_setup(struct tasklet_struct *t, void (*callback)(struct tasklet_struct *))
{
	memset(t, 0, sizeof(*t));
	INIT_LIST_HEAD(&t->ldh_entry);
	t->use_callback = true;
	t->callback = callback;
}

void tasklet_schedule(struct tasklet_struct *t)
{
	if (t->ldh_pending)
		return;
	t->ldh_pending = true;
	list_add_tail(&t->ldh_entry, &tasklets);
}

void tasklet_kill(struct tasklet_struct *t)
{
	if (t->ldh_pending) {
		list_del_init(&t->ldh_entry);
		t->ldh_pending = false;
	}
}

static bool run_tasklets(void)
{
	struct tasklet_struct *t, *n;
	bool ran = false;

	list_for_each_entry_safe(t, n, &tasklets, ldh_entry) {
		if (t->ldh_disabled)
			continue;
		list_del_init(&t->ldh_entry);
		t->ldh_pending = false;
		if (t->use_callback)
			t->callback(t);
		else
			t->func(t->data);
		ran = true;
	}
	return ran;
}

/* ---- Completions ---------------------------------------------------------------------- */

unsigned long wait_for_completion_timeout(struct completion *c, unsigned long timeout)
{
	unsigned long end = jiffies + timeout;

	while (!c->done) {
		if (time_after_eq(jiffies, end))
			return 0;
		ldh_run_events(1);
	}
	if (c->done < UINT_MAX / 4)
		c->done--;
	return max_t(long, (long)(end - jiffies), 1);
}

void wait_for_completion(struct completion *c)
{
	while (!c->done)
		ldh_run_events(10);
	if (c->done < UINT_MAX / 4)
		c->done--;
}

/* ---- The loop ---------------------------------------------------------------------------- */

static int depth;

u32 ldh_poll(long irqs)
{
	int turns = 0;

	depth++;
	ldh_jiffies();
	if (irqs > 0)
		ldh_irq_dispatch(irqs);
	/* Bounded: a driver that keeps rescheduling itself must not starve the
	 * wait for the next interrupt and the frames of the kernel. */
	while (turns++ < 16) {
		bool ran = false;
		ran |= ldh_napi_run();
		ran |= run_tasklets();
		ran |= run_timers();
		ran |= run_works();
		if (!ran)
			break;
	}
	if (depth == 1)
		ldh_net_watchdog();
	depth--;
	if (ldh_napi_run_pending())
		return ldh_host_rx_room() ? 0 : 1;
	return next_timer(1000);
}

void ldh_run_events(unsigned int ms)
{
	long came = ldh_host_wait_irq(ms);

	ldh_jiffies();
	ldh_poll(came > 0 ? came : 0);
}
