// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: the small library - strings, bit searching, randomness,
// CRC, checksums of the Internet protocols, sorting, the rtnl lock, port I/O
// (absent).

#include <ldhost/linux.h>
#include <ldhost/host.h>

/* ---- Strings ------------------------------------------------------------ */

size_t ldh_strlen(const char *s)
{
	const char *p = s;

	while (*p)
		p++;
	return (size_t)(p - s);
}

size_t ldh_strnlen(const char *s, size_t max)
{
	size_t n = 0;

	while (n < max && s[n])
		n++;
	return n;
}

char *ldh_strcpy(char *dst, const char *src)
{
	char *d = dst;

	while ((*d++ = *src++))
		;
	return dst;
}

char *ldh_strncpy(char *dst, const char *src, size_t n)
{
	size_t i = 0;

	for (; i < n && src[i]; i++)
		dst[i] = src[i];
	for (; i < n; i++)
		dst[i] = '\0';
	return dst;
}

size_t ldh_strlcpy(char *dst, const char *src, size_t size)
{
	size_t len = strlen(src);

	if (size) {
		size_t n = len >= size ? size - 1 : len;
		memcpy(dst, src, n);
		dst[n] = '\0';
	}
	return len;
}

ssize_t ldh_strscpy(char *dst, const char *src, size_t size)
{
	size_t i;

	if (size == 0)
		return -E2BIG;
	for (i = 0; i < size; i++) {
		dst[i] = src[i];
		if (!src[i])
			return (ssize_t)i;
	}
	dst[size - 1] = '\0';
	return -E2BIG;
}

char *ldh_strcat(char *dst, const char *src)
{
	strcpy(dst + strlen(dst), src);
	return dst;
}

char *ldh_strncat(char *dst, const char *src, size_t n)
{
	char *d = dst + strlen(dst);

	while (n-- && *src)
		*d++ = *src++;
	*d = '\0';
	return dst;
}

int ldh_strcmp(const char *a, const char *b)
{
	while (*a && *a == *b) {
		a++;
		b++;
	}
	return (unsigned char)*a - (unsigned char)*b;
}

int ldh_strncmp(const char *a, const char *b, size_t n)
{
	for (; n; n--, a++, b++) {
		if (*a != *b)
			return (unsigned char)*a - (unsigned char)*b;
		if (!*a)
			break;
	}
	return 0;
}

static int lower(int c)
{
	return (c >= 'A' && c <= 'Z') ? c + 32 : c;
}

int ldh_strcasecmp(const char *a, const char *b)
{
	while (*a && lower(*a) == lower(*b)) {
		a++;
		b++;
	}
	return lower((unsigned char)*a) - lower((unsigned char)*b);
}

int ldh_strncasecmp(const char *a, const char *b, size_t n)
{
	for (; n; n--, a++, b++) {
		if (lower(*a) != lower(*b))
			return lower((unsigned char)*a) - lower((unsigned char)*b);
		if (!*a)
			break;
	}
	return 0;
}

char *ldh_strchr(const char *s, int c)
{
	for (; *s != (char)c; s++)
		if (!*s)
			return NULL;
	return (char *)s;
}

char *ldh_strrchr(const char *s, int c)
{
	const char *last = NULL;

	do {
		if (*s == (char)c)
			last = s;
	} while (*s++);
	return (char *)last;
}

char *ldh_strstr(const char *s, const char *needle)
{
	size_t n = strlen(needle);

	if (!n)
		return (char *)s;
	for (; *s; s++)
		if (!strncmp(s, needle, n))
			return (char *)s;
	return NULL;
}

void *ldh_memchr(const void *s, int c, size_t n)
{
	const unsigned char *p = s;

	for (; n; n--, p++)
		if (*p == (unsigned char)c)
			return (void *)p;
	return NULL;
}

void *ldh_memchr_inv(const void *s, int c, size_t n)
{
	const unsigned char *p = s;

	for (; n; n--, p++)
		if (*p != (unsigned char)c)
			return (void *)p;
	return NULL;
}

char *ldh_kstrdup(const char *s, gfp_t gfp)
{
	size_t n;
	char *d;

	if (!s)
		return NULL;
	n = strlen(s) + 1;
	d = kmalloc(n, gfp);
	if (d)
		memcpy(d, s, n);
	return d;
}

void *ldh_kmemdup(const void *src, size_t len, gfp_t gfp)
{
	void *d = kmalloc(len, gfp);

	if (d)
		memcpy(d, src, len);
	return d;
}

/* ---- Bits --------------------------------------------------------------------- */

unsigned long find_next_bit(const unsigned long *addr, unsigned long size, unsigned long offset)
{
	for (; offset < size; offset++) {
		unsigned long word = addr[BIT_WORD(offset)] >> (offset % BITS_PER_LONG);
		if (!word) {
			offset |= BITS_PER_LONG - 1;
			continue;
		}
		offset += __ffs(word);
		return offset < size ? offset : size;
	}
	return size;
}

unsigned long find_next_zero_bit(const unsigned long *addr, unsigned long size, unsigned long offset)
{
	for (; offset < size; offset++)
		if (!test_bit(offset, addr))
			return offset;
	return size;
}

/* ---- Randomness: not for keys, for addresses and back-off ------------------ */

static u64 random_state;

u32 get_random_u32(void)
{
	u64 x = random_state;

	if (!x)
		x = ldh_host_uptime_ns() ^ 0x9E3779B97F4A7C15ULL;
	x ^= x << 13;
	x ^= x >> 7;
	x ^= x << 17;
	random_state = x;
	return (u32)(x >> 16);
}

void get_random_bytes(void *buf, size_t len)
{
	u8 *b = buf;

	while (len) {
		u32 r = get_random_u32();
		size_t n = len < 4 ? len : 4;
		memcpy(b, &r, n);
		b += n;
		len -= n;
	}
}

void eth_random_addr(u8 *addr)
{
	get_random_bytes(addr, ETH_ALEN);
	addr[0] &= 0xfe;
	addr[0] |= 0x02;
}

/* ---- CRC ---------------------------------------------------------------------- */

u32 crc32_le(u32 crc, const unsigned char *p, size_t len)
{
	int i;

	while (len--) {
		crc ^= *p++;
		for (i = 0; i < 8; i++)
			crc = (crc >> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
	}
	return crc;
}

u32 crc32_be(u32 crc, const unsigned char *p, size_t len)
{
	int i;

	while (len--) {
		crc ^= (u32)*p++ << 24;
		for (i = 0; i < 8; i++)
			crc = (crc << 1) ^ ((crc & 0x80000000) ? 0x04c11db7 : 0);
	}
	return crc;
}

void crc8_populate_msb(u8 table[256], u8 polynomial)
{
	int i, j;

	for (i = 0; i < 256; i++) {
		u8 t = (u8)i;
		for (j = 0; j < 8; j++)
			t = (u8)((t << 1) ^ ((t & 0x80) ? polynomial : 0));
		table[i] = t;
	}
}

void crc8_populate_lsb(u8 table[256], u8 polynomial)
{
	int i, j;

	for (i = 0; i < 256; i++) {
		u8 t = (u8)i;
		for (j = 0; j < 8; j++)
			t = (u8)((t >> 1) ^ ((t & 1) ? polynomial : 0));
		table[i] = t;
	}
}

u8 crc8(const u8 table[256], const u8 *pdata, size_t nbytes, u8 crc)
{
	while (nbytes--)
		crc = table[(crc ^ *pdata++) & 0xff];
	return crc;
}

/* ---- Checksums of the Internet protocols ------------------------------------------ */

__wsum csum_partial(const void *buff, int len, __wsum sum)
{
	const u8 *b = buff;
	u64 acc = sum;
	int i;

	for (i = 0; i + 1 < len; i += 2)
		acc += (u32)b[i] | ((u32)b[i + 1] << 8);
	if (len & 1)
		acc += b[len - 1];
	while (acc >> 32)
		acc = (acc & 0xffffffff) + (acc >> 32);
	return (__wsum)acc;
}

__sum16 csum_fold(__wsum csum)
{
	u32 sum = csum;

	sum = (sum & 0xffff) + (sum >> 16);
	sum = (sum & 0xffff) + (sum >> 16);
	return (__sum16)~sum;
}

__sum16 ip_fast_csum(const void *iph, unsigned int ihl)
{
	return csum_fold(csum_partial(iph, ihl * 4, 0));
}

__wsum csum_tcpudp_nofold(__be32 saddr, __be32 daddr, u32 len, u8 proto, __wsum sum)
{
	u64 s = sum;

	s += saddr;
	s += daddr;
	s += (u32)htons((u16)len) + ((u32)htons(proto));
	while (s >> 32)
		s = (s & 0xffffffff) + (s >> 32);
	return (__wsum)s;
}

__sum16 csum_ipv6_magic(const struct in6_addr *saddr, const struct in6_addr *daddr, u32 len, u8 proto, __wsum sum)
{
	u64 s = sum;
	int i;

	for (i = 0; i < 4; i++) {
		s += saddr->s6_addr32[i];
		s += daddr->s6_addr32[i];
	}
	s += htonl(len);
	s += htonl(proto);
	while (s >> 32)
		s = (s & 0xffffffff) + (s >> 32);
	return csum_fold((__wsum)s);
}

int ipv6_skip_exthdr(const struct sk_buff *skb, int start, u8 *nexthdrp, __be16 *frag_offp)
{
	u8 nexthdr = *nexthdrp;

	*frag_offp = 0;
	while (ipv6_ext_hdr(nexthdr)) {
		struct ipv6_opt_hdr hdr;
		int len;

		if (nexthdr == IPPROTO_NONE)
			return -1;
		if (skb_copy_bits(skb, start, &hdr, sizeof(hdr)) < 0)
			return -1;
		if (nexthdr == IPPROTO_FRAGMENT) {
			__be16 off;
			if (skb_copy_bits(skb, start + 2, &off, sizeof(off)) < 0)
				return -1;
			*frag_offp = off;
			len = 8;
		} else if (nexthdr == 51) {
			len = (hdr.hdrlen + 2) << 2;
		} else {
			len = (hdr.hdrlen + 1) << 3;
		}
		nexthdr = hdr.nexthdr;
		start += len;
	}
	*nexthdrp = nexthdr;
	return start;
}

/* ---- Sorting (heap sort: no recursion, no extra memory) -------------------------- */

static void swap_bytes(void *a, void *b, int size)
{
	u8 *x = a, *y = b;

	while (size--) {
		u8 t = *x;
		*x++ = *y;
		*y++ = t;
	}
}

void sort(void *base, size_t num, size_t size, int (*cmp)(const void *, const void *),
	  void (*swap_fn)(void *, void *, int))
{
	u8 *b = base;
	size_t i, n;

	if (!swap_fn)
		swap_fn = swap_bytes;
	if (num < 2)
		return;
	for (i = num / 2; i-- > 0;) {
		size_t r = i;
		for (;;) {
			size_t c = 2 * r + 1;
			if (c >= num)
				break;
			if (c + 1 < num && cmp(b + c * size, b + (c + 1) * size) < 0)
				c++;
			if (cmp(b + r * size, b + c * size) >= 0)
				break;
			swap_fn(b + r * size, b + c * size, (int)size);
			r = c;
		}
	}
	for (n = num - 1; n > 0; n--) {
		size_t r = 0;
		swap_fn(b, b + n * size, (int)size);
		for (;;) {
			size_t c = 2 * r + 1;
			if (c >= n)
				break;
			if (c + 1 < n && cmp(b + c * size, b + (c + 1) * size) < 0)
				c++;
			if (cmp(b + r * size, b + c * size) >= 0)
				break;
			swap_fn(b + r * size, b + c * size, (int)size);
			r = c;
		}
	}
}

/* ---- The rtnl lock: one thread, a counter for lockdep-style checks ---------- */

static int rtnl_held;

void rtnl_lock(void)
{
	rtnl_held++;
}

void rtnl_unlock(void)
{
	rtnl_held--;
}

int rtnl_trylock(void)
{
	rtnl_held++;
	return 1;
}

int rtnl_is_locked(void)
{
	return rtnl_held != 0;
}

/* ---- Port I/O: SYS_DEVICE_PORT, inside an I/O BAR of the held function --------- */

u32 ldh_port_in(unsigned long port, int width)
{
	s64 v = ldh_host_port((u32)port, (u32)width, 0, 0);
	static bool said;

	if (v < 0) {
		if (!said) {
			said = true;
			pr_warn("port I/O (in%c 0x%lx) refused by the kernel (%lld)\n",
				width == 1 ? 'b' : width == 2 ? 'w' : 'l', port, (long long)v);
		}
		return width == 1 ? 0xff : width == 2 ? 0xffff : 0xffffffff;
	}
	return (u32)v;
}

void ldh_port_out(unsigned long port, u32 value, int width)
{
	s64 v = ldh_host_port((u32)port, (u32)width, 1, value);
	static bool said;

	if (v < 0 && !said) {
		said = true;
		pr_warn("port I/O (out%c 0x%lx) refused by the kernel (%lld)\n",
			width == 1 ? 'b' : width == 2 ? 'w' : 'l', port, (long long)v);
	}
}
