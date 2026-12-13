// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: the crypto of mac80211 in software (13.12), written from the
// standards: AES (FIPS-197), CCM (NIST SP 800-38C / RFC 3610), GCM and GMAC
// (SP 800-38D), CMAC (SP 800-38B), CTR, ARC4. Byte-oriented and plain: the
// frames of a test radio and of softmac cards, not a fast path.

#include <ldhost/linux.h>

// ---- AES -------------------------------------------------------------------------------

static const u8 sbox[256] = {
	0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
	0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
	0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
	0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
	0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
	0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
	0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
	0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
	0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
	0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
	0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
	0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
	0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
	0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
	0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
	0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
};

static u8 inv_sbox[256];
static bool inv_ready;

static u8 xtime(u8 x) { return (u8)((x << 1) ^ ((x & 0x80) ? 0x1b : 0)); }
static u8 gmul(u8 a, u8 b)
{
	u8 p = 0;

	while (b) {
		if (b & 1)
			p ^= a;
		a = xtime(a);
		b >>= 1;
	}
	return p;
}

int aes_expandkey(struct crypto_aes_ctx *ctx, const u8 *key, unsigned int key_len)
{
	unsigned int nk = key_len / 4, rounds, words, i;
	u8 *w = (u8 *)ctx->key_enc, rcon = 1;

	if (key_len != 16 && key_len != 24 && key_len != 32)
		return -EINVAL;
	rounds = nk + 6;
	words = 4 * (rounds + 1);
	ctx->key_length = key_len;
	memcpy(w, key, key_len);
	for (i = nk; i < words; i++) {
		u8 t[4];

		memcpy(t, w + 4 * (i - 1), 4);
		if (i % nk == 0) {
			u8 x = t[0];

			t[0] = sbox[t[1]] ^ rcon;
			t[1] = sbox[t[2]];
			t[2] = sbox[t[3]];
			t[3] = sbox[x];
			rcon = xtime(rcon);
		} else if (nk > 6 && i % nk == 4) {
			t[0] = sbox[t[0]];
			t[1] = sbox[t[1]];
			t[2] = sbox[t[2]];
			t[3] = sbox[t[3]];
		}
		w[4 * i] = w[4 * (i - nk)] ^ t[0];
		w[4 * i + 1] = w[4 * (i - nk) + 1] ^ t[1];
		w[4 * i + 2] = w[4 * (i - nk) + 2] ^ t[2];
		w[4 * i + 3] = w[4 * (i - nk) + 3] ^ t[3];
	}
	return 0;
}

static void add_round_key(u8 *s, const u8 *k)
{
	int i;

	for (i = 0; i < 16; i++)
		s[i] ^= k[i];
}

void aes_encrypt(const struct crypto_aes_ctx *ctx, u8 *out, const u8 *in)
{
	const u8 *w = (const u8 *)ctx->key_enc;
	unsigned int rounds = ctx->key_length / 4 + 6, r;
	u8 s[16], t[16];
	int c, i;

	memcpy(s, in, 16);
	add_round_key(s, w);
	for (r = 1; r <= rounds; r++) {
		for (i = 0; i < 16; i++)
			s[i] = sbox[s[i]];
		// ShiftRows: byte (row i, column c) at index 4c + i.
		for (c = 0; c < 4; c++)
			for (i = 0; i < 4; i++)
				t[4 * c + i] = s[4 * ((c + i) % 4) + i];
		if (r != rounds) {
			for (c = 0; c < 4; c++) {
				u8 *col = t + 4 * c, a0 = col[0], a1 = col[1], a2 = col[2], a3 = col[3];

				s[4 * c] = xtime(a0) ^ xtime(a1) ^ a1 ^ a2 ^ a3;
				s[4 * c + 1] = a0 ^ xtime(a1) ^ xtime(a2) ^ a2 ^ a3;
				s[4 * c + 2] = a0 ^ a1 ^ xtime(a2) ^ xtime(a3) ^ a3;
				s[4 * c + 3] = xtime(a0) ^ a0 ^ a1 ^ a2 ^ xtime(a3);
			}
		} else {
			memcpy(s, t, 16);
		}
		add_round_key(s, w + 16 * r);
	}
	memcpy(out, s, 16);
}

void aes_decrypt(const struct crypto_aes_ctx *ctx, u8 *out, const u8 *in)
{
	const u8 *w = (const u8 *)ctx->key_enc;
	unsigned int rounds = ctx->key_length / 4 + 6;
	int r, c, i;
	u8 s[16], t[16];

	if (!inv_ready) {
		for (i = 0; i < 256; i++)
			inv_sbox[sbox[i]] = (u8)i;
		inv_ready = true;
	}
	memcpy(s, in, 16);
	add_round_key(s, w + 16 * rounds);
	for (r = (int)rounds - 1; r >= 0; r--) {
		for (c = 0; c < 4; c++)
			for (i = 0; i < 4; i++)
				t[4 * ((c + i) % 4) + i] = s[4 * c + i];
		for (i = 0; i < 16; i++)
			s[i] = inv_sbox[t[i]];
		add_round_key(s, w + 16 * r);
		if (r) {
			for (c = 0; c < 4; c++) {
				u8 *col = s + 4 * c, a0 = col[0], a1 = col[1], a2 = col[2], a3 = col[3];

				col[0] = gmul(a0, 14) ^ gmul(a1, 11) ^ gmul(a2, 13) ^ gmul(a3, 9);
				col[1] = gmul(a0, 9) ^ gmul(a1, 14) ^ gmul(a2, 11) ^ gmul(a3, 13);
				col[2] = gmul(a0, 13) ^ gmul(a1, 9) ^ gmul(a2, 14) ^ gmul(a3, 11);
				col[3] = gmul(a0, 11) ^ gmul(a1, 13) ^ gmul(a2, 9) ^ gmul(a3, 14);
			}
		}
	}
	memcpy(out, s, 16);
}

// ---- ARC4 --------------------------------------------------------------------------------

int arc4_setkey(struct arc4_ctx *ctx, const u8 *in_key, unsigned int key_len)
{
	int i, j = 0, k = 0;

	ctx->x = 1;
	ctx->y = 0;
	for (i = 0; i < 256; i++)
		ctx->S[i] = (u32)i;
	for (i = 0; i < 256; i++) {
		u32 a = ctx->S[i];

		j = (j + in_key[k] + (int)a) & 0xff;
		ctx->S[i] = ctx->S[j];
		ctx->S[j] = a;
		if ((unsigned int)++k >= key_len)
			k = 0;
	}
	return 0;
}

void arc4_crypt(struct arc4_ctx *ctx, u8 *out, const u8 *in, unsigned int len)
{
	u32 *const S = ctx->S, x = ctx->x, y = ctx->y, a, b, ty, ta, tb;

	if (!len)
		return;
	a = S[x];
	y = (y + a) & 0xff;
	b = S[y];
	do {
		S[y] = a;
		a = (a + b) & 0xff;
		S[x] = b;
		x = (x + 1) & 0xff;
		ta = S[x];
		ty = (y + ta) & 0xff;
		tb = S[ty];
		*out++ = *in++ ^ (u8)S[a];
		if (--len == 0)
			break;
		y = ty;
		a = ta;
		b = tb;
	} while (true);
	ctx->x = x;
	ctx->y = y;
}

// ---- Transforms ------------------------------------------------------------------------------

static struct crypto_tfm *tfm_alloc(const char *name)
{
	enum ldh_crypto_kind kind;
	struct crypto_tfm *t;

	if (!strcmp(name, "aes"))
		kind = LDH_CRYPTO_AES;
	else if (!strcmp(name, "ccm(aes)"))
		kind = LDH_CRYPTO_CCM;
	else if (!strcmp(name, "gcm(aes)"))
		kind = LDH_CRYPTO_GCM;
	else if (!strcmp(name, "cmac(aes)"))
		kind = LDH_CRYPTO_CMAC;
	else if (!strcmp(name, "ctr(aes)"))
		kind = LDH_CRYPTO_CTR;
	else
		return ERR_PTR(-ENOENT);
	t = kzalloc(sizeof(*t), GFP_KERNEL);
	if (!t)
		return ERR_PTR(-ENOMEM);
	t->kind = kind;
	t->authsize = 16;
	return t;
}

static int tfm_setkey(struct crypto_tfm *t, const u8 *key, unsigned int keylen)
{
	return aes_expandkey(&t->aes, key, keylen);
}

// Copy between a scatterlist and a flat buffer, from byte `skip` of the list.
static void sg_copy(struct scatterlist *sg, unsigned int skip, u8 *buf, unsigned int len, bool to_sg)
{
	for (; sg && len; sg = sg_next(sg)) {
		unsigned int n;

		if (skip >= sg->length) {
			skip -= sg->length;
			continue;
		}
		n = min(sg->length - skip, len);
		if (to_sg)
			memcpy((u8 *)sg->ldh_buf + skip, buf, n);
		else
			memcpy(buf, (u8 *)sg->ldh_buf + skip, n);
		buf += n;
		len -= n;
		skip = 0;
	}
}

// CTR keystream over `data` from counter block `ctr` (big-endian increment of
// the last `cbytes` bytes).
static void ctr_xor(const struct crypto_aes_ctx *aes, u8 *ctr, unsigned int cbytes, u8 *data, unsigned int len)
{
	u8 ks[16];
	int i;

	while (len) {
		unsigned int n = min(len, 16U);

		aes_encrypt(aes, ks, ctr);
		crypto_xor(data, ks, n);
		data += n;
		len -= n;
		for (i = 15; i >= 16 - (int)cbytes; i--)
			if (++ctr[i])
				break;
	}
}

// CCM (RFC 3610): iv[0] = L - 1, the nonce follows; M = authsize.
static int ccm_crypt(struct crypto_aead *tfm, struct aead_request *req, bool enc)
{
	const struct crypto_aes_ctx *aes = &tfm->base.aes;
	unsigned int M = tfm->base.authsize, L = req->iv[0] + 1u, assoclen = req->assoclen;
	unsigned int plen = enc ? req->cryptlen : req->cryptlen - M, i;
	u8 *buf, *aad, *data, b[16], x[16], ctr[16], s0[16], tag[16];
	int err = 0;

	if (L < 2 || L > 8 || M < 4 || M > 16)
		return -EINVAL;
	buf = kmalloc(assoclen + plen + M, GFP_ATOMIC);
	if (!buf)
		return -ENOMEM;
	aad = buf;
	data = buf + assoclen;
	sg_copy(req->src, 0, aad, assoclen + plen + (enc ? 0 : M), false);
	// Counter blocks: flags = L - 1, nonce, counter.
	memset(ctr, 0, 16);
	memcpy(ctr, req->iv, 16 - L);
	ctr[0] = (u8)(L - 1);
	aes_encrypt(aes, s0, ctr);
	ctr[15] = 1;
	if (!enc)
		ctr_xor(aes, ctr, L, data, plen);
	// CBC-MAC over B0, the associated data (with its length), the payload.
	memcpy(b, req->iv, 16);
	b[0] = (u8)((assoclen ? 0x40 : 0) | (((M - 2) / 2) << 3) | (L - 1));
	for (i = 0; i < L; i++)
		b[15 - i] = (u8)((u64)plen >> (8 * i));
	aes_encrypt(aes, x, b);
	if (assoclen) {
		unsigned int at = 0, first = min(assoclen, 14U);

		memset(b, 0, 16);
		b[0] = (u8)(assoclen >> 8);
		b[1] = (u8)assoclen;
		memcpy(b + 2, aad, first);
		crypto_xor(x, b, 16);
		aes_encrypt(aes, x, x);
		at = first;
		while (at < assoclen) {
			unsigned int n = min(assoclen - at, 16U);

			memset(b, 0, 16);
			memcpy(b, aad + at, n);
			crypto_xor(x, b, 16);
			aes_encrypt(aes, x, x);
			at += n;
		}
	}
	for (i = 0; i < plen; i += 16) {
		unsigned int n = min(plen - i, 16U);

		memset(b, 0, 16);
		memcpy(b, data + i, n);
		crypto_xor(x, b, 16);
		aes_encrypt(aes, x, x);
	}
	crypto_xor_cpy(tag, x, s0, 16);
	if (enc) {
		ctr_xor(aes, ctr, L, data, plen);
		memcpy(data + plen, tag, M);
		sg_copy(req->dst, assoclen, data, plen + M, true);
	} else {
		if (crypto_memneq(tag, data + plen, M))
			err = -EBADMSG;
		else
			sg_copy(req->dst, assoclen, data, plen, true);
	}
	kfree_sensitive(buf);
	return err;
}

// GHASH multiplication in GF(2^128) (SP 800-38D, algorithm 1).
static void gf_mult(const u8 *x, const u8 *y, u8 *z)
{
	u8 v[16];
	int i, j;

	memset(z, 0, 16);
	memcpy(v, y, 16);
	for (i = 0; i < 16; i++) {
		for (j = 0; j < 8; j++) {
			bool lsb;
			int k;

			if (x[i] & (0x80 >> j))
				crypto_xor(z, v, 16);
			lsb = v[15] & 1;
			for (k = 15; k > 0; k--)
				v[k] = (u8)((v[k] >> 1) | (v[k - 1] << 7));
			v[0] >>= 1;
			if (lsb)
				v[0] ^= 0xe1;
		}
	}
}

static void ghash(const u8 *h, const u8 *data, unsigned int len, u8 *y)
{
	u8 b[16], t[16];

	while (len) {
		unsigned int n = min(len, 16U);

		memset(b, 0, 16);
		memcpy(b, data, n);
		crypto_xor(y, b, 16);
		gf_mult(y, h, t);
		memcpy(y, t, 16);
		data += n;
		len -= n;
	}
}

// GCM with a 96-bit IV; associated data first in the request, as Linux.
static int gcm_crypt(struct crypto_aead *tfm, struct aead_request *req, bool enc)
{
	const struct crypto_aes_ctx *aes = &tfm->base.aes;
	unsigned int M = tfm->base.authsize, assoclen = req->assoclen;
	unsigned int plen = enc ? req->cryptlen : req->cryptlen - M;
	u8 *buf, *data, h[16] = { 0 }, j0[16], y[16] = { 0 }, ctr[16], tag[16], lens[16];
	int err = 0;

	buf = kmalloc(assoclen + plen + M, GFP_ATOMIC);
	if (!buf)
		return -ENOMEM;
	data = buf + assoclen;
	sg_copy(req->src, 0, buf, assoclen + plen + (enc ? 0 : M), false);
	aes_encrypt(aes, h, h);
	memcpy(j0, req->iv, 12);
	j0[12] = j0[13] = j0[14] = 0;
	j0[15] = 1;
	memcpy(ctr, j0, 16);
	ctr[15] = 2;
	if (enc)
		ctr_xor(aes, ctr, 4, data, plen);
	ghash(h, buf, assoclen, y);
	ghash(h, data, plen, y);
	put_unaligned_be64((u64)assoclen * 8, lens);
	put_unaligned_be64((u64)plen * 8, lens + 8);
	ghash(h, lens, 16, y);
	aes_encrypt(aes, tag, j0);
	crypto_xor(tag, y, 16);
	if (enc) {
		memcpy(data + plen, tag, M);
		sg_copy(req->dst, assoclen, data, plen + M, true);
	} else if (crypto_memneq(tag, data + plen, M)) {
		err = -EBADMSG;
	} else {
		ctr_xor(aes, ctr, 4, data, plen);
		sg_copy(req->dst, assoclen, data, plen, true);
	}
	kfree_sensitive(buf);
	return err;
}

struct crypto_aead *crypto_alloc_aead(const char *alg_name, u32 type, u32 mask)
{
	struct crypto_tfm *t = tfm_alloc(alg_name);

	(void)type;
	(void)mask;
	if (IS_ERR(t))
		return ERR_CAST(t);
	if (t->kind != LDH_CRYPTO_CCM && t->kind != LDH_CRYPTO_GCM) {
		kfree(t);
		return ERR_PTR(-ENOENT);
	}
	return container_of(t, struct crypto_aead, base);
}

void crypto_free_aead(struct crypto_aead *tfm)
{
	if (!IS_ERR_OR_NULL(tfm))
		kfree_sensitive(tfm);
}

int crypto_aead_setkey(struct crypto_aead *tfm, const u8 *key, unsigned int keylen)
{
	return tfm_setkey(&tfm->base, key, keylen);
}

int crypto_aead_setauthsize(struct crypto_aead *tfm, unsigned int authsize)
{
	if (authsize < 4 || authsize > 16)
		return -EINVAL;
	tfm->base.authsize = authsize;
	return 0;
}

int crypto_aead_encrypt(struct aead_request *req)
{
	return req->tfm->base.kind == LDH_CRYPTO_CCM ? ccm_crypt(req->tfm, req, true) : gcm_crypt(req->tfm, req, true);
}

int crypto_aead_decrypt(struct aead_request *req)
{
	if (req->cryptlen < req->tfm->base.authsize)
		return -EINVAL;
	return req->tfm->base.kind == LDH_CRYPTO_CCM ? ccm_crypt(req->tfm, req, false) : gcm_crypt(req->tfm, req, false);
}

// CMAC state in the descriptor: the running block, the bytes pending.
struct cmac_state { u8 x[16]; u8 pend[16]; unsigned int npend; };

struct crypto_shash *crypto_alloc_shash(const char *alg_name, u32 type, u32 mask)
{
	struct crypto_tfm *t = tfm_alloc(alg_name);

	(void)type;
	(void)mask;
	if (IS_ERR(t))
		return ERR_CAST(t);
	if (t->kind != LDH_CRYPTO_CMAC) {
		kfree(t);
		return ERR_PTR(-ENOENT);
	}
	return container_of(t, struct crypto_shash, base);
}

void crypto_free_shash(struct crypto_shash *tfm)
{
	if (!IS_ERR_OR_NULL(tfm))
		kfree_sensitive(tfm);
}

int crypto_shash_setkey(struct crypto_shash *tfm, const u8 *key, unsigned int keylen)
{
	return tfm_setkey(&tfm->base, key, keylen);
}

int crypto_shash_init(struct shash_desc *desc)
{
	memset(desc->ldh_state, 0, sizeof(struct cmac_state));
	return 0;
}

int crypto_shash_update(struct shash_desc *desc, const u8 *data, unsigned int len)
{
	struct cmac_state *st = (struct cmac_state *)desc->ldh_state;
	const struct crypto_aes_ctx *aes = &desc->tfm->base.aes;

	while (len) {
		unsigned int n;

		// A full pending block is processed only when more data follows:
		// the last block is special (final).
		if (st->npend == 16) {
			crypto_xor(st->x, st->pend, 16);
			aes_encrypt(aes, st->x, st->x);
			st->npend = 0;
		}
		n = min(len, 16 - st->npend);
		memcpy(st->pend + st->npend, data, n);
		st->npend += n;
		data += n;
		len -= n;
	}
	return 0;
}

static void cmac_subkey(u8 *k)
{
	u8 carry = k[0] & 0x80;
	int i;

	for (i = 0; i < 15; i++)
		k[i] = (u8)((k[i] << 1) | (k[i + 1] >> 7));
	k[15] <<= 1;
	if (carry)
		k[15] ^= 0x87;
}

int crypto_shash_final(struct shash_desc *desc, u8 *out)
{
	struct cmac_state *st = (struct cmac_state *)desc->ldh_state;
	const struct crypto_aes_ctx *aes = &desc->tfm->base.aes;
	u8 k[16] = { 0 };

	aes_encrypt(aes, k, k);
	cmac_subkey(k);
	if (st->npend == 16) {
		crypto_xor(st->pend, k, 16);
	} else {
		cmac_subkey(k);
		memset(st->pend + st->npend, 0, 16 - st->npend);
		st->pend[st->npend] = 0x80;
		crypto_xor(st->pend, k, 16);
	}
	crypto_xor(st->x, st->pend, 16);
	aes_encrypt(aes, out, st->x);
	return 0;
}

int crypto_shash_finup(struct shash_desc *desc, const u8 *data, unsigned int len, u8 *out)
{
	crypto_shash_update(desc, data, len);
	return crypto_shash_final(desc, out);
}

int crypto_shash_digest(struct shash_desc *desc, const u8 *data, unsigned int len, u8 *out)
{
	crypto_shash_init(desc);
	return crypto_shash_finup(desc, data, len, out);
}

int crypto_shash_tfm_digest(struct crypto_shash *tfm, const u8 *data, unsigned int len, u8 *out)
{
	SHASH_DESC_ON_STACK(desc, tfm);

	desc->tfm = tfm;
	return crypto_shash_digest(desc, data, len, out);
}

struct crypto_skcipher *crypto_alloc_skcipher(const char *alg_name, u32 type, u32 mask)
{
	struct crypto_tfm *t = tfm_alloc(alg_name);

	(void)type;
	(void)mask;
	if (IS_ERR(t))
		return ERR_CAST(t);
	if (t->kind != LDH_CRYPTO_CTR) {
		kfree(t);
		return ERR_PTR(-ENOENT);
	}
	return container_of(t, struct crypto_skcipher, base);
}

void crypto_free_skcipher(struct crypto_skcipher *tfm)
{
	if (!IS_ERR_OR_NULL(tfm))
		kfree_sensitive(tfm);
}

int crypto_skcipher_setkey(struct crypto_skcipher *tfm, const u8 *key, unsigned int keylen)
{
	return tfm_setkey(&tfm->base, key, keylen);
}

int crypto_skcipher_encrypt(struct skcipher_request *req)
{
	u8 *buf = kmalloc(req->cryptlen, GFP_ATOMIC);
	u8 ctr[16];

	if (!buf)
		return -ENOMEM;
	memcpy(ctr, req->iv, 16);
	sg_copy(req->src, 0, buf, req->cryptlen, false);
	ctr_xor(&req->tfm->base.aes, ctr, 16, buf, req->cryptlen);
	sg_copy(req->dst, 0, buf, req->cryptlen, true);
	kfree_sensitive(buf);
	return 0;
}

int crypto_skcipher_decrypt(struct skcipher_request *req)
{
	return crypto_skcipher_encrypt(req);
}

struct crypto_cipher *crypto_alloc_cipher(const char *alg_name, u32 type, u32 mask)
{
	struct crypto_tfm *t = tfm_alloc(alg_name);

	(void)type;
	(void)mask;
	if (IS_ERR(t))
		return ERR_CAST(t);
	return container_of(t, struct crypto_cipher, base);
}

void crypto_free_cipher(struct crypto_cipher *tfm)
{
	if (!IS_ERR_OR_NULL(tfm))
		kfree_sensitive(tfm);
}

int crypto_cipher_setkey(struct crypto_cipher *tfm, const u8 *key, unsigned int keylen)
{
	return tfm_setkey(&tfm->base, key, keylen);
}

void crypto_cipher_encrypt_one(struct crypto_cipher *tfm, u8 *dst, const u8 *src)
{
	aes_encrypt(&tfm->base.aes, dst, src);
}

void crypto_cipher_decrypt_one(struct crypto_cipher *tfm, u8 *dst, const u8 *src)
{
	aes_decrypt(&tfm->base.aes, dst, src);
}
