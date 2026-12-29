// SPDX-License-Identifier: MIT
// r9 shim (#186): the OpenSSL EVP digest/HMAC surface pinned
// upstream LibCrypto Hash/Hash.cpp + Authentication/HMAC.cpp link
// against, implemented for exactly the kinds LibCrypto's HashKind
// names: SHA1, SHA256, SHA384, SHA512, SHA3-256, SHA3-384,
// SHA3-512 (FIPS 180-4 / FIPS 202), and HMAC (RFC 2104) over them.
// Nothing here is upstream Ladybird or OpenSSL code.
//
// Why hand-written at all: at the pin LibCrypto contains no hash
// implementation of its own — it delegates to OpenSSL EVP and
// links OpenSSL::Crypto (upstream/LibCrypto/CMakeLists.txt), and
// r9 has no OpenSSL. The alternatives were vendoring all of
// OpenSSL (its platform layer wants POSIX sockets/files/threads
// in shapes r9 deliberately does not have yet) or leaving
// LibCrypto unbuildable. This shim is the labelled stopgap, in
// the same spirit as textcodec_shim (#176): exact API, exact
// answers for the implemented subset, clean failure outside it,
// and a guest known-answer proof. It is NOT audited, NOT
// constant-time in any claimed sense beyond the compression
// functions having no secret-dependent branches or table lookups,
// and must not be used for TLS, key derivation for real secrets,
// or signature verification. When real OpenSSL (or an audited
// equivalent) lands, delete this file wholesale; the EVP
// signatures already match. Gaps: upstream/GAPS.md (#186).
//
// Single-threaded like the rest of the r9 C ABI today: the error
// string below is one static slot, not a per-thread queue.
//
// EXPERIMENT GATE (#198): this file must never compile into a
// default/production build. CMake only adds it under
// R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=ON, which also defines the
// macro below; compiling it any other way is a hard error, so
// the gate does not rely on comments or on CMake alone.
#ifndef R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
#error "crypto_shim.cpp is unaudited hand-written crypto behind EVP symbols; build only with R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=ON (experiment, vectors only). Default builds fail closed: hashes unavailable until vetted crypto lands (#198)."
#endif
#include <stddef.h> // LibCrypto/OpenSSLForward.h assumes size_t
#include <LibCrypto/OpenSSLForward.h>
#include <openssl/evp.h>

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

namespace {

// Last failure, for ERR_print_errors_cb (declared in upstream
// LibCrypto/OpenSSLForward.h, used by LibCrypto/OpenSSL.h's
// OPENSSL_TRY macros). One slot; cleared when printed.
char const* g_last_error = nullptr;

int fail(char const* message)
{
    g_last_error = message;
    return 0;
}

enum class Kind {
    SHA1,
    SHA256,
    SHA384,
    SHA512,
    SHA3_256,
    SHA3_384,
    SHA3_512,
};

struct Spec {
    char const* name; // OpenSSL name, as LibCrypto passes it
    Kind kind;
    size_t digest_size;
    size_t block_size; // compression block; Keccak rate for SHA3.
                       // Also the HMAC block size, as in OpenSSL.
};

Spec const kSpecs[] = {
    { "SHA1", Kind::SHA1, 20, 64 },
    { "SHA256", Kind::SHA256, 32, 64 },
    { "SHA384", Kind::SHA384, 48, 128 },
    { "SHA512", Kind::SHA512, 64, 128 },
    { "SHA3-256", Kind::SHA3_256, 32, 136 },
    { "SHA3-384", Kind::SHA3_384, 48, 104 },
    { "SHA3-512", Kind::SHA3_512, 64, 72 },
};

bool name_equal(char const* a, char const* b)
{
    // OpenSSL algorithm names are case-insensitive.
    while (*a && *b) {
        char ca = *a++;
        char cb = *b++;
        if (ca >= 'A' && ca <= 'Z')
            ca = static_cast<char>(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z')
            cb = static_cast<char>(cb - 'A' + 'a');
        if (ca != cb)
            return false;
    }
    return *a == *b;
}

Spec const* find_spec(char const* name)
{
    if (!name)
        return nullptr;
    for (auto const& spec : kSpecs) {
        if (name_equal(name, spec.name))
            return &spec;
    }
    return nullptr;
}

uint32_t rotr32(uint32_t x, unsigned n) { return (x >> n) | (x << (32 - n)); }
uint32_t rotl32(uint32_t x, unsigned n) { return (x << n) | (x >> (32 - n)); }
uint64_t rotr64(uint64_t x, unsigned n) { return (x >> n) | (x << (64 - n)); }
uint64_t rotl64(uint64_t x, unsigned n) { return (x << n) | (x >> (64 - n)); }

uint32_t load_be32(unsigned char const* p)
{
    return (static_cast<uint32_t>(p[0]) << 24) | (static_cast<uint32_t>(p[1]) << 16)
        | (static_cast<uint32_t>(p[2]) << 8) | static_cast<uint32_t>(p[3]);
}

uint64_t load_be64(unsigned char const* p)
{
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i)
        v = (v << 8) | p[i];
    return v;
}

void store_be32(unsigned char* p, uint32_t v)
{
    p[0] = static_cast<unsigned char>(v >> 24);
    p[1] = static_cast<unsigned char>(v >> 16);
    p[2] = static_cast<unsigned char>(v >> 8);
    p[3] = static_cast<unsigned char>(v);
}

void store_be64(unsigned char* p, uint64_t v)
{
    for (int i = 7; i >= 0; --i) {
        p[i] = static_cast<unsigned char>(v);
        v >>= 8;
    }
}

struct DigestState {
    Spec const* spec { nullptr };
    uint32_t h32[8] {};
    uint64_t h64[8] {};
    uint64_t keccak[25] {};
    unsigned char block[144] {}; // >= every block_size above
    size_t block_len { 0 };
    uint64_t total_len { 0 };
};

void compress_sha1(DigestState& s, unsigned char const* block)
{
    uint32_t w[80];
    for (int i = 0; i < 16; ++i)
        w[i] = load_be32(block + 4 * i);
    for (int i = 16; i < 80; ++i)
        w[i] = rotl32(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
    uint32_t a = s.h32[0], b = s.h32[1], c = s.h32[2], d = s.h32[3], e = s.h32[4];
    for (int i = 0; i < 80; ++i) {
        uint32_t f, k;
        if (i < 20) {
            f = (b & c) | (~b & d);
            k = 0x5a827999;
        } else if (i < 40) {
            f = b ^ c ^ d;
            k = 0x6ed9eba1;
        } else if (i < 60) {
            f = (b & c) | (b & d) | (c & d);
            k = 0x8f1bbcdc;
        } else {
            f = b ^ c ^ d;
            k = 0xca62c1d6;
        }
        uint32_t tmp = rotl32(a, 5) + f + e + k + w[i];
        e = d;
        d = c;
        c = rotl32(b, 30);
        b = a;
        a = tmp;
    }
    s.h32[0] += a;
    s.h32[1] += b;
    s.h32[2] += c;
    s.h32[3] += d;
    s.h32[4] += e;
}

void compress_sha256(DigestState& s, unsigned char const* block)
{
    // Round constants: fractional parts of cube roots of the
    // first 64 primes (FIPS 180-4 §4.2.2).
    static uint32_t const k[64] = {
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5,
        0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
        0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
        0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5,
        0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    };
    uint32_t w[64];
    for (int i = 0; i < 16; ++i)
        w[i] = load_be32(block + 4 * i);
    for (int i = 16; i < 64; ++i) {
        uint32_t s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >> 3);
        uint32_t s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t a = s.h32[0], b = s.h32[1], c = s.h32[2], d = s.h32[3];
    uint32_t e = s.h32[4], f = s.h32[5], g = s.h32[6], h = s.h32[7];
    for (int i = 0; i < 64; ++i) {
        uint32_t s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
        uint32_t ch = (e & f) ^ (~e & g);
        uint32_t tmp1 = h + s1 + ch + k[i] + w[i];
        uint32_t s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t tmp2 = s0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + tmp1;
        d = c;
        c = b;
        b = a;
        a = tmp1 + tmp2;
    }
    s.h32[0] += a;
    s.h32[1] += b;
    s.h32[2] += c;
    s.h32[3] += d;
    s.h32[4] += e;
    s.h32[5] += f;
    s.h32[6] += g;
    s.h32[7] += h;
}

void compress_sha512(DigestState& s, unsigned char const* block)
{
    // Round constants: fractional parts of cube roots of the
    // first 80 primes (FIPS 180-4 §4.2.3). SHA384 shares this
    // compression with its own initial value and truncation.
    static uint64_t const k[80] = {
        0x428a2f98d728ae22ULL, 0x7137449123ef65cdULL, 0xb5c0fbcfec4d3b2fULL, 0xe9b5dba58189dbbcULL,
        0x3956c25bf348b538ULL, 0x59f111f1b605d019ULL, 0x923f82a4af194f9bULL, 0xab1c5ed5da6d8118ULL,
        0xd807aa98a3030242ULL, 0x12835b0145706fbeULL, 0x243185be4ee4b28cULL, 0x550c7dc3d5ffb4e2ULL,
        0x72be5d74f27b896fULL, 0x80deb1fe3b1696b1ULL, 0x9bdc06a725c71235ULL, 0xc19bf174cf692694ULL,
        0xe49b69c19ef14ad2ULL, 0xefbe4786384f25e3ULL, 0x0fc19dc68b8cd5b5ULL, 0x240ca1cc77ac9c65ULL,
        0x2de92c6f592b0275ULL, 0x4a7484aa6ea6e483ULL, 0x5cb0a9dcbd41fbd4ULL, 0x76f988da831153b5ULL,
        0x983e5152ee66dfabULL, 0xa831c66d2db43210ULL, 0xb00327c898fb213fULL, 0xbf597fc7beef0ee4ULL,
        0xc6e00bf33da88fc2ULL, 0xd5a79147930aa725ULL, 0x06ca6351e003826fULL, 0x142929670a0e6e70ULL,
        0x27b70a8546d22ffcULL, 0x2e1b21385c26c926ULL, 0x4d2c6dfc5ac42aedULL, 0x53380d139d95b3dfULL,
        0x650a73548baf63deULL, 0x766a0abb3c77b2a8ULL, 0x81c2c92e47edaee6ULL, 0x92722c851482353bULL,
        0xa2bfe8a14cf10364ULL, 0xa81a664bbc423001ULL, 0xc24b8b70d0f89791ULL, 0xc76c51a30654be30ULL,
        0xd192e819d6ef5218ULL, 0xd69906245565a910ULL, 0xf40e35855771202aULL, 0x106aa07032bbd1b8ULL,
        0x19a4c116b8d2d0c8ULL, 0x1e376c085141ab53ULL, 0x2748774cdf8eeb99ULL, 0x34b0bcb5e19b48a8ULL,
        0x391c0cb3c5c95a63ULL, 0x4ed8aa4ae3418acbULL, 0x5b9cca4f7763e373ULL, 0x682e6ff3d6b2b8a3ULL,
        0x748f82ee5defb2fcULL, 0x78a5636f43172f60ULL, 0x84c87814a1f0ab72ULL, 0x8cc702081a6439ecULL,
        0x90befffa23631e28ULL, 0xa4506cebde82bde9ULL, 0xbef9a3f7b2c67915ULL, 0xc67178f2e372532bULL,
        0xca273eceea26619cULL, 0xd186b8c721c0c207ULL, 0xeada7dd6cde0eb1eULL, 0xf57d4f7fee6ed178ULL,
        0x06f067aa72176fbaULL, 0x0a637dc5a2c898a6ULL, 0x113f9804bef90daeULL, 0x1b710b35131c471bULL,
        0x28db77f523047d84ULL, 0x32caab7b40c72493ULL, 0x3c9ebe0a15c9bebcULL, 0x431d67c49c100d4cULL,
        0x4cc5d4becb3e42b6ULL, 0x597f299cfc657e2aULL, 0x5fcb6fab3ad6faecULL, 0x6c44198c4a475817ULL,
    };
    uint64_t w[80];
    for (int i = 0; i < 16; ++i)
        w[i] = load_be64(block + 8 * i);
    for (int i = 16; i < 80; ++i) {
        uint64_t s0 = rotr64(w[i - 15], 1) ^ rotr64(w[i - 15], 8) ^ (w[i - 15] >> 7);
        uint64_t s1 = rotr64(w[i - 2], 19) ^ rotr64(w[i - 2], 61) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint64_t a = s.h64[0], b = s.h64[1], c = s.h64[2], d = s.h64[3];
    uint64_t e = s.h64[4], f = s.h64[5], g = s.h64[6], h = s.h64[7];
    for (int i = 0; i < 80; ++i) {
        uint64_t s1 = rotr64(e, 14) ^ rotr64(e, 18) ^ rotr64(e, 41);
        uint64_t ch = (e & f) ^ (~e & g);
        uint64_t tmp1 = h + s1 + ch + k[i] + w[i];
        uint64_t s0 = rotr64(a, 28) ^ rotr64(a, 34) ^ rotr64(a, 39);
        uint64_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint64_t tmp2 = s0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + tmp1;
        d = c;
        c = b;
        b = a;
        a = tmp1 + tmp2;
    }
    s.h64[0] += a;
    s.h64[1] += b;
    s.h64[2] += c;
    s.h64[3] += d;
    s.h64[4] += e;
    s.h64[5] += f;
    s.h64[6] += g;
    s.h64[7] += h;
}

void keccak_f1600(uint64_t state[25])
{
    // Round constants (FIPS 202 §3.2.5) and the rho/pi lane
    // traversal of the Keccak reference formulation.
    static uint64_t const rc[24] = {
        0x0000000000000001ULL, 0x0000000000008082ULL, 0x800000000000808aULL, 0x8000000080008000ULL,
        0x000000000000808bULL, 0x0000000080000001ULL, 0x8000000080008081ULL, 0x8000000000008009ULL,
        0x000000000000008aULL, 0x0000000000000088ULL, 0x0000000080008009ULL, 0x000000008000000aULL,
        0x000000008000808bULL, 0x800000000000008bULL, 0x8000000000008089ULL, 0x8000000000008003ULL,
        0x8000000000008002ULL, 0x8000000000000080ULL, 0x000000000000800aULL, 0x800000008000000aULL,
        0x8000000080008081ULL, 0x8000000000008080ULL, 0x0000000080000001ULL, 0x8000000080008008ULL,
    };
    static unsigned char const rotc[24] = {
        1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14,
        27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44,
    };
    static unsigned char const piln[24] = {
        10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4,
        15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1,
    };
    for (int round = 0; round < 24; ++round) {
        uint64_t bc[5];
        for (int i = 0; i < 5; ++i)
            bc[i] = state[i] ^ state[i + 5] ^ state[i + 10] ^ state[i + 15] ^ state[i + 20];
        for (int i = 0; i < 5; ++i) {
            uint64_t t = bc[(i + 4) % 5] ^ rotl64(bc[(i + 1) % 5], 1);
            for (int j = 0; j < 25; j += 5)
                state[j + i] ^= t;
        }
        uint64_t t = state[1];
        for (int i = 0; i < 24; ++i) {
            int j = piln[i];
            uint64_t tmp = state[j];
            state[j] = rotl64(t, rotc[i]);
            t = tmp;
        }
        for (int j = 0; j < 25; j += 5) {
            for (int i = 0; i < 5; ++i)
                bc[i] = state[j + i];
            for (int i = 0; i < 5; ++i)
                state[j + i] ^= ~bc[(i + 1) % 5] & bc[(i + 2) % 5];
        }
        state[0] ^= rc[round];
    }
}

void absorb_keccak_block(DigestState& s, unsigned char const* block)
{
    size_t rate = s.spec->block_size;
    for (size_t i = 0; i < rate; ++i)
        s.keccak[i / 8] ^= static_cast<uint64_t>(block[i]) << (8 * (i % 8));
    keccak_f1600(s.keccak);
}

void compress_block(DigestState& s, unsigned char const* block)
{
    switch (s.spec->kind) {
    case Kind::SHA1:
        compress_sha1(s, block);
        break;
    case Kind::SHA256:
        compress_sha256(s, block);
        break;
    case Kind::SHA384:
    case Kind::SHA512:
        compress_sha512(s, block);
        break;
    case Kind::SHA3_256:
    case Kind::SHA3_384:
    case Kind::SHA3_512:
        absorb_keccak_block(s, block);
        break;
    }
}

void state_init(DigestState& s, Spec const* spec)
{
    s = DigestState {};
    s.spec = spec;
    switch (spec->kind) {
    case Kind::SHA1: {
        uint32_t const iv[5] = { 0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0 };
        memcpy(s.h32, iv, sizeof(iv));
        break;
    }
    case Kind::SHA256: {
        // Fractional parts of square roots of the first 8 primes.
        uint32_t const iv[8] = {
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        };
        memcpy(s.h32, iv, sizeof(iv));
        break;
    }
    case Kind::SHA512: {
        uint64_t const iv[8] = {
            0x6a09e667f3bcc908ULL, 0xbb67ae8584caa73bULL, 0x3c6ef372fe94f82bULL, 0xa54ff53a5f1d36f1ULL,
            0x510e527fade682d1ULL, 0x9b05688c2b3e6c1fULL, 0x1f83d9abfb41bd6bULL, 0x5be0cd19137e2179ULL,
        };
        memcpy(s.h64, iv, sizeof(iv));
        break;
    }
    case Kind::SHA384: {
        // Square roots of primes 9..16 (FIPS 180-4 §5.3.4).
        uint64_t const iv[8] = {
            0xcbbb9d5dc1059ed8ULL, 0x629a292a367cd507ULL, 0x9159015a3070dd17ULL, 0x152fecd8f70e5939ULL,
            0x67332667ffc00b31ULL, 0x8eb44a8768581511ULL, 0xdb0c2e0d64f98fa7ULL, 0x47b5481dbefa4fa4ULL,
        };
        memcpy(s.h64, iv, sizeof(iv));
        break;
    }
    case Kind::SHA3_256:
    case Kind::SHA3_384:
    case Kind::SHA3_512:
        break; // Keccak state starts at zero.
    }
}

bool state_update(DigestState& s, unsigned char const* data, size_t len)
{
    if (len > 0 && !data)
        return false;
    if (len > UINT64_MAX - s.total_len)
        return false;
    s.total_len += len;
    size_t block_size = s.spec->block_size;
    while (len > 0) {
        size_t take = block_size - s.block_len;
        if (take > len)
            take = len;
        memcpy(s.block + s.block_len, data, take);
        s.block_len += take;
        data += take;
        len -= take;
        if (s.block_len == block_size) {
            compress_block(s, s.block);
            s.block_len = 0;
        }
    }
    return true;
}

void state_final(DigestState& s, unsigned char* out)
{
    size_t block_size = s.spec->block_size;
    if (s.spec->kind == Kind::SHA3_256 || s.spec->kind == Kind::SHA3_384
        || s.spec->kind == Kind::SHA3_512) {
        // pad10*1 with the SHA3 domain suffix 0x06 (FIPS 202 §6.1).
        for (size_t i = s.block_len; i < block_size; ++i)
            s.block[i] = 0;
        s.block[s.block_len] |= 0x06;
        s.block[block_size - 1] |= 0x80;
        absorb_keccak_block(s, s.block);
        // Digest is no longer than the rate for all three kinds,
        // so one squeeze block suffices.
        for (size_t i = 0; i < s.spec->digest_size; ++i)
            out[i] = static_cast<unsigned char>(s.keccak[i / 8] >> (8 * (i % 8)));
        return;
    }
    // Merkle–Damgård padding: 0x80, zeros, big-endian bit length
    // (64-bit for SHA1/SHA256, 128-bit for SHA384/SHA512).
    size_t length_size = (s.spec->kind == Kind::SHA384 || s.spec->kind == Kind::SHA512) ? 16 : 8;
    uint64_t bit_len_low = s.total_len << 3;
    uint64_t bit_len_high = s.total_len >> 61;
    s.block[s.block_len++] = 0x80;
    if (s.block_len > block_size - length_size) {
        while (s.block_len < block_size)
            s.block[s.block_len++] = 0;
        compress_block(s, s.block);
        s.block_len = 0;
    }
    while (s.block_len < block_size - length_size)
        s.block[s.block_len++] = 0;
    if (length_size == 16) {
        store_be64(s.block + block_size - 16, bit_len_high);
        store_be64(s.block + block_size - 8, bit_len_low);
    } else {
        store_be64(s.block + block_size - 8, bit_len_low);
    }
    compress_block(s, s.block);
    switch (s.spec->kind) {
    case Kind::SHA1:
        for (int i = 0; i < 5; ++i)
            store_be32(out + 4 * i, s.h32[i]);
        break;
    case Kind::SHA256:
        for (int i = 0; i < 8; ++i)
            store_be32(out + 4 * i, s.h32[i]);
        break;
    case Kind::SHA384:
        for (int i = 0; i < 6; ++i)
            store_be64(out + 8 * i, s.h64[i]);
        break;
    case Kind::SHA512:
        for (int i = 0; i < 8; ++i)
            store_be64(out + 8 * i, s.h64[i]);
        break;
    case Kind::SHA3_256:
    case Kind::SHA3_384:
    case Kind::SHA3_512:
        break; // Handled above.
    }
}

bool digest_oneshot(Spec const* spec, unsigned char const* data, size_t len, unsigned char* out)
{
    DigestState state;
    state_init(state, spec);
    if (!state_update(state, data, len))
        return false;
    state_final(state, out);
    return true;
}

} // namespace

struct evp_md_st {
    Spec const* spec;
};

struct evp_md_ctx_st {
    DigestState state;
    bool initialized { false };
};

extern "C" {

int EVP_Q_digest(OSSL_LIB_CTX* libctx, char const* name, char const* propq,
    void const* data, size_t datalen, unsigned char* md, size_t* mdlen)
{
    if (libctx || propq)
        return fail("r9 crypto_shim: providers/property queries are not implemented\n");
    Spec const* spec = find_spec(name);
    if (!spec)
        return fail("r9 crypto_shim: unknown digest algorithm\n");
    if (!md)
        return fail("r9 crypto_shim: EVP_Q_digest with null output\n");
    if (!digest_oneshot(spec, static_cast<unsigned char const*>(data), datalen, md))
        return fail("r9 crypto_shim: EVP_Q_digest bad input\n");
    if (mdlen)
        *mdlen = spec->digest_size;
    return 1;
}

EVP_MD* EVP_MD_fetch(OSSL_LIB_CTX* libctx, char const* name, char const* propq)
{
    if (libctx || propq) {
        fail("r9 crypto_shim: providers/property queries are not implemented\n");
        return nullptr;
    }
    Spec const* spec = find_spec(name);
    if (!spec) {
        fail("r9 crypto_shim: unknown digest algorithm\n");
        return nullptr;
    }
    auto* md = static_cast<EVP_MD*>(malloc(sizeof(EVP_MD)));
    if (!md) {
        fail("r9 crypto_shim: out of memory\n");
        return nullptr;
    }
    md->spec = spec;
    return md;
}

void EVP_MD_free(EVP_MD* md)
{
    free(md);
}

EVP_MD_CTX* EVP_MD_CTX_new(void)
{
    auto* ctx = static_cast<EVP_MD_CTX*>(calloc(1, sizeof(EVP_MD_CTX)));
    if (!ctx)
        fail("r9 crypto_shim: out of memory\n");
    return ctx;
}

void EVP_MD_CTX_free(EVP_MD_CTX* ctx)
{
    free(ctx);
}

int EVP_DigestInit_ex(EVP_MD_CTX* ctx, EVP_MD const* type, ENGINE* impl)
{
    if (!ctx || !type)
        return fail("r9 crypto_shim: EVP_DigestInit_ex null argument\n");
    if (impl)
        return fail("r9 crypto_shim: ENGINEs are not implemented\n");
    state_init(ctx->state, type->spec);
    ctx->initialized = true;
    return 1;
}

int EVP_DigestUpdate(EVP_MD_CTX* ctx, void const* data, size_t count)
{
    if (!ctx || !ctx->initialized)
        return fail("r9 crypto_shim: EVP_DigestUpdate before init\n");
    if (!state_update(ctx->state, static_cast<unsigned char const*>(data), count))
        return fail("r9 crypto_shim: EVP_DigestUpdate bad input\n");
    return 1;
}

int EVP_DigestFinal_ex(EVP_MD_CTX* ctx, unsigned char* md, unsigned int* size)
{
    if (!ctx || !ctx->initialized || !md)
        return fail("r9 crypto_shim: EVP_DigestFinal_ex before init or null output\n");
    state_final(ctx->state, md);
    if (size)
        *size = static_cast<unsigned int>(ctx->state.spec->digest_size);
    ctx->initialized = false;
    return 1;
}

unsigned char* EVP_Q_mac(OSSL_LIB_CTX* libctx, char const* name, char const* propq,
    char const* subalg, OSSL_PARAM const* params, void const* key, size_t keylen,
    void const* data, size_t datalen, unsigned char* out, size_t outsize, size_t* outlen)
{
    if (libctx || propq || params) {
        fail("r9 crypto_shim: providers/property queries/params are not implemented\n");
        return nullptr;
    }
    if (!name || !name_equal(name, "HMAC")) {
        fail("r9 crypto_shim: only HMAC is implemented\n");
        return nullptr;
    }
    Spec const* spec = find_spec(subalg);
    if (!spec) {
        fail("r9 crypto_shim: unknown HMAC digest algorithm\n");
        return nullptr;
    }
    if (!out || outsize < spec->digest_size) {
        fail("r9 crypto_shim: EVP_Q_mac output too small\n");
        return nullptr;
    }
    if ((keylen > 0 && !key) || (datalen > 0 && !data)) {
        fail("r9 crypto_shim: EVP_Q_mac bad input\n");
        return nullptr;
    }
    // RFC 2104: keys longer than the block size are hashed first,
    // then zero-padded to the block size.
    unsigned char key_block[144] = {};
    if (keylen > spec->block_size) {
        if (!digest_oneshot(spec, static_cast<unsigned char const*>(key), keylen, key_block)) {
            fail("r9 crypto_shim: HMAC key hashing failed\n");
            return nullptr;
        }
    } else if (keylen > 0) {
        memcpy(key_block, key, keylen);
    }
    unsigned char pad[144];
    unsigned char inner[EVP_MAX_MD_SIZE];
    DigestState state;
    for (size_t i = 0; i < spec->block_size; ++i)
        pad[i] = static_cast<unsigned char>(key_block[i] ^ 0x36);
    state_init(state, spec);
    if (!state_update(state, pad, spec->block_size)
        || !state_update(state, static_cast<unsigned char const*>(data), datalen)) {
        fail("r9 crypto_shim: HMAC inner hash failed\n");
        return nullptr;
    }
    state_final(state, inner);
    for (size_t i = 0; i < spec->block_size; ++i)
        pad[i] = static_cast<unsigned char>(key_block[i] ^ 0x5c);
    state_init(state, spec);
    if (!state_update(state, pad, spec->block_size)
        || !state_update(state, inner, spec->digest_size)) {
        fail("r9 crypto_shim: HMAC outer hash failed\n");
        return nullptr;
    }
    state_final(state, out);
    // Key material does not linger in this frame.
    memset(key_block, 0, sizeof(key_block));
    memset(pad, 0, sizeof(pad));
    memset(inner, 0, sizeof(inner));
    if (outlen)
        *outlen = spec->digest_size;
    return out;
}

// Declared in upstream LibCrypto/OpenSSLForward.h. Prints the one
// recorded failure (with the trailing newline LibCrypto/OpenSSL.h's
// openssl_print_errors expects to trim) and clears it.
void ERR_print_errors_cb(int (*cb)(char const* str, size_t len, void* u), void* u)
{
    if (!cb)
        return;
    char const* message = g_last_error ? g_last_error : "r9 crypto_shim: no error recorded\n";
    cb(message, strlen(message), u);
    g_last_error = nullptr;
}

// Declared in upstream LibCrypto/OpenSSLForward.h for
// OpenSSL_X509's destructor. This shim has no X509 surface, so no
// X509 object can exist to free: NULL is a no-op and anything else
// is a bug in the caller, not something to silently leak or fake.
void X509_free(X509* x509)
{
    if (x509)
        abort();
}

} // extern "C"
