/* SPDX-License-Identifier: MIT
 * r9 shim header (#186): NOT OpenSSL, and not upstream Ladybird
 * code. Pinned upstream LibCrypto (Hash/Hash.cpp,
 * Authentication/HMAC.cpp at Ladybird 0c23a87) is a thin wrapper
 * over OpenSSL EVP and its CMakeLists links OpenSSL::Crypto; r9
 * has no OpenSSL. This header declares exactly the EVP surface
 * those two translation units link against, with OpenSSL's own
 * signatures, and crypto_shim.cpp implements it for the digest
 * kinds LibCrypto's HashKind names (SHA1, SHA256, SHA384, SHA512,
 * SHA3-256, SHA3-384, SHA3-512) plus HMAC over them. Everything
 * else OpenSSL provides — ciphers, PKEY/RSA/EC, X509, providers,
 * RAND — is absent and fails cleanly rather than pretending;
 * see tools/ladybird/upstream/GAPS.md (#186 update). Do not grow
 * this into a general OpenSSL impersonation: the honest end state
 * is vendoring real OpenSSL (or an audited equivalent) once its
 * platform layer can sit on Plan 9 files, and deleting this shim.
 */
#ifndef R9_CRYPTO_SHIM_OPENSSL_EVP_H
#define R9_CRYPTO_SHIM_OPENSSL_EVP_H

/* EXPERIMENT GATE (#198): these are production OpenSSL EVP
 * symbol names backed by hand-written unaudited code. Including
 * this header outside the explicit
 * R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO experiment is a hard
 * error; the default build does not put crypto_shim/ on the
 * include path at all and contains no EVP symbols. */
#ifndef R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
#error "crypto_shim openssl/evp.h is an unaudited EVP impersonation; include only with R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=ON (experiment, vectors only). Default builds fail closed (#198)."
#endif

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* OpenSSL's EVP_MAX_MD_SIZE; LibCrypto/Hash/Hash.cpp static_asserts
 * its Digest buffer against this. */
#define EVP_MAX_MD_SIZE 64

typedef struct evp_md_st EVP_MD;
typedef struct evp_md_ctx_st EVP_MD_CTX;
typedef struct ossl_lib_ctx_st OSSL_LIB_CTX;
typedef struct ossl_param_st OSSL_PARAM;
typedef struct engine_st ENGINE;

/* One-shot digest. Returns 1 on success, 0 on failure (unknown
 * algorithm name, null output). libctx/propq must be NULL: there
 * are no providers or property queries in this shim. */
int EVP_Q_digest(OSSL_LIB_CTX* libctx, char const* name, char const* propq,
    void const* data, size_t datalen, unsigned char* md, size_t* mdlen);

/* Streaming digest, as LibCrypto's Hasher uses it. EVP_MD_fetch
 * returns NULL for an unknown name; the result is freed with
 * EVP_MD_free (NULL is accepted). A context must be initialised
 * with EVP_DigestInit_ex before update/final, and re-initialised
 * after final before reuse. */
EVP_MD* EVP_MD_fetch(OSSL_LIB_CTX* libctx, char const* name, char const* propq);
void EVP_MD_free(EVP_MD* md);
EVP_MD_CTX* EVP_MD_CTX_new(void);
void EVP_MD_CTX_free(EVP_MD_CTX* ctx);
int EVP_DigestInit_ex(EVP_MD_CTX* ctx, EVP_MD const* type, ENGINE* impl);
int EVP_DigestUpdate(EVP_MD_CTX* ctx, void const* data, size_t count);
int EVP_DigestFinal_ex(EVP_MD_CTX* ctx, unsigned char* md, unsigned int* size);

/* One-shot MAC. Only name="HMAC" with subalg naming a digest
 * above is implemented; params must be NULL. Returns out on
 * success, NULL on failure. */
unsigned char* EVP_Q_mac(OSSL_LIB_CTX* libctx, char const* name, char const* propq,
    char const* subalg, OSSL_PARAM const* params, void const* key, size_t keylen,
    void const* data, size_t datalen, unsigned char* out, size_t outsize, size_t* outlen);

#ifdef __cplusplus
}
#endif

#endif
