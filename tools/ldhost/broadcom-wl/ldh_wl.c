// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// Broadcom wl in the driver host (21.12): the loader of its closed part.
//
// Broadcom's hybrid driver is an open layer (src/: the OSL of linux_osl.c,
// wl_linux.c, wl_cfg80211_hybrid.c - ISC, built here like a module of Linux)
// and a closed relocatable object, lib/wlc_hybrid.o_shipped, which the
// Broadcom licence lets nobody change. FossAi does not distribute it: the
// non-free component broadcom-wl fetches Broadcom's tarball on the user's
// machine (sysupdate, fetch.cfg of the package), checks it and puts the
// object at WL_BLOB_PATH. Here, at module_init, before wl's own:
//
//  * the object is read and its allocated sections are laid out below 2 GiB
//    (ldh_host_map_low): it is built with -mcmodel=kernel - 5 808 relocations
//    R_X86_64_32S want an address in 32 sign-extended bits, which a PIE
//    program does not have; code goes to MAP_JIT pages (written, then run);
//  * its 85 undefined symbols - only the OSL and wl_* of the open layer, no
//    function of Linux - are resolved by name (WL_IMPORTS); every call goes
//    through a stub next to the code ("jmp *addr"): the host itself lies far
//    above 4 GiB, out of reach of a 32-bit PC-relative call; the one data
//    symbol, g_assert_type, gets a copy there (read only by the object);
//  * R_X86_64_64, R_X86_64_PC32/PLT32, R_X86_64_32S/32 are applied - nothing
//    is patched beyond what a linker or the module loader of Linux writes;
//  * the 41 functions of the object the open layer calls (WL_EXPORTS) are
//    stubs here that jump through a pointer set from its symbol table.
//
// Without the object (component not installed, fetch not done) the host
// says so and wl does not start: every export answers 0 (wlc_attach - NULL).

#include <ldhost/linux.h>
#include <ldhost/host.h>

#define WL_BLOB_PATH "/var/lib/broadcom-wl/wlc_hybrid.o_shipped"
/* Broadcom's 6.30.223.271 for x86-64: 7 350 128 bytes (SHA-256 352a6e34...,
 * checked by the fetch); a bigger file is not ours. */
#define WL_BLOB_MAX (16u << 20)

#define WL_IMPORTS(X) \
	X(osl_cached) X(osl_delay) \
	X(osl_dma_alloc_consistent) X(osl_dma_free_consistent) X(osl_dma_map) \
	X(osl_dma_unmap) X(osl_malloc) X(osl_malloced) X(osl_memcmp) X(osl_memcpy) \
	X(osl_memmove) X(osl_memset) X(osl_mfree) X(osl_os_close_image) \
	X(osl_os_get_image_block) X(osl_os_open_image) X(osl_pci_bus) \
	X(osl_pci_read_config) X(osl_pci_slot) X(osl_pci_write_config) \
	X(osl_pcmcia_read_attr) X(osl_pcmcia_write_attr) X(osl_pktalloced) \
	X(osl_pktdata) X(osl_pktdup) X(osl_pktfree) X(osl_pktget) X(osl_pktheadroom) \
	X(osl_pktlen) X(osl_pktlink) X(osl_pktnext) X(osl_pktprio) X(osl_pktpull) \
	X(osl_pktpush) X(osl_pktsetlen) X(osl_pktsetlink) X(osl_pktsetnext) \
	X(osl_pktsetprio) X(osl_pktshared) X(osl_pkttag) X(osl_pkttailroom) \
	X(osl_printf) X(osl_readb) X(osl_readl) X(osl_readw) X(osl_reg_map) \
	X(osl_reg_unmap) X(osl_snprintf) X(osl_sprintf) X(osl_strchr) X(osl_strcmp) \
	X(osl_strcpy) X(osl_strlen) X(osl_strncmp) X(osl_strncpy) X(osl_strrchr) \
	X(osl_sysuptime) X(osl_uncached) X(osl_vsnprintf) X(osl_writeb) \
	X(osl_writel) X(osl_writew) X(wl_add_timer) X(wl_alloc_dma_resources) \
	X(wl_del_timer) X(wl_down) X(wl_dump_ver) X(wl_event) X(wl_event_sync) \
	X(wl_free_timer) X(wl_ifname) X(wl_init) X(wl_init_timer) X(wl_intrsoff) \
	X(wl_intrson) X(wl_intrsrestore) X(wl_monitor) X(wl_osl_pcie_rc) \
	X(wl_pcie_bar1) X(wl_reset) X(wl_sendup) X(wl_set_monitor) \
	X(wl_txflowcontrol) X(wl_up)

#define WL_EXPORTS(X) \
	X(wlc_attach) X(wlc_detach) X(wlc_up) X(wlc_down) \
	X(wlc_init) X(wlc_reset) X(wlc_isr) X(wlc_dpc) X(wlc_ioctl) X(wlc_iovar_op) \
	X(wlc_iovar_getint) X(wlc_iovar_setint) X(wlc_get) X(wlc_set) X(wlc_sendpkt) \
	X(wlc_intrson) X(wlc_intrsoff) X(wlc_intrsrestore) X(wlc_intrsupd) \
	X(wlc_statsupd) X(wlc_chipmatch) X(wlc_calloc) X(wlc_pub) \
	X(wlc_module_register) X(wlc_module_unregister) X(wlc_wlcif_get_by_index) \
	X(wlc_wlcif_stats_get) X(wlc_wowl_wake_reason_process) X(bcm_bprintf) \
	X(bcm_mkiovar) X(bcm_mw_to_qdbm) X(bcm_qdbm_to_mw) X(bcm_parse_tlvs) \
	X(bcm_strtoul) X(getvar) X(pktsetprio) X(si_pci_pmeclr) X(si_pci_sleep) \
	X(wf_channel2mhz) X(wf_chspec_ctlchan) X(wf_mhz2channel)

/* ---- The exports: the open layer calls them, they jump into the object ---------- */

static long ldh_wl_missing(void)
{
	static bool told;

	if (!told) {
		told = true;
		pr_err("broadcom-wl: the closed part of the driver is not loaded\n");
	}
	return 0;
}

/* x86-64 only (the object is x86-64); on other targets the export functions
 * answer 0, so that the layer builds everywhere `cargo xtask check` builds. */
#if defined(__x86_64__)
#define WL_EXPORT_STUB(n) \
	void *ldh_wl_to_##n = (void *)ldh_wl_missing; \
	__asm__(".pushsection .text." #n ",\"ax\",@progbits\n" \
		".globl " #n "\n.type " #n ",@function\n" #n ":\n" \
		"\tjmp *ldh_wl_to_" #n "(%rip)\n" \
		".size " #n ", .-" #n "\n.popsection\n");
#else
#define WL_EXPORT_STUB(n) \
	void *ldh_wl_to_##n = (void *)ldh_wl_missing; \
	long n(void); \
	long n(void) { return ldh_wl_missing(); }
#endif
WL_EXPORTS(WL_EXPORT_STUB)

struct ldh_wl_export {
	const char *name;
	void **slot;
};

#define WL_EXPORT_ENTRY(n) { #n, &ldh_wl_to_##n },
static const struct ldh_wl_export ldh_wl_exports[] = { WL_EXPORTS(WL_EXPORT_ENTRY) };

/* ---- The imports: the open layer gives them to the object ------------------------- */

#define WL_IMPORT_DECL(n) extern char n[];
WL_IMPORTS(WL_IMPORT_DECL)
extern uint32_t g_assert_type;

struct ldh_wl_import {
	const char *name;
	void *addr;
};

#define WL_IMPORT_ENTRY(n) { #n, n },
static const struct ldh_wl_import ldh_wl_imports[] = { WL_IMPORTS(WL_IMPORT_ENTRY) };

/* ---- ELF64 relocatable, x86-64 ----------------------------------------------------- */

struct ldh_ehdr {
	u8 ident[16];
	u16 type, machine;
	u32 version;
	u64 entry, phoff, shoff;
	u32 flags;
	u16 ehsize, phentsize, phnum, shentsize, shnum, shstrndx;
};

struct ldh_shdr {
	u32 name, type;
	u64 flags, addr, offset, size;
	u32 link, info;
	u64 addralign, entsize;
};

struct ldh_sym {
	u32 name;
	u8 info, other;
	u16 shndx;
	u64 value, size;
};

struct ldh_rela {
	u64 offset, info;
	s64 addend;
};

#define LDH_SHT_PROGBITS 1
#define LDH_SHT_SYMTAB 2
#define LDH_SHT_RELA 4
#define LDH_SHT_NOBITS 8
#define LDH_SHF_WRITE 1
#define LDH_SHF_ALLOC 2
#define LDH_SHF_EXECINSTR 4
#define LDH_SHN_UNDEF 0
#define LDH_SHN_ABS 0xfff1
#define LDH_SHN_COMMON 0xfff2
#define LDH_R_64 1
#define LDH_R_PC32 2
#define LDH_R_PLT32 4
#define LDH_R_32 10
#define LDH_R_32S 11
/* "jmp *0(%rip)" and the address after it. */
#define LDH_STUB_BYTES 16

struct ldh_wl_image {
	const u8 *file;
	size_t size;
	const struct ldh_shdr *sh;
	unsigned int shnum;
	u8 **base;		/* where each section lies, NULL - not loaded */
	u8 *code, *data;
	size_t code_size, data_size;
	size_t code_used, data_used;
};

static bool ldh_wl_inside(const struct ldh_wl_image *im, u64 offset, u64 size)
{
	return offset <= im->size && size <= im->size - offset;
}

static int ldh_wl_layout(struct ldh_wl_image *im, bool place)
{
	unsigned int i;

	im->code_used = 0;
	im->data_used = 0;
	for (i = 0; i < im->shnum; i++) {
		const struct ldh_shdr *s = &im->sh[i];
		size_t *used;
		u8 *region;
		u64 align = s->addralign ? s->addralign : 1;

		if (!(s->flags & LDH_SHF_ALLOC) || !s->size)
			continue;
		if (s->type != LDH_SHT_PROGBITS && s->type != LDH_SHT_NOBITS)
			continue;
		if (align & (align - 1) || align > 4096)
			return -ENOEXEC;
		if (s->type == LDH_SHT_PROGBITS && !ldh_wl_inside(im, s->offset, s->size))
			return -ENOEXEC;
		used = s->flags & LDH_SHF_EXECINSTR ? &im->code_used : &im->data_used;
		region = s->flags & LDH_SHF_EXECINSTR ? im->code : im->data;
		*used = ALIGN(*used, align);
		if (place) {
			im->base[i] = region + *used;
			if (s->type == LDH_SHT_PROGBITS)
				memcpy(im->base[i], im->file + s->offset, s->size);
		}
		*used += s->size;
	}
	return 0;
}

static void *ldh_wl_import(const char *name)
{
	size_t i;

	for (i = 0; i < ARRAY_SIZE(ldh_wl_imports); i++)
		if (!strcmp(ldh_wl_imports[i].name, name))
			return ldh_wl_imports[i].addr;
	return NULL;
}

/* The value of symbol `index` of the table `symtab` (strings `strtab`). */
static int ldh_wl_symbol(struct ldh_wl_image *im, const struct ldh_shdr *symtab, const char *strtab,
			 u64 index, u64 *value)
{
	const struct ldh_sym *sym;
	const char *name;
	void *target;
	u8 *stub;

	if (index >= symtab->size / sizeof(*sym))
		return -ENOEXEC;
	sym = (const struct ldh_sym *)(im->file + symtab->offset) + index;
	name = strtab + sym->name;
	if (sym->shndx == LDH_SHN_ABS) {
		*value = sym->value;
		return 0;
	}
	if (sym->shndx == LDH_SHN_COMMON)
		return -ENOEXEC;
	if (sym->shndx != LDH_SHN_UNDEF) {
		if (sym->shndx >= im->shnum || !im->base[sym->shndx])
			return -ENOEXEC;
		*value = (u64)(uintptr_t)im->base[sym->shndx] + sym->value;
		return 0;
	}
	/* The one variable of the open layer the object reads: a copy here. */
	if (!strcmp(name, "g_assert_type")) {
		u32 *copy = (u32 *)(im->data + ALIGN(im->data_used, 8));

		*copy = g_assert_type;
		*value = (u64)(uintptr_t)copy;
		return 0;
	}
	target = ldh_wl_import(name);
	if (!target) {
		pr_err("broadcom-wl: the object needs %s, the open layer has no such function\n", name);
		return -ENOENT;
	}
	/* One stub per relocation would do too; one per symbol is enough. */
	for (stub = im->code + im->code_used; stub < im->code + im->code_size; stub += LDH_STUB_BYTES) {
		if (!stub[0])
			break;
		if (*(u64 *)(stub + 6) == (u64)(uintptr_t)target) {
			*value = (u64)(uintptr_t)stub;
			return 0;
		}
	}
	if (stub + LDH_STUB_BYTES > im->code + im->code_size)
		return -ENOSPC;
	stub[0] = 0xff;
	stub[1] = 0x25;
	memset(stub + 2, 0, 4);
	*(u64 *)(stub + 6) = (u64)(uintptr_t)target;
	*value = (u64)(uintptr_t)stub;
	return 0;
}

static int ldh_wl_relocate(struct ldh_wl_image *im)
{
	unsigned int i;
	unsigned long count = 0;

	for (i = 0; i < im->shnum; i++) {
		const struct ldh_shdr *rs = &im->sh[i], *symtab, *strs;
		const struct ldh_rela *rela;
		u64 n, k;
		u8 *target;

		if (rs->type != LDH_SHT_RELA)
			continue;
		if (rs->info >= im->shnum || !im->base[rs->info])
			continue;	/* relocations of a section not loaded (.comment) */
		if (rs->link >= im->shnum || im->sh[rs->link].type != LDH_SHT_SYMTAB)
			return -ENOEXEC;
		symtab = &im->sh[rs->link];
		if (symtab->link >= im->shnum)
			return -ENOEXEC;
		strs = &im->sh[symtab->link];
		if (!ldh_wl_inside(im, rs->offset, rs->size) || !ldh_wl_inside(im, symtab->offset, symtab->size) ||
		    !ldh_wl_inside(im, strs->offset, strs->size))
			return -ENOEXEC;
		target = im->base[rs->info];
		rela = (const struct ldh_rela *)(im->file + rs->offset);
		n = rs->size / sizeof(*rela);
		for (k = 0; k < n; k++) {
			u32 type = rela[k].info & 0xffffffff;
			u64 s, p;
			s64 v;
			int err;

			if (rela[k].offset + 8 > im->sh[rs->info].size)
				return -ENOEXEC;
			err = ldh_wl_symbol(im, symtab, (const char *)im->file + strs->offset, rela[k].info >> 32, &s);
			if (err)
				return err;
			p = (u64)(uintptr_t)(target + rela[k].offset);
			switch (type) {
			case LDH_R_64:
				*(u64 *)(uintptr_t)p = s + rela[k].addend;
				break;
			case LDH_R_PC32:
			case LDH_R_PLT32:
				v = (s64)(s + rela[k].addend - p);
				if (v != (s32)v)
					return -ERANGE;
				*(u32 *)(uintptr_t)p = (u32)v;
				break;
			case LDH_R_32S:
				v = (s64)(s + rela[k].addend);
				if (v != (s32)v)
					return -ERANGE;
				*(u32 *)(uintptr_t)p = (u32)v;
				break;
			case LDH_R_32:
				v = (s64)(s + rela[k].addend);
				if ((u64)v > 0xffffffffull)
					return -ERANGE;
				*(u32 *)(uintptr_t)p = (u32)v;
				break;
			default:
				pr_err("broadcom-wl: relocation type %u is not known\n", type);
				return -ENOEXEC;
			}
			count++;
		}
	}
	pr_info("broadcom-wl: %lu relocations applied\n", count);
	return 0;
}

/* Point the exports at the object's functions. */
static int ldh_wl_bind(struct ldh_wl_image *im)
{
	unsigned int i, found = 0;
	size_t e;

	for (i = 0; i < im->shnum; i++) {
		const struct ldh_shdr *symtab = &im->sh[i];
		const struct ldh_sym *syms;
		const char *strtab;
		u64 n, k;

		if (symtab->type != LDH_SHT_SYMTAB || symtab->link >= im->shnum)
			continue;
		syms = (const struct ldh_sym *)(im->file + symtab->offset);
		strtab = (const char *)im->file + im->sh[symtab->link].offset;
		n = symtab->size / sizeof(*syms);
		for (k = 0; k < n; k++) {
			if ((syms[k].info >> 4) != 1 /* STB_GLOBAL */ || syms[k].shndx == LDH_SHN_UNDEF ||
			    syms[k].shndx >= im->shnum || !im->base[syms[k].shndx])
				continue;
			for (e = 0; e < ARRAY_SIZE(ldh_wl_exports); e++) {
				if (strcmp(ldh_wl_exports[e].name, strtab + syms[k].name))
					continue;
				*ldh_wl_exports[e].slot = im->base[syms[k].shndx] + syms[k].value;
				found++;
			}
		}
	}
	if (found != ARRAY_SIZE(ldh_wl_exports)) {
		pr_err("broadcom-wl: the object has %u of the %zu functions wl calls\n", found,
		       ARRAY_SIZE(ldh_wl_exports));
		return -ENOENT;
	}
	return 0;
}

static int ldh_wl_read(const char *path, u8 **out, size_t *size)
{
	long fd = ldh_host_file_open(path);
	size_t used = 0;
	u8 *buf;

	if (fd < 0)
		return -ENODATA;
	buf = ldh_host_map_low(WL_BLOB_MAX, 0);
	if (!buf) {
		ldh_host_file_close(fd);
		return -ENOMEM;
	}
	for (;;) {
		long got = ldh_host_file_read(fd, buf + used, WL_BLOB_MAX - used);

		if (got < 0) {
			ldh_host_file_close(fd);
			ldh_host_unmap(buf, WL_BLOB_MAX);
			return -EIO;
		}
		if (!got)
			break;
		used += got;
		if (used == WL_BLOB_MAX) {
			ldh_host_file_close(fd);
			ldh_host_unmap(buf, WL_BLOB_MAX);
			return -EFBIG;
		}
	}
	ldh_host_file_close(fd);
	*out = buf;
	*size = used;
	return 0;
}

/* Load the object at `path`; 0 - the exports point into it. */
int ldh_wl_load(const char *path)
{
	struct ldh_wl_image im = { 0 };
	const struct ldh_ehdr *eh;
	u8 *file;
	int err;

	err = ldh_wl_read(path, &file, &im.size);
	if (err)
		return err;
	im.file = file;
	eh = (const struct ldh_ehdr *)file;
	err = -ENOEXEC;
	if (im.size < sizeof(*eh) || memcmp(eh->ident, "\x7f" "ELF", 4) || eh->ident[4] != 2 /* 64-bit */ ||
	    eh->ident[5] != 1 /* little */ || eh->type != 1 /* ET_REL */ || eh->machine != 62 /* x86-64 */ ||
	    eh->shentsize != sizeof(struct ldh_shdr) ||
	    !ldh_wl_inside(&im, eh->shoff, (u64)eh->shnum * sizeof(struct ldh_shdr))) {
		pr_err("broadcom-wl: %s is not an x86-64 relocatable object\n", path);
		goto out;
	}
	im.sh = (const struct ldh_shdr *)(file + eh->shoff);
	im.shnum = eh->shnum;
	im.base = kcalloc(im.shnum, sizeof(*im.base), GFP_KERNEL);
	err = -ENOMEM;
	if (!im.base)
		goto out;
	err = ldh_wl_layout(&im, false);
	if (err)
		goto out;
	/* Code + a stub per import; data + the copy of g_assert_type. */
	im.code_size = ALIGN(im.code_used, 64) + ARRAY_SIZE(ldh_wl_imports) * LDH_STUB_BYTES;
	im.data_size = ALIGN(im.data_used, 8) + 8;
	im.code = ldh_host_map_low(im.code_size, 1);
	im.data = ldh_host_map_low(im.data_size, 0);
	err = -ENOMEM;
	if (!im.code || !im.data) {
		pr_err("broadcom-wl: no memory below 2 GiB for the object\n");
		goto out;
	}
	ldh_wl_layout(&im, true);
	im.code_used = ALIGN(im.code_used, 64);
	err = ldh_wl_relocate(&im);
	if (!err)
		err = ldh_wl_bind(&im);
	if (!err)
		pr_info("broadcom-wl: %s loaded: code %zu bytes at %px, data %zu bytes at %px\n", path,
			im.code_used, im.code, im.data_used, im.data);
out:
	if (err && err != -ENOEXEC && err != -ENOENT && err != -ENODATA)
		pr_err("broadcom-wl: %s: error %d\n", path, err);
	kfree(im.base);
	ldh_host_unmap(file, WL_BLOB_MAX);
	return err;
}

/* `ldhost wl-selftest` (21.12): load the object without a card and ask its
 * wlc_chipmatch() about BCM43142, BCM4352, BCM4313 and a card it does not
 * run; 0 - the answers are what Broadcom's README lists. */
int ldh_wl_selftest(void)
{
	static const u16 cards[] = { 0x4365, 0x43b1, 0x4727, 0x1234 };
	static const bool runs[] = { true, true, true, false };
	int err = ldh_wl_load(WL_BLOB_PATH);
	/* Straight through the pointer the export stub jumps through. */
	bool (*chipmatch)(u16 vendor, u16 device) = (bool (*)(u16, u16))ldh_wl_to_wlc_chipmatch;
	size_t i;
	int bad = 0;

	if (err) {
		pr_err("broadcom-wl: selftest: the object did not load (%d)\n", err);
		return 1;
	}
	for (i = 0; i < ARRAY_SIZE(cards); i++) {
		bool answer = chipmatch(0x14e4, cards[i]);

		pr_info("broadcom-wl: selftest: wlc_chipmatch(14e4:%04x) = %d\n", cards[i], answer);
		bad += answer != runs[i];
	}
	pr_info("broadcom-wl: selftest %s\n", bad ? "FAILED" : "passed");
	return bad ? 2 : 0;
}

static int __init ldh_wl_init(void)
{
	int err = ldh_wl_load(WL_BLOB_PATH);

	if (err == -ENODATA)
		pr_err("broadcom-wl: %s is not there: the component broadcom-wl fetches it from Broadcom (sysupdate components fetch broadcom-wl)\n",
		       WL_BLOB_PATH);
	return err;
}
module_init(ldh_wl_init);
