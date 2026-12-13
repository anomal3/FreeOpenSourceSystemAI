/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: the crypto API as mac80211 uses it (13.12), done in software
 * in crypto.c - AES (FIPS-197), "ccm(aes)" (RFC 3610), "gcm(aes)" (NIST SP
 * 800-38D), "cmac(aes)" (SP 800-38B), "ctr(aes)", ARC4 for WEP/TKIP, and the
 * crypto_memneq/crypto_xor helpers. Cards with hardware keys (iwlwifi) never
 * get here; mac80211_hwsim and softmac cards do.
 *
 * Requests run synchronously; buffers are linear (scatterlists of the host
 * carry a virtual address and a length, kmore.h).
 */
#ifndef LDHOST_CRYPTO_H
#define LDHOST_CRYPTO_H

#include <ldhost/types.h>
#include <ldhost/kmore.h>

#define CRYPTO_ALG_ASYNC 0x00000080
#define CRYPTO_ALG_TYPE_MASK 0x0000000f
#define CRYPTO_ALG_NEED_FALLBACK 0x00000100
#define CRYPTO_TFM_REQ_MAY_SLEEP 0x00000200
#define CRYPTO_TFM_REQ_MAY_BACKLOG 0x00000400
#define CRYPTO_MAX_ALG_NAME 128
#define AES_BLOCK_SIZE 16
#define AES_MIN_KEY_SIZE 16
#define AES_MAX_KEY_SIZE 32
#define AES_KEYSIZE_128 16
#define AES_KEYSIZE_192 24
#define AES_KEYSIZE_256 32
#define AES_MAX_KEYLENGTH (15 * 16)
#define AES_MAX_KEYLENGTH_U32 (AES_MAX_KEYLENGTH / sizeof(u32))
#define GCM_AES_IV_SIZE 12
#define ARC4_MIN_KEY_SIZE 1
#define ARC4_MAX_KEY_SIZE 256
#define ARC4_BLOCK_SIZE 1

/* The AES library (lib/crypto/aes.c in Linux). */
struct crypto_aes_ctx { u32 key_enc[AES_MAX_KEYLENGTH_U32]; u32 key_dec[AES_MAX_KEYLENGTH_U32]; u32 key_length; };
int aes_expandkey(struct crypto_aes_ctx *ctx, const u8 *in_key, unsigned int key_len);
void aes_encrypt(const struct crypto_aes_ctx *ctx, u8 *out, const u8 *in);
void aes_decrypt(const struct crypto_aes_ctx *ctx, u8 *out, const u8 *in);

/* ARC4. */
struct arc4_ctx { u32 S[256]; u32 x, y; };
int arc4_setkey(struct arc4_ctx *ctx, const u8 *in_key, unsigned int key_len);
void arc4_crypt(struct arc4_ctx *ctx, u8 *out, const u8 *in, unsigned int len);

/* One transform object for every kind: what it is decides what it does. */
enum ldh_crypto_kind { LDH_CRYPTO_AES, LDH_CRYPTO_CCM, LDH_CRYPTO_GCM, LDH_CRYPTO_CMAC, LDH_CRYPTO_CTR, LDH_CRYPTO_GMAC };
struct crypto_tfm { enum ldh_crypto_kind kind; unsigned int authsize; struct crypto_aes_ctx aes; u32 flags; };
struct crypto_aead { struct crypto_tfm base; };
struct crypto_shash { struct crypto_tfm base; };
struct crypto_skcipher { struct crypto_tfm base; };
struct crypto_cipher { struct crypto_tfm base; };
struct crypto_sync_skcipher { struct crypto_tfm base; };

struct crypto_async_request { void *data; u32 flags; };
typedef void (*crypto_completion_t)(void *req, int err);
struct aead_request {
	struct crypto_async_request base;
	struct crypto_aead *tfm;
	unsigned int assoclen;
	unsigned int cryptlen;
	u8 *iv;
	struct scatterlist *src;
	struct scatterlist *dst;
	void *__ctx[] __aligned(8);
};
struct skcipher_request {
	struct crypto_async_request base;
	struct crypto_skcipher *tfm;
	unsigned int cryptlen;
	u8 *iv;
	struct scatterlist *src;
	struct scatterlist *dst;
	void *__ctx[] __aligned(8);
};
struct shash_desc { struct crypto_shash *tfm; u8 ldh_state[128] __aligned(8); };
#define SHASH_DESC_ON_STACK(shash, ctx) struct shash_desc __##shash##_desc = { 0 }; struct shash_desc *shash = &__##shash##_desc
#define HASH_MAX_DESCSIZE 128

struct crypto_aead *crypto_alloc_aead(const char *alg_name, u32 type, u32 mask);
void crypto_free_aead(struct crypto_aead *tfm);
int crypto_aead_setkey(struct crypto_aead *tfm, const u8 *key, unsigned int keylen);
int crypto_aead_setauthsize(struct crypto_aead *tfm, unsigned int authsize);
#define crypto_aead_authsize(tfm) ((tfm)->base.authsize)
#define crypto_aead_reqsize(tfm) 0
#define crypto_aead_ivsize(tfm) ((tfm)->base.kind == LDH_CRYPTO_GCM ? 12U : 16U)
#define crypto_aead_blocksize(tfm) 1U
#define crypto_aead_tfm(tfm) (&(tfm)->base)
int crypto_aead_encrypt(struct aead_request *req);
int crypto_aead_decrypt(struct aead_request *req);
static inline struct aead_request *aead_request_alloc(struct crypto_aead *tfm, gfp_t gfp)
{ struct aead_request *r = kzalloc(sizeof(*r), gfp); if (r) r->tfm = tfm; return r; }
#define aead_request_free(req) kfree_sensitive(req)
#define aead_request_set_tfm(req, t) ((req)->tfm = (t))
#define aead_request_set_callback(req, flags, cb, data) do { (req)->base.flags = (flags); } while (0)
static inline void aead_request_set_crypt(struct aead_request *req, struct scatterlist *src, struct scatterlist *dst, unsigned int cryptlen, u8 *iv)
{ req->src = src; req->dst = dst; req->cryptlen = cryptlen; req->iv = iv; }
#define aead_request_set_ad(req, len) ((req)->assoclen = (len))
#define crypto_aead_get_flags(tfm) 0
#define crypto_aead_set_flags(tfm, f) do { } while (0)
#define crypto_aead_clear_flags(tfm, f) do { } while (0)

struct crypto_shash *crypto_alloc_shash(const char *alg_name, u32 type, u32 mask);
void crypto_free_shash(struct crypto_shash *tfm);
int crypto_shash_setkey(struct crypto_shash *tfm, const u8 *key, unsigned int keylen);
int crypto_shash_init(struct shash_desc *desc);
int crypto_shash_update(struct shash_desc *desc, const u8 *data, unsigned int len);
int crypto_shash_final(struct shash_desc *desc, u8 *out);
int crypto_shash_finup(struct shash_desc *desc, const u8 *data, unsigned int len, u8 *out);
int crypto_shash_digest(struct shash_desc *desc, const u8 *data, unsigned int len, u8 *out);
int crypto_shash_tfm_digest(struct crypto_shash *tfm, const u8 *data, unsigned int len, u8 *out);
#define crypto_shash_digestsize(tfm) 16U
#define crypto_shash_descsize(tfm) 128U

struct crypto_skcipher *crypto_alloc_skcipher(const char *alg_name, u32 type, u32 mask);
void crypto_free_skcipher(struct crypto_skcipher *tfm);
int crypto_skcipher_setkey(struct crypto_skcipher *tfm, const u8 *key, unsigned int keylen);
int crypto_skcipher_encrypt(struct skcipher_request *req);
int crypto_skcipher_decrypt(struct skcipher_request *req);
static inline struct skcipher_request *skcipher_request_alloc(struct crypto_skcipher *tfm, gfp_t gfp)
{ struct skcipher_request *r = kzalloc(sizeof(*r), gfp); if (r) r->tfm = tfm; return r; }
#define skcipher_request_free(req) kfree_sensitive(req)
#define skcipher_request_set_tfm(req, t) ((req)->tfm = (t))
#define skcipher_request_set_callback(req, flags, cb, data) do { } while (0)
static inline void skcipher_request_set_crypt(struct skcipher_request *req, struct scatterlist *src, struct scatterlist *dst, unsigned int cryptlen, void *iv)
{ req->src = src; req->dst = dst; req->cryptlen = cryptlen; req->iv = iv; }
#define crypto_skcipher_ivsize(tfm) 16U
#define crypto_skcipher_reqsize(tfm) 0U

struct crypto_cipher *crypto_alloc_cipher(const char *alg_name, u32 type, u32 mask);
void crypto_free_cipher(struct crypto_cipher *tfm);
int crypto_cipher_setkey(struct crypto_cipher *tfm, const u8 *key, unsigned int keylen);
void crypto_cipher_encrypt_one(struct crypto_cipher *tfm, u8 *dst, const u8 *src);
void crypto_cipher_decrypt_one(struct crypto_cipher *tfm, u8 *dst, const u8 *src);
#define crypto_cipher_blocksize(tfm) 16U

/* crypto/utils.h */
static inline void crypto_xor(u8 *dst, const u8 *src, unsigned int size)
{ while (size--) *dst++ ^= *src++; }
static inline void crypto_xor_cpy(u8 *dst, const u8 *src1, const u8 *src2, unsigned int size)
{ while (size--) *dst++ = *src1++ ^ *src2++; }
static inline int crypto_memneq(const void *a, const void *b, size_t size)
{ const u8 *x = a, *y = b; u8 d = 0; while (size--) d |= *x++ ^ *y++; return d != 0; }
#define kfree_sensitive(p) kfree(p)

#endif /* LDHOST_CRYPTO_H */
