#![cfg(feature = "secp256k1")]

use pallas_crypto::hash::digest::{sha2_256, sha3_256};
use pallas_crypto::key::secp256k1::{Error, verify_ecdsa, verify_schnorr};

const BIP340_CSV: &str = include_str!("data/bip340_test_vectors.csv");
const PLUTUS_ECDSA_VECTORS: &str = include_str!("data/plutus_secp256k1_ecdsa.txt");
const PLUTUS_SCHNORR_VECTORS: &str = include_str!("data/plutus_secp256k1_schnorr.txt");

#[test]
fn bip340_test_vectors() {
    let mut checked = 0;

    for line in BIP340_CSV.lines().skip(1) {
        let fields: Vec<&str> = line.splitn(8, ',').collect();
        let [
            index,
            _sk,
            pk_hex,
            _aux,
            msg_hex,
            sig_hex,
            expected,
            _comment,
        ] = fields[..]
        else {
            panic!("malformed BIP-340 CSV row: {line}");
        };

        let pk = hex::decode(pk_hex).unwrap();
        let msg = hex::decode(msg_hex).unwrap();
        let sig = hex::decode(sig_hex).unwrap();
        let result = verify_schnorr(&pk, &msg, &sig);

        // Under CIP-49, x-only public keys that fail secp256k1_xonly_pubkey_parse
        // (vectors 5 and 14) return Err rather than Ok(false).
        match (index, expected) {
            ("5" | "14", "FALSE") => {
                assert_eq!(
                    result,
                    Err(Error::InvalidPublicKey),
                    "BIP-340 vector {index} should fail public key parsing"
                );
            }
            (_, "TRUE") => {
                assert_eq!(result, Ok(true), "BIP-340 vector {index} should verify");
            }
            (_, "FALSE") => {
                assert_eq!(
                    result,
                    Ok(false),
                    "BIP-340 vector {index} should return Ok(false)"
                );
            }
            _ => panic!("unexpected verdict {expected} in BIP-340 vector {index}"),
        }

        checked += 1;
    }

    assert_eq!(checked, 19, "unexpected number of BIP-340 vectors");
}

#[test]
fn plutus_conformance_ecdsa_vectors() {
    let mut checked = 0;

    for line in PLUTUS_ECDSA_VECTORS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [label, pk_hex, msg_hex, sig_hex, verdict] = fields[..] else {
            panic!("malformed ECDSA fixture line: {line}");
        };

        let pk = hex::decode(pk_hex).unwrap();
        let msg = hex::decode(msg_hex).unwrap();
        let sig = hex::decode(sig_hex).unwrap();
        let actual = verify_ecdsa(&pk, &msg, &sig);

        match verdict {
            "true" => assert_eq!(actual, Ok(true), "ECDSA case {label}"),
            "false" => assert_eq!(actual, Ok(false), "ECDSA case {label}"),
            "error" => assert!(
                actual.is_err(),
                "ECDSA case {label} expected Err, got {actual:?}"
            ),
            other => panic!("unknown verdict {other} in ECDSA case {label}"),
        }

        checked += 1;
    }

    assert_eq!(
        checked, 25,
        "unexpected number of ECDSA conformance vectors"
    );
}

#[test]
fn plutus_conformance_schnorr_vectors() {
    let mut checked = 0;

    for line in PLUTUS_SCHNORR_VECTORS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [label, pk_hex, msg_hex, sig_hex, verdict] = fields[..] else {
            panic!("malformed Schnorr fixture line: {line}");
        };

        let pk = hex::decode(pk_hex).unwrap();
        let msg = match msg_hex {
            "-" => Vec::new(),
            h => hex::decode(h).unwrap(),
        };
        let sig = hex::decode(sig_hex).unwrap();
        let actual = verify_schnorr(&pk, &msg, &sig);

        match verdict {
            "true" => assert_eq!(actual, Ok(true), "Schnorr case {label}"),
            "false" => assert_eq!(actual, Ok(false), "Schnorr case {label}"),
            "error" => assert!(
                actual.is_err(),
                "Schnorr case {label} expected Err, got {actual:?}"
            ),
            other => panic!("unknown verdict {other} in Schnorr case {label}"),
        }

        checked += 1;
    }

    assert_eq!(
        checked, 23,
        "unexpected number of Schnorr conformance vectors"
    );
}

#[test]
fn ecdsa_boundary_and_error_kinds() {
    // Valid key and signature from Plutus conformance test-vector-01.
    let pk =
        hex::decode("032e433589dce61863199171f4d1e3fa946a5832621fcd29559940a0950f96fb6f").unwrap();
    let msg = sha2_256(b"");
    let sig = hex::decode(
        "4941155e2303988a1be97a021fbaf9fe6064d05ea694bc5e89328f297154e5c6\
         3a2f3e7b5f509294a4c2e22feb697a16b792fabfebe9d0f38403b1c929836b5a",
    )
    .unwrap();

    assert_eq!(verify_ecdsa(&pk, &msg, &sig), Ok(true));

    // Also verify sha3_256 works seamlessly with test-vector-05.
    let sig_sha3 = hex::decode(
        "5958fe71b4498446de57d0416ab8c41155fc16d46844fbc3fc9898bfca6badf9\
         777d01c5b74b002678bfe904e941c096b5faf613a37b4d518e0ca750abcfa020",
    )
    .unwrap();
    assert_eq!(verify_ecdsa(&pk, &sha3_256(b""), &sig_sha3), Ok(true));

    // 65-byte uncompressed public key must be rejected even if on the curve.
    let mut uncompressed = vec![0x04];
    uncompressed.extend_from_slice(&[
        0x79, 0xbe, 0x66, 0x7e, 0xf9, 0xdc, 0xbb, 0xac, 0x55, 0xa0, 0x62, 0x95, 0xce, 0x87, 0x0b,
        0x07, 0x02, 0x9b, 0xfc, 0xdb, 0x2d, 0xce, 0x28, 0xd9, 0x59, 0xf2, 0x81, 0x5b, 0x16, 0xf8,
        0x17, 0x98,
    ]);
    uncompressed.extend_from_slice(&[
        0x48, 0x3a, 0xda, 0x77, 0x26, 0xa3, 0xc4, 0x65, 0x5d, 0xa4, 0xfb, 0xfc, 0x0e, 0x11, 0x08,
        0xa8, 0xfd, 0x17, 0xb4, 0x48, 0xa6, 0x85, 0x54, 0x19, 0x9c, 0x47, 0xd0, 0x8f, 0xfb, 0x10,
        0xd4, 0xb8,
    ]);
    assert_eq!(
        verify_ecdsa(&uncompressed, &msg, &sig),
        Err(Error::InvalidPublicKey)
    );

    // Wrong message hash length -> InvalidMessageHash.
    assert_eq!(
        verify_ecdsa(&pk, &msg[..31], &sig),
        Err(Error::InvalidMessageHash)
    );
    assert_eq!(
        verify_ecdsa(&pk, &[0u8; 33], &sig),
        Err(Error::InvalidMessageHash)
    );

    // Wrong signature length -> InvalidSignature.
    assert_eq!(
        verify_ecdsa(&pk, &msg, &sig[..63]),
        Err(Error::InvalidSignature)
    );

    // r = n - 1 and s = n - 1 are in range [0, n - 1], so Ok(false), not Err.
    let n_minus_1 =
        hex::decode("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140").unwrap();
    let mut r_max_sig = sig.clone();
    r_max_sig[..32].copy_from_slice(&n_minus_1);
    assert_eq!(verify_ecdsa(&pk, &msg, &r_max_sig), Ok(false));

    let mut s_max_sig = sig.clone();
    s_max_sig[32..].copy_from_slice(&n_minus_1);
    assert_eq!(verify_ecdsa(&pk, &msg, &s_max_sig), Ok(false));

    // r = 0 or s = 0 parse as valid compact signatures and fail verification with Ok(false).
    let mut zero_r = sig.clone();
    zero_r[..32].fill(0);
    assert_eq!(verify_ecdsa(&pk, &msg, &zero_r), Ok(false));

    let mut zero_s = sig.clone();
    zero_s[32..].fill(0);
    assert_eq!(verify_ecdsa(&pk, &msg, &zero_s), Ok(false));

    // r = n or s = n fail compact parsing with InvalidSignature.
    let n =
        hex::decode("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141").unwrap();
    let mut r_overflow = sig.clone();
    r_overflow[..32].copy_from_slice(&n);
    assert_eq!(
        verify_ecdsa(&pk, &msg, &r_overflow),
        Err(Error::InvalidSignature)
    );

    let mut s_overflow = sig.clone();
    s_overflow[32..].copy_from_slice(&n);
    assert_eq!(
        verify_ecdsa(&pk, &msg, &s_overflow),
        Err(Error::InvalidSignature)
    );
}

#[test]
fn schnorr_error_kinds() {
    let pk =
        hex::decode("f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9").unwrap();
    let sig = hex::decode(
        "e907831f80848d1069a5371b402410364bdf1c5f8307b0084c55f1ce2dca8215\
         25f66a4a85ea8b71e482a74f382d2ce5ebeee8fdb2172f477df4900d310536c0",
    )
    .unwrap();

    assert_eq!(
        verify_schnorr(&pk[..31], b"", &sig),
        Err(Error::InvalidPublicKey)
    );
    assert_eq!(
        verify_schnorr(&pk, b"", &sig[..63]),
        Err(Error::InvalidSignature)
    );
    assert_eq!(
        verify_schnorr(&pk, b"", &[0u8; 65]),
        Err(Error::InvalidSignature)
    );
}
