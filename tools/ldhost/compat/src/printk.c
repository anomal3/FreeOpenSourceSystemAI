// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: formatted output - vsnprintf with the extensions drivers use
// (%pM, %pm, %pI4, %pI6, %pa, %pad, %pS, %pe, %*ph), printk and the dev_/netdev_
// lines, BUG and WARN. Every line goes to the host's log as one write.

#include <ldhost/linux.h>
#include <ldhost/host.h>

const char hex_asc[] = "0123456789abcdef";
static const char hex_asc_upper[] = "0123456789ABCDEF";

int hex_to_bin(unsigned char ch)
{
	if (ch >= '0' && ch <= '9')
		return ch - '0';
	ch |= 0x20;
	if (ch >= 'a' && ch <= 'f')
		return ch - 'a' + 10;
	return -1;
}

struct out {
	char *buf;
	size_t size;
	size_t len;
};

static void put(struct out *o, char c)
{
	if (o->len + 1 < o->size)
		o->buf[o->len] = c;
	o->len++;
}

static void puts_n(struct out *o, const char *s, size_t n)
{
	while (n--)
		put(o, *s++);
}

#define F_LEFT 1
#define F_ZERO 2
#define F_PLUS 4
#define F_SPACE 8
#define F_ALT 16
#define F_UPPER 32
#define F_SIGNED 64

static void number(struct out *o, unsigned long long v, int base, int width, int prec, int flags, bool negative)
{
	char tmp[24];
	int n = 0;
	const char *digits = (flags & F_UPPER) ? hex_asc_upper : hex_asc;
	char sign = 0;
	const char *prefix = "";
	int pad;

	if (negative)
		sign = '-';
	else if (flags & F_PLUS)
		sign = '+';
	else if (flags & F_SPACE)
		sign = ' ';
	if ((flags & F_ALT) && v != 0) {
		if (base == 16)
			prefix = (flags & F_UPPER) ? "0X" : "0x";
		else if (base == 8)
			prefix = "0";
	}
	if (v == 0 && prec != 0)
		tmp[n++] = '0';
	while (v) {
		tmp[n++] = digits[v % base];
		v /= base;
	}
	if (prec < n)
		prec = n;
	pad = width - prec - (sign ? 1 : 0) - (int)strlen(prefix);
	if (!(flags & (F_LEFT | F_ZERO)))
		while (pad-- > 0)
			put(o, ' ');
	if (sign)
		put(o, sign);
	puts_n(o, prefix, strlen(prefix));
	if (!(flags & F_LEFT) && (flags & F_ZERO))
		while (pad-- > 0)
			put(o, '0');
	while (prec-- > n)
		put(o, '0');
	while (n)
		put(o, tmp[--n]);
	while (pad-- > 0)
		put(o, ' ');
}

static void string(struct out *o, const char *s, int width, int prec, int flags)
{
	size_t n;

	if (!s)
		s = "(null)";
	n = prec >= 0 ? strnlen(s, (size_t)prec) : strlen(s);
	if (!(flags & F_LEFT))
		while (width-- > (int)n)
			put(o, ' ');
	puts_n(o, s, n);
	while (width-- > (int)n)
		put(o, ' ');
}

static const char *pointer(struct out *o, const char *fmt, const void *p, int width, int prec, int flags)
{
	const u8 *b = p;
	int i;

	switch (*fmt) {
	case 'V': {
		/* %pV: a struct va_format (iwlwifi's messages, 13.12). */
		const struct va_format *vaf = p;
		char tmp[512];
		va_list va;
		int n;

		fmt++;
		if (!vaf)
			return fmt;
		va_copy(va, *vaf->va);
		n = vsnprintf(tmp, sizeof(tmp), vaf->fmt, va);
		va_end(va);
		puts_n(o, tmp, min_t(size_t, (size_t)max(n, 0), sizeof(tmp) - 1));
		return fmt;
	}
	case 'M':
	case 'm': {
		bool colons = *fmt == 'M';
		fmt++;
		if (*fmt == 'R' || *fmt == 'F')
			fmt++;
		if (!p) {
			string(o, "(null)", width, -1, flags);
			return fmt;
		}
		for (i = 0; i < 6; i++) {
			put(o, hex_asc_hi(b[i]));
			put(o, hex_asc_lo(b[i]));
			if (colons && i < 5)
				put(o, ':');
		}
		return fmt;
	}
	case 'I':
	case 'i':
		fmt++;
		if (*fmt == '4') {
			fmt++;
			for (i = 0; i < 4; i++) {
				number(o, b[i], 10, 0, -1, 0, false);
				if (i < 3)
					put(o, '.');
			}
			return fmt;
		}
		if (*fmt == '6') {
			fmt++;
			if (*fmt == 'c')
				fmt++;
			for (i = 0; i < 16; i += 2) {
				number(o, ((unsigned)b[i] << 8) | b[i + 1], 16, 0, -1, 0, false);
				if (i < 14)
					put(o, ':');
			}
			return fmt;
		}
		break;
	case 'a':
		fmt++;
		if (*fmt == 'd' || *fmt == 'p')
			fmt++;
		number(o, p ? *(const u64 *)p : 0, 16, 18, -1, F_ALT | F_ZERO, false);
		return fmt;
	case 'h': {
		char sep = ' ';
		int n = width > 0 ? width : 1;
		fmt++;
		if (*fmt == 'C' || *fmt == 'D' || *fmt == 'N') {
			sep = *fmt == 'C' ? ':' : *fmt == 'D' ? '-' : 0;
			fmt++;
		}
		for (i = 0; i < n && i < 64; i++) {
			put(o, hex_asc_hi(b[i]));
			put(o, hex_asc_lo(b[i]));
			if (sep && i + 1 < n)
				put(o, sep);
		}
		return fmt;
	}
	case 'e':
		fmt++;
		put(o, '-');
		number(o, (unsigned long long)-(long)p, 10, 0, -1, 0, false);
		return fmt;
	case 'S':
	case 's':
	case 'B':
	case 'F':
	case 'f':
		fmt++;
		if (*fmt == 'R')
			fmt++;
		break;
	case 'U':
		fmt++;
		if (*fmt == 'b' || *fmt == 'B' || *fmt == 'l' || *fmt == 'L')
			fmt++;
		for (i = 0; i < 16; i++) {
			put(o, hex_asc_hi(b[i]));
			put(o, hex_asc_lo(b[i]));
			if (i == 3 || i == 5 || i == 7 || i == 9)
				put(o, '-');
		}
		return fmt;
	default:
		break;
	}
	/* Unknown extension (or none): the pointer, as hex. */
	while ((*fmt >= 'a' && *fmt <= 'z') || (*fmt >= 'A' && *fmt <= 'Z') || (*fmt >= '0' && *fmt <= '9'))
		fmt++;
	number(o, (unsigned long)p, 16, width, prec, flags | F_ALT, false);
	return fmt;
}

int vsnprintf(char *buf, size_t size, const char *fmt, va_list args)
{
	struct out o = { buf, size, 0 };

	while (*fmt) {
		int flags = 0, width = -1, prec = -1, len = 0;
		char c = *fmt++;

		if (c != '%') {
			put(&o, c);
			continue;
		}
		for (;;) {
			c = *fmt;
			if (c == '-') flags |= F_LEFT;
			else if (c == '0') flags |= F_ZERO;
			else if (c == '+') flags |= F_PLUS;
			else if (c == ' ') flags |= F_SPACE;
			else if (c == '#') flags |= F_ALT;
			else break;
			fmt++;
		}
		if (*fmt == '*') {
			width = va_arg(args, int);
			if (width < 0) {
				flags |= F_LEFT;
				width = -width;
			}
			fmt++;
		} else {
			while (*fmt >= '0' && *fmt <= '9')
				width = (width < 0 ? 0 : width * 10) + (*fmt++ - '0');
		}
		if (*fmt == '.') {
			fmt++;
			prec = 0;
			if (*fmt == '*') {
				prec = va_arg(args, int);
				fmt++;
			} else {
				while (*fmt >= '0' && *fmt <= '9')
					prec = prec * 10 + (*fmt++ - '0');
			}
		}
		/* len: 0 int, 1 long, 2 long long, -1 short, -2 char, 3 size_t */
		for (;;) {
			c = *fmt;
			if (c == 'h') len = len == -1 ? -2 : -1;
			else if (c == 'l') len = len == 1 ? 2 : 1;
			else if (c == 'L' || c == 'q' || c == 'j') len = 2;
			else if (c == 'z' || c == 'Z' || c == 't') len = 3;
			else break;
			fmt++;
		}
		c = *fmt++;
		switch (c) {
		case 'd':
		case 'i': {
			long long v;
			if (len == 2) v = va_arg(args, long long);
			else if (len == 1 || len == 3) v = va_arg(args, long);
			else v = va_arg(args, int);
			if (len == -1) v = (short)v;
			if (len == -2) v = (signed char)v;
			number(&o, v < 0 ? (unsigned long long)-v : (unsigned long long)v, 10, width, prec, flags, v < 0);
			break;
		}
		case 'u':
		case 'x':
		case 'X':
		case 'o': {
			unsigned long long v;
			if (len == 2) v = va_arg(args, unsigned long long);
			else if (len == 1 || len == 3) v = va_arg(args, unsigned long);
			else v = va_arg(args, unsigned int);
			if (len == -1) v = (unsigned short)v;
			if (len == -2) v = (unsigned char)v;
			if (c == 'X')
				flags |= F_UPPER;
			number(&o, v, c == 'u' ? 10 : c == 'o' ? 8 : 16, width, prec, flags, false);
			break;
		}
		case 'c': {
			int w = width;
			if (!(flags & F_LEFT))
				while (--w > 0)
					put(&o, ' ');
			put(&o, (char)va_arg(args, int));
			while (--w > 0)
				put(&o, ' ');
			break;
		}
		case 's':
			string(&o, va_arg(args, const char *), width, prec, flags);
			break;
		case 'p':
			fmt = pointer(&o, fmt, va_arg(args, const void *), width, prec, flags);
			break;
		case '%':
			put(&o, '%');
			break;
		case 'n':
			(void)va_arg(args, void *);
			break;
		case '\0':
			fmt--;
			break;
		default:
			put(&o, '%');
			put(&o, c);
			break;
		}
	}
	if (size)
		buf[o.len < size ? o.len : size - 1] = '\0';
	return (int)o.len;
}

int vscnprintf(char *buf, size_t size, const char *fmt, va_list args)
{
	int n = vsnprintf(buf, size, fmt, args);

	if (size == 0)
		return 0;
	return (size_t)n < size ? n : (int)size - 1;
}

int snprintf(char *buf, size_t size, const char *fmt, ...)
{
	va_list args;
	int n;

	va_start(args, fmt);
	n = vsnprintf(buf, size, fmt, args);
	va_end(args);
	return n;
}

int scnprintf(char *buf, size_t size, const char *fmt, ...)
{
	va_list args;
	int n;

	va_start(args, fmt);
	n = vscnprintf(buf, size, fmt, args);
	va_end(args);
	return n;
}

int sprintf(char *buf, const char *fmt, ...)
{
	va_list args;
	int n;

	va_start(args, fmt);
	n = vsnprintf(buf, INT_MAX, fmt, args);
	va_end(args);
	return n;
}

char *kvasprintf(gfp_t gfp, const char *fmt, va_list args)
{
	va_list copy;
	int n;
	char *s;

	va_copy(copy, args);
	n = vsnprintf(NULL, 0, fmt, copy);
	va_end(copy);
	s = kmalloc(n + 1, gfp);
	if (s)
		vsnprintf(s, n + 1, fmt, args);
	return s;
}

char *kasprintf(gfp_t gfp, const char *fmt, ...)
{
	va_list args;
	char *s;

	va_start(args, fmt);
	s = kvasprintf(gfp, fmt, args);
	va_end(args);
	return s;
}

/* The log. A line without its newline waits for KERN_CONT pieces; a line is
 * sent whole, with "ldhost: " in front, so that lines of Linux stand out in
 * the system log among the kernel's own. */
static char line[512];
static size_t line_len;

static void flush_line(void)
{
	char out[sizeof(line) + 16];
	size_t n = 0;
	const char *prefix = "ldhost: ";

	if (!line_len)
		return;
	while (*prefix)
		out[n++] = *prefix++;
	memcpy(out + n, line, line_len);
	n += line_len;
	out[n++] = '\n';
	ldh_host_log(out, n);
	line_len = 0;
}

int vprintk(const char *fmt, va_list args)
{
	char text[512];
	const char *p = text;
	int n;

	n = vscnprintf(text, sizeof(text), fmt, args);
	while (*p == KERN_SOH_ASCII && p[1]) {
		if (p[1] != 'c')
			flush_line();
		p += 2;
	}
	for (; *p; p++) {
		if (*p == '\n') {
			flush_line();
			continue;
		}
		if (line_len < sizeof(line) - 1)
			line[line_len++] = *p;
	}
	return n;
}

int printk(const char *fmt, ...)
{
	va_list args;
	int n;

	va_start(args, fmt);
	n = vprintk(fmt, args);
	va_end(args);
	return n;
}

void dev_printk(const char *level, const struct device *dev, const char *fmt, ...)
{
	char text[384];
	va_list args;

	va_start(args, fmt);
	vscnprintf(text, sizeof(text), fmt, args);
	va_end(args);
	if (dev)
		printk("%s%s %s: %s", level, dev_driver_string(dev), dev_name(dev), text);
	else
		printk("%s(NULL device *): %s", level, text);
}

void netdev_printk(const char *level, const struct net_device *dev, const char *fmt, ...)
{
	char text[384];
	va_list args;

	va_start(args, fmt);
	vscnprintf(text, sizeof(text), fmt, args);
	va_end(args);
	if (dev && dev->dev.parent)
		printk("%s%s %s %s: %s", level, dev_driver_string(dev->dev.parent), dev_name(dev->dev.parent),
		       dev->name, text);
	else if (dev)
		printk("%s%s: %s", level, dev->name, text);
	else
		printk("%s(NULL net_device): %s", level, text);
}

void print_hex_dump(const char *level, const char *prefix_str, int prefix_type, int rowsize, int groupsize,
		    const void *buf, size_t len, bool ascii)
{
	const u8 *b = buf;
	size_t i, j;
	char row[3 * 32 + 32 + 4];

	(void)groupsize;
	if (rowsize != 16 && rowsize != 32)
		rowsize = 16;
	for (i = 0; i < len; i += rowsize) {
		size_t n = 0;
		for (j = 0; j < (size_t)rowsize && i + j < len; j++) {
			row[n++] = hex_asc_hi(b[i + j]);
			row[n++] = hex_asc_lo(b[i + j]);
			row[n++] = ' ';
		}
		if (ascii) {
			row[n++] = ' ';
			for (j = 0; j < (size_t)rowsize && i + j < len; j++)
				row[n++] = (b[i + j] >= 0x20 && b[i + j] < 0x7f) ? (char)b[i + j] : '.';
		}
		row[n] = '\0';
		if (prefix_type == DUMP_PREFIX_OFFSET)
			printk("%s%s%.8zx: %s\n", level, prefix_str, i, row);
		else if (prefix_type == DUMP_PREFIX_ADDRESS)
			printk("%s%s%p: %s\n", level, prefix_str, b + i, row);
		else
			printk("%s%s%s\n", level, prefix_str, row);
	}
}

void ldh_bug(const char *file, int line_no)
{
	char text[256];
	int n;

	flush_line();
	n = scnprintf(text, sizeof(text), "ldhost: BUG at %s:%d\n", file, line_no);
	ldh_host_abort(text, n);
}

void ldh_warn(const char *file, int line_no)
{
	printk(KERN_WARNING "WARNING at %s:%d\n", file, line_no);
}

/* Numbers from text. */
unsigned long simple_strtoul(const char *cp, char **endp, unsigned int base)
{
	unsigned long v = 0;
	int d;

	if (base == 0) {
		base = 10;
		if (cp[0] == '0') {
			base = 8;
			if ((cp[1] | 0x20) == 'x') {
				base = 16;
				cp += 2;
			}
		}
	} else if (base == 16 && cp[0] == '0' && (cp[1] | 0x20) == 'x') {
		cp += 2;
	}
	while ((d = hex_to_bin((unsigned char)*cp)) >= 0 && (unsigned int)d < base) {
		v = v * base + d;
		cp++;
	}
	if (endp)
		*endp = (char *)cp;
	return v;
}

int kstrtoul(const char *s, unsigned int base, unsigned long *res)
{
	char *end;

	if (*s == '+')
		s++;
	if (!*s)
		return -EINVAL;
	*res = simple_strtoul(s, &end, base);
	if (*end == '\n')
		end++;
	return *end ? -EINVAL : 0;
}

int kstrtol(const char *s, unsigned int base, long *res)
{
	unsigned long v;
	int neg = *s == '-';
	int r = kstrtoul(s + neg, base, &v);

	if (r)
		return r;
	*res = neg ? -(long)v : (long)v;
	return 0;
}

#define KSTRTO(name, type, via, viatype, lo, hi) \
	int name(const char *s, unsigned int base, type *res) \
	{ viatype v; int r = via(s, base, &v); if (r) return r; if (v < (lo) || v > (hi)) return -ERANGE; *res = (type)v; return 0; }
KSTRTO(kstrtouint, unsigned int, kstrtoul, unsigned long, 0, UINT_MAX)
KSTRTO(kstrtoint, int, kstrtol, long, INT_MIN, INT_MAX)
KSTRTO(kstrtou8, u8, kstrtoul, unsigned long, 0, U8_MAX)
KSTRTO(kstrtou16, u16, kstrtoul, unsigned long, 0, U16_MAX)
KSTRTO(kstrtou32, u32, kstrtoul, unsigned long, 0, U32_MAX)

int kstrtobool(const char *s, bool *res)
{
	if (!s)
		return -EINVAL;
	switch (s[0]) {
	case 'y': case 'Y': case 't': case 'T': case '1':
		*res = true;
		return 0;
	case 'n': case 'N': case 'f': case 'F': case '0':
		*res = false;
		return 0;
	case 'o': case 'O':
		if ((s[1] | 0x20) == 'n') { *res = true; return 0; }
		if ((s[1] | 0x20) == 'f') { *res = false; return 0; }
		break;
	}
	return -EINVAL;
}
