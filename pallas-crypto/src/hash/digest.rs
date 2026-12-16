//! One-shot cryptographic digest functions.
//!
//! Covers the fixed-output hash functions used alongside the Blake2b
//! [`Hasher`](super::Hasher): SHA2-256, SHA3-256, Keccak-256 and RIPEMD-160.

use cryptoxide::digest::Digest as _;
use cryptoxide::ripemd160::Ripemd160;
use cryptoxide::sha2::Sha256;
use cryptoxide::sha3::{Keccak256, Sha3_256};

/// Compute the SHA2-256 digest (FIPS 180-4) of `bytes`.
pub fn sha2_256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    // Feed <256-byte multiples of the 64-byte block size so cryptoxide 0.4.4
    // stays on its alignment-safe reference path instead of its SSE4.1/AVX paths.
    for chunk in bytes.chunks(192) {
        hasher.input(chunk);
    }
    let mut out = [0u8; 32];
    hasher.result(&mut out);
    out
}

/// Compute the SHA3-256 digest (FIPS 202) of `bytes`.
pub fn sha3_256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha3_256::new();
    hasher.input(bytes);
    let mut out = [0u8; 32];
    hasher.result(&mut out);
    out
}

/// Compute the Keccak-256 digest (Keccak round-3 submission) of `bytes`.
pub fn keccak_256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak256::new();
    hasher.input(bytes);
    let mut out = [0u8; 32];
    hasher.result(&mut out);
    out
}

/// Compute the RIPEMD-160 digest of `bytes`.
pub fn ripemd_160(bytes: &[u8]) -> [u8; 20] {
    let mut hasher = Ripemd160::new();
    hasher.input(bytes);
    let mut out = [0u8; 20];
    hasher.result(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // NIST FIPS 180-4 / CAVP SHA256ShortMessage.rsp vectors.
    #[test]
    fn sha2_256_nist_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (
                b"",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(hex::encode(sha2_256(input)), *expected);
        }

        // 200-bit CAVP ShortMsg vector.
        let msg_200 = hex::decode("2e7ea84da4bc4d7cfb463e3f2c8647057afff3fbececa1d200").unwrap();
        assert_eq!(
            hex::encode(sha2_256(&msg_200)),
            "76e3acbc718836f2df8ad2d0d2d76f0cfa5fea0986be918f10bcee730df441b9"
        );

        // One million repetitions of 'a'.
        let million_a = vec![b'a'; 1_000_000];
        assert_eq!(
            hex::encode(sha2_256(&million_a)),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha2_256_unaligned_slices() {
        let payload: Vec<u8> = (0..1025).map(|i| (i % 251) as u8).collect();
        let expected = [
            (
                257,
                "a2c6cad2ffa699b14538231fef914f45d30440389e6f8d79091efba836165a2b",
            ),
            (
                513,
                "c2525d534358baf2020a2560015aa2adbd23d94eeec6455c24092aafdd8cf1b5",
            ),
            (
                1025,
                "bc0b6b10b89b9487a12fda2a8cc13194e7091c217aabf8b92846274026f4bcd0",
            ),
        ];

        for offset in 0..4 {
            let mut shifted = vec![0xeeu8; offset + payload.len()];
            shifted[offset..].copy_from_slice(&payload);
            for (len, digest) in expected {
                assert_eq!(
                    hex::encode(sha2_256(&shifted[offset..offset + len])),
                    digest
                );
            }
        }
    }

    // NIST FIPS 202 / CAVP SHA3_256ShortMessage.rsp vectors.
    #[test]
    fn sha3_256_nist_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (
                b"",
                "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
            ),
            (
                b"abc",
                "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "41c0dba2a9d6240849100376a8235e2c82e1b9998a999e21db32dd97496d3376",
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                "916f6061fe879741ca6469b43971dfdb28b1a32dc36cb3254e812be27aad1d18",
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(hex::encode(sha3_256(input)), *expected);
        }

        // 200-bit CAVP ShortMsg vector.
        let msg_200 = hex::decode("9b3fdf8d448680840d6284f2997d3af55ffd85f6f4b33d7f8d").unwrap();
        assert_eq!(
            hex::encode(sha3_256(&msg_200)),
            "25005d10e84ff97c74a589013be42fb37f68db64bdfc7626efc0dd628077493a"
        );

        // One million repetitions of 'a'.
        let million_a = vec![b'a'; 1_000_000];
        assert_eq!(
            hex::encode(sha3_256(&million_a)),
            "5c8875ae474a3634ba4fd55ec85bffd661f32aca75c6d699d0cdcb6c115891c1"
        );
    }

    // Keccak round-3 submission (pre-FIPS 202 padding) vectors.
    #[test]
    fn keccak_256_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (
                b"",
                "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470",
            ),
            (
                b"abc",
                "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "45d3b367a6904e6e8d502ee04999a7c27647f91fa845d456525fd352ae3d7371",
            ),
            (
                b"The quick brown fox jumps over the lazy dog",
                "4d741b6f1eb29cb2a9b9911c82f56fa8d73b04959d3d9d222895df6c0b28aa15",
            ),
            (
                b"The quick brown fox jumps over the lazy dog.",
                "578951e24efd62a3d63a86f7cd19aaa53c898fe287d2552133220370240b572d",
            ),
        ];

        for (input, expected) in cases {
            let digest = keccak_256(input);
            assert_eq!(hex::encode(digest), *expected);
            assert_ne!(digest, sha3_256(input));
        }

        // 200-bit ShortMsgKAT_256.txt vector.
        let msg_200 = hex::decode("aafdc9243d3d4a096558a360cc27c8d862f0be73db5e88aa55").unwrap();
        assert_eq!(
            hex::encode(keccak_256(&msg_200)),
            "6fffa070b865be3ee766dc2db49b6aa55c369f7de3703ada2612d754145c01e6"
        );
    }

    // Dobbertin, Bosselaers, Preneel (1996) RIPEMD-160 paper test vectors.
    #[test]
    fn ripemd_160_paper_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (b"", "9c1185a5c5e9fc54612808977ee8f548b2258d31"),
            (b"a", "0bdc9d2d256b3ee9daae347be6f4dc835a467ffe"),
            (b"abc", "8eb208f7e05d987a9b044a8e98c6b087f15a0bfc"),
            (
                b"message digest",
                "5d0689ef49d2fae572b881b123a85ffa21595f36",
            ),
            (
                b"abcdefghijklmnopqrstuvwxyz",
                "f71c27109c692c1b56bbdceb5b9d2865b3708dbc",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "12a053384a9c0c88e405a06c27dcf49ada62eb2b",
            ),
            (
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "b0e20b6e3116640286ed3a87a5713079b21f5189",
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(hex::encode(ripemd_160(input)), *expected);
        }

        // 8 repetitions of "1234567890".
        let digits = b"1234567890".repeat(8);
        assert_eq!(
            hex::encode(ripemd_160(&digits)),
            "9b752e45573d4b39f4dbd3323cab82bf63326bfb"
        );

        // One million repetitions of 'a'.
        let million_a = vec![b'a'; 1_000_000];
        assert_eq!(
            hex::encode(ripemd_160(&million_a)),
            "52783243c1697bdbe16d37f97f68f08325dc1528"
        );

        // 200-bit conformance vector.
        let msg_200 = hex::decode("2e7ea84da4bc4d7cfb463e3f2c8647057afff3fbececa1d200").unwrap();
        assert_eq!(
            hex::encode(ripemd_160(&msg_200)),
            "f18921115370b049e99dfdd49fc92b371dd7c7e9"
        );
    }
}
