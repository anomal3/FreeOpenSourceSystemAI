// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: functions the Atheros 802.11n driver ath9k calls beyond the
// rest of the layer (20.12; see include/ldhost/wdrv.h).

#include <ldhost/linux.h>

void *devm_kmemdup(struct device *dev, const void *src, size_t len, gfp_t gfp)
{
	void *p = devm_kmalloc(dev, len, gfp);

	if (p)
		memcpy(p, src, len);
	return p;
}

/* ---- kthread (mt76, 20.12; see wdrv.h) ---------------------------------------- */

struct ldh_kthread {
	struct task_struct task;
	int (*fn)(void *);
	void *data;
	struct work_struct work;
	bool running;	/* its function is on the stack now */
	bool again;	/* woken while running: call once more */
	bool asleep;	/* it called schedule(): return and wait */
	bool stopped;	/* kthread_stop() or the function ended */
	bool parked;
};

/* The kthread whose function runs now (the innermost one). */
static struct ldh_kthread *kthread_now;

static void kthread_turn(struct work_struct *w)
{
	struct ldh_kthread *kt = container_of(w, struct ldh_kthread, work);

	if (kt->running) {
		/* Woken from inside itself (a nested turn of the event loop). */
		kt->again = true;
		return;
	}
	do {
		struct ldh_kthread *outer = kthread_now;
		struct task_struct *was = ldh_current;

		kt->again = false;
		if (kt->stopped || kt->parked)
			return;
		kt->running = true;
		kt->asleep = false;
		kthread_now = kt;
		ldh_current = &kt->task;
		kt->fn(kt->data);
		ldh_current = was;
		kthread_now = outer;
		kt->running = false;
		/* Returned without going to sleep: the thread has ended. */
		if (!kt->asleep)
			kt->stopped = true;
	} while (kt->again);
}

struct task_struct *ldh_kthread_create(int (*fn)(void *), void *data, const char *fmt, ...)
{
	struct ldh_kthread *kt = kzalloc(sizeof(*kt), GFP_KERNEL);
	va_list args;

	if (!kt)
		return ERR_PTR(-ENOMEM);
	kt->fn = fn;
	kt->data = data;
	va_start(args, fmt);
	vsnprintf(kt->task.comm, sizeof(kt->task.comm), fmt, args);
	va_end(args);
	kt->task.pid = 2;
	kt->task.ldh_kthread = kt;
	INIT_WORK(&kt->work, kthread_turn);
	return &kt->task;
}

int ldh_wake_up_process(struct task_struct *t)
{
	struct ldh_kthread *kt = t ? t->ldh_kthread : NULL;

	if (!kt)
		return 1;
	if (kt->stopped)
		return 0;
	if (kt->running)
		kt->again = true;
	else
		queue_work(system_wq, &kt->work);
	return 1;
}

void ldh_schedule(void)
{
	struct ldh_kthread *kt = kthread_now;

	if (kt && ldh_current == &kt->task) {
		kt->asleep = true;
		return;
	}
	ldh_run_events(1);
}

bool kthread_should_stop(void)
{
	struct ldh_kthread *kt = kthread_now;

	return !kt || ldh_current != &kt->task || kt->stopped || kt->asleep;
}

int kthread_stop(struct task_struct *t)
{
	struct ldh_kthread *kt = t->ldh_kthread;

	kt->stopped = true;
	cancel_work(&kt->work);
	if (!kt->running)
		kfree(kt);
	return 0;
}

int kthread_park(struct task_struct *t)
{
	struct ldh_kthread *kt = t->ldh_kthread;

	kt->parked = true;
	return 0;
}

void kthread_unpark(struct task_struct *t)
{
	struct ldh_kthread *kt = t->ldh_kthread;

	kt->parked = false;
	if (!kt->stopped)
		queue_work(system_wq, &kt->work);
}

/* ---- page_pool (mt76, 20.12; see wdrv.h) -------------------------------------- */

struct page_pool *page_pool_create(const struct page_pool_params *params)
{
	struct page_pool *pool;

	if (params->order > MAX_PAGE_ORDER)
		return ERR_PTR(-EINVAL);
	pool = kzalloc(sizeof(*pool), GFP_KERNEL);
	if (!pool)
		return ERR_PTR(-ENOMEM);
	pool->p = *params;
	return pool;
}

void page_pool_destroy(struct page_pool *pool)
{
	if (IS_ERR_OR_NULL(pool))
		return;
	if (pool->frag_page)
		put_page(pool->frag_page);
	kfree(pool);
}

struct page *page_pool_alloc_pages(struct page_pool *pool, gfp_t gfp)
{
	struct page *page = alloc_pages(gfp, pool->p.order);

	if (page)
		page->pp = pool;
	return page;
}

struct page *page_pool_alloc_frag(struct page_pool *pool, unsigned int *offset, unsigned int size, gfp_t gfp)
{
	unsigned int max = PAGE_SIZE << pool->p.order;
	struct page *page;

	size = ALIGN(size, SMP_CACHE_BYTES);
	if (size > max)
		return NULL;
	/* The pool's own reference on a page it cuts from goes when the page
	 * is full; the fragments hold theirs. */
	if (pool->frag_page && pool->frag_offset + size > max) {
		put_page(pool->frag_page);
		pool->frag_page = NULL;
	}
	if (!pool->frag_page) {
		page = page_pool_alloc_pages(pool, gfp);
		if (!page)
			return NULL;
		pool->frag_page = page;
		pool->frag_offset = 0;
	}
	page = pool->frag_page;
	*offset = pool->frag_offset;
	pool->frag_offset += size;
	get_page(page);
	return page;
}

/* ---- ath10k (21.12) ----------------------------------------------------------- */

/* Append `src` to the string in `dst` of `size` bytes; the length it tried. */
size_t strlcat(char *dst, const char *src, size_t size)
{
	size_t have = strnlen(dst, size);
	size_t add = strlen(src);

	if (have == size)
		return size + add;
	if (add >= size - have) {
		memcpy(dst + have, src, size - have - 1);
		dst[size - 1] = '\0';
	} else {
		memcpy(dst + have, src, add + 1);
	}
	return have + add;
}

/* ---- brcmfmac (21.12): string helpers (see wdrv.h) ------------------------------ */

char *ldh_strsep(char **s, const char *ct)
{
	char *begin = *s, *end;

	if (!begin)
		return NULL;
	for (end = begin; *end && !strchr(ct, *end); end++)
		;
	if (*end) {
		*end++ = '\0';
		*s = end;
	} else {
		*s = NULL;
	}
	return begin;
}

char *ldh_strreplace(char *s, char old, char new)
{
	for (; *s; ++s)
		if (*s == old)
			*s = new;
	return s;
}

char *ldh_skip_spaces(const char *s)
{
	while (isspace(*s))
		++s;
	return (char *)s;
}

char *ldh_strchrnul(const char *s, int c)
{
	while (*s && *s != (char)c)
		s++;
	return (char *)s;
}

char *ldh_strnstr(const char *s1, const char *s2, size_t len)
{
	size_t l2 = strlen(s2);

	if (!l2)
		return (char *)s1;
	while (len >= l2) {
		len--;
		if (!memcmp(s1, s2, l2))
			return (char *)s1;
		s1++;
	}
	return NULL;
}
