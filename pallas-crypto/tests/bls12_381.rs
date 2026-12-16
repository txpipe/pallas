#![cfg(feature = "bls12-381")]

use pallas_crypto::bls12_381::{
    Error, G1, G2, MAX_DST_LEN, MlResult, SCALAR_PERIOD, final_verify, miller_loop,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct VectorSuite {
    cases: Vec<VectorCase>,
}

#[derive(Deserialize)]
struct VectorCase {
    name: String,
    expr: Expr,
    expected: Expected,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Expr {
    Bytes {
        hex: String,
    },
    G1Uncompress {
        hex: String,
    },
    G2Uncompress {
        hex: String,
    },
    G1Compress {
        arg: Box<Expr>,
    },
    G2Compress {
        arg: Box<Expr>,
    },
    G1Add {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    G2Add {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    G1Neg {
        arg: Box<Expr>,
    },
    G2Neg {
        arg: Box<Expr>,
    },
    G1Equal {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    G2Equal {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    G1ScalarMul {
        scalar: String,
        point: Box<Expr>,
    },
    G2ScalarMul {
        scalar: String,
        point: Box<Expr>,
    },
    G1HashToGroup {
        msg: String,
        dst: String,
    },
    G2HashToGroup {
        msg: String,
        dst: String,
    },
    G1MultiScalarMul {
        scalars: Vec<String>,
        points: Vec<Expr>,
    },
    G2MultiScalarMul {
        scalars: Vec<String>,
        points: Vec<Expr>,
    },
    MillerLoop {
        g1: Box<Expr>,
        g2: Box<Expr>,
    },
    MulMlResult {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    FinalVerify {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    BytesEq {
        a: Box<Expr>,
        b: Box<Expr>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Expected {
    Bool { value: bool },
    Bytes { hex: String },
    Err,
}

enum Value {
    Bool(bool),
    Bytes(Vec<u8>),
    G1(Box<G1>),
    G2(Box<G2>),
    Ml(Box<MlResult>),
}

impl Value {
    fn into_g1(self) -> G1 {
        match self {
            Self::G1(p) => *p,
            _ => panic!("expected G1 value"),
        }
    }

    fn into_g2(self) -> G2 {
        match self {
            Self::G2(p) => *p,
            _ => panic!("expected G2 value"),
        }
    }

    fn into_ml(self) -> MlResult {
        match self {
            Self::Ml(m) => *m,
            _ => panic!("expected MlResult value"),
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(b) => b,
            _ => panic!("expected Bytes value"),
        }
    }
}

fn eval(expr: &Expr) -> Result<Value, Error> {
    match expr {
        Expr::Bytes { hex: h } => Ok(Value::Bytes(hex::decode(h).unwrap())),
        Expr::G1Uncompress { hex: h } => Ok(Value::G1(Box::new(G1::uncompress(
            &hex::decode(h).unwrap(),
        )?))),
        Expr::G2Uncompress { hex: h } => Ok(Value::G2(Box::new(G2::uncompress(
            &hex::decode(h).unwrap(),
        )?))),
        Expr::G1Compress { arg } => Ok(Value::Bytes(eval(arg)?.into_g1().compress().to_vec())),
        Expr::G2Compress { arg } => Ok(Value::Bytes(eval(arg)?.into_g2().compress().to_vec())),
        Expr::G1Add { a, b } => Ok(Value::G1(Box::new(
            eval(a)?.into_g1().add(&eval(b)?.into_g1()),
        ))),
        Expr::G2Add { a, b } => Ok(Value::G2(Box::new(
            eval(a)?.into_g2().add(&eval(b)?.into_g2()),
        ))),
        Expr::G1Neg { arg } => Ok(Value::G1(Box::new(eval(arg)?.into_g1().neg()))),
        Expr::G2Neg { arg } => Ok(Value::G2(Box::new(eval(arg)?.into_g2().neg()))),
        Expr::G1Equal { a, b } => Ok(Value::Bool(eval(a)?.into_g1().equal(&eval(b)?.into_g1()))),
        Expr::G2Equal { a, b } => Ok(Value::Bool(eval(a)?.into_g2().equal(&eval(b)?.into_g2()))),
        Expr::G1ScalarMul { scalar, point } => {
            let s = hex::decode(scalar).unwrap();
            Ok(Value::G1(Box::new(eval(point)?.into_g1().scalar_mul(&s))))
        }
        Expr::G2ScalarMul { scalar, point } => {
            let s = hex::decode(scalar).unwrap();
            Ok(Value::G2(Box::new(eval(point)?.into_g2().scalar_mul(&s))))
        }
        Expr::G1HashToGroup { msg, dst } => Ok(Value::G1(Box::new(G1::hash_to_group(
            &hex::decode(msg).unwrap(),
            &hex::decode(dst).unwrap(),
        )?))),
        Expr::G2HashToGroup { msg, dst } => Ok(Value::G2(Box::new(G2::hash_to_group(
            &hex::decode(msg).unwrap(),
            &hex::decode(dst).unwrap(),
        )?))),
        Expr::G1MultiScalarMul { scalars, points } => {
            let ss: Vec<Vec<u8>> = scalars.iter().map(|s| hex::decode(s).unwrap()).collect();
            let ps: Result<Vec<G1>, Error> =
                points.iter().map(|p| Ok(eval(p)?.into_g1())).collect();
            Ok(Value::G1(Box::new(G1::multi_scalar_mul(&ss, &ps?))))
        }
        Expr::G2MultiScalarMul { scalars, points } => {
            let ss: Vec<Vec<u8>> = scalars.iter().map(|s| hex::decode(s).unwrap()).collect();
            let ps: Result<Vec<G2>, Error> =
                points.iter().map(|p| Ok(eval(p)?.into_g2())).collect();
            Ok(Value::G2(Box::new(G2::multi_scalar_mul(&ss, &ps?))))
        }
        Expr::MillerLoop { g1, g2 } => Ok(Value::Ml(Box::new(miller_loop(
            &eval(g1)?.into_g1(),
            &eval(g2)?.into_g2(),
        )))),
        Expr::MulMlResult { a, b } => Ok(Value::Ml(Box::new(
            eval(a)?.into_ml().mul(&eval(b)?.into_ml()),
        ))),
        Expr::FinalVerify { a, b } => Ok(Value::Bool(final_verify(
            &eval(a)?.into_ml(),
            &eval(b)?.into_ml(),
        ))),
        Expr::BytesEq { a, b } => Ok(Value::Bool(eval(a)?.into_bytes() == eval(b)?.into_bytes())),
    }
}

#[test]
fn plutus_conformance_vectors() {
    let suite: VectorSuite =
        serde_json::from_str(include_str!("data/bls12_381_vectors.json")).unwrap();
    assert!(!suite.cases.is_empty());

    for case in &suite.cases {
        let got = eval(&case.expr);
        match (&case.expected, got) {
            (Expected::Err, Err(_)) => {}
            (Expected::Err, Ok(_)) => panic!("case {} expected error, got Ok", case.name),
            (Expected::Bool { value }, Ok(Value::Bool(actual))) => {
                assert_eq!(actual, *value, "case {} bool mismatch", case.name);
            }
            (Expected::Bytes { hex: expected_hex }, Ok(Value::Bytes(actual))) => {
                assert_eq!(
                    hex::encode(actual),
                    *expected_hex,
                    "case {} bytes mismatch",
                    case.name
                );
            }
            (_, Err(e)) => panic!("case {} unexpected error: {e}", case.name),
            _ => panic!("case {} unexpected value kind", case.name),
        }
    }
}

#[test]
fn generators_zeros_and_scalar_period() {
    let g1_zero = G1::zero();
    let mut expected_g1_zero = [0u8; G1::COMPRESSED_SIZE];
    expected_g1_zero[0] = 0xc0;
    assert_eq!(g1_zero.compress(), expected_g1_zero);
    assert_eq!(G1::uncompress(&expected_g1_zero).unwrap(), g1_zero);

    let g2_zero = G2::zero();
    let mut expected_g2_zero = [0u8; G2::COMPRESSED_SIZE];
    expected_g2_zero[0] = 0xc0;
    assert_eq!(g2_zero.compress(), expected_g2_zero);
    assert_eq!(G2::uncompress(&expected_g2_zero).unwrap(), g2_zero);

    let expected_g1_gen = hex::decode(
        "97f1d3a73197d7942695638c4fa9ac0fc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb",
    )
    .unwrap();
    assert_eq!(
        G1::generator().compress().as_slice(),
        expected_g1_gen.as_slice()
    );

    let expected_g2_gen = hex::decode(
        "93e02b6052719f607dacd3a088274f65596bd0d09920b61ab5da61bbdc7f5049334cf11213945d57e5ac7d055d042b7e024aa2b2f08f0a91260805272dc51051c6e47ad4fa403b02b4510b647ae3d1770bac0326a805bbefd48056c8c121bdb8",
    )
    .unwrap();
    assert_eq!(
        G2::generator().compress().as_slice(),
        expected_g2_gen.as_slice()
    );

    // Multiplying generators by SCALAR_PERIOD yields the identity element.
    assert_eq!(G1::generator().scalar_mul(&SCALAR_PERIOD), g1_zero);
    assert_eq!(G2::generator().scalar_mul(&SCALAR_PERIOD), g2_zero);

    // Multiplying zero by any scalar stays zero; empty scalar yields zero.
    assert_eq!(g1_zero.scalar_mul(&[42]), g1_zero);
    assert_eq!(g2_zero.scalar_mul(&[42]), g2_zero);
    assert_eq!(G1::generator().scalar_mul(&[]), g1_zero);
    assert_eq!(G2::generator().scalar_mul(&[]), g2_zero);
}

#[test]
fn uncompress_and_dst_error_variants() {
    assert_eq!(
        G1::uncompress(&[0u8; 47]),
        Err(Error::InvalidLength {
            expected: 48,
            actual: 47
        })
    );
    assert_eq!(
        G2::uncompress(&[0u8; 97]),
        Err(Error::InvalidLength {
            expected: 96,
            actual: 97
        })
    );

    // Compression bit unset.
    let mut bad_flag = [0u8; 48];
    bad_flag[0] = 0x40;
    assert_eq!(G1::uncompress(&bad_flag), Err(Error::InvalidEncoding));

    // Infinity bit set with non-zero trailing byte.
    let mut bad_inf = [0u8; 48];
    bad_inf[0] = 0xc0;
    bad_inf[47] = 1;
    assert_eq!(G1::uncompress(&bad_inf), Err(Error::InvalidEncoding));

    // Non-canonical x >= q (all 0xff under compressed flag).
    assert_eq!(G1::uncompress(&[0x9f; 48]), Err(Error::InvalidEncoding));

    // G2 non-canonical c0 with top bits set in byte 48.
    let mut g2_bad_c0 = G2::generator().compress();
    g2_bad_c0[48] |= 0x80;
    assert_eq!(G2::uncompress(&g2_bad_c0), Err(Error::InvalidEncoding));

    // Point (0, +/-2) is on E1 but outside prime-order subgroup G1.
    let mut torsion_g1 = [0u8; 48];
    torsion_g1[0] = 0x80;
    assert_eq!(G1::uncompress(&torsion_g1), Err(Error::NotInSubgroup));

    // Off-curve point from cardano-crypto-tests.
    let off_curve_g1 = hex::decode(
        "864cc4f64b12ca99ecdd1962572e6add609d9c619aab678b3fc298bc2f0f81feb4f0d3ebad7e850a8bcb52ca467e19bb",
    )
    .unwrap();
    assert_eq!(G1::uncompress(&off_curve_g1), Err(Error::NotOnCurve));

    // On-curve, out-of-subgroup point from cardano-crypto-tests.
    let out_of_group_g1 = hex::decode(
        "9483141c933166b61990a706aca07f467d22bc34c6552f5bba91cb1fc21db51d03dfff6523a5e1b4285d54c47660e39e",
    )
    .unwrap();
    assert_eq!(G1::uncompress(&out_of_group_g1), Err(Error::NotInSubgroup));

    // DST length boundary: 255 allowed, 256 rejected.
    let ok_dst = [0x42u8; MAX_DST_LEN];
    let bad_dst = [0x42u8; MAX_DST_LEN + 1];
    assert!(G1::hash_to_group(b"", &ok_dst).is_ok());
    assert!(G2::hash_to_group(b"", &ok_dst).is_ok());
    assert_eq!(
        G1::hash_to_group(b"msg", &bad_dst),
        Err(Error::DstTooLong {
            max: MAX_DST_LEN,
            actual: MAX_DST_LEN + 1
        })
    );
    assert_eq!(
        G2::hash_to_group(b"msg", &bad_dst),
        Err(Error::DstTooLong {
            max: MAX_DST_LEN,
            actual: MAX_DST_LEN + 1
        })
    );
}

#[test]
fn large_multi_scalar_mul_matches_naive() {
    // Exercise both small and >= 32 point Pippenger paths, including zeros and
    // infinity points mixed in.
    const N: usize = 40;
    let g1 = G1::generator();
    let g2 = G2::generator();

    let mut scalars: Vec<[u8; 32]> = Vec::with_capacity(N);
    let mut g1_points = Vec::with_capacity(N);
    let mut g2_points = Vec::with_capacity(N);

    for i in 0..N {
        let mut s = [0u8; 32];
        if i % 7 != 0 {
            let val = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            s[24..32].copy_from_slice(&val.to_be_bytes());
        }
        scalars.push(s);

        if i % 11 == 0 {
            g1_points.push(G1::zero());
            g2_points.push(G2::zero());
        } else {
            let k = [(i as u8) + 1];
            g1_points.push(g1.scalar_mul(&k));
            g2_points.push(g2.scalar_mul(&k));
        }
    }

    let mut expected_g1 = G1::zero();
    let mut expected_g2 = G2::zero();
    for i in 0..N {
        expected_g1 = expected_g1.add(&g1_points[i].scalar_mul(&scalars[i]));
        expected_g2 = expected_g2.add(&g2_points[i].scalar_mul(&scalars[i]));
    }

    assert_eq!(G1::multi_scalar_mul(&scalars, &g1_points), expected_g1);
    assert_eq!(G2::multi_scalar_mul(&scalars, &g2_points), expected_g2);
}

#[test]
fn pairing_identity_and_traits() {
    let g1 = G1::generator();
    let g2 = G2::generator();

    // Pairing with zero on either side produces the GT identity.
    let ml_zero_left = miller_loop(&G1::zero(), &g2);
    let ml_zero_right = miller_loop(&g1, &G2::zero());
    let ml_zero_both = miller_loop(&G1::zero(), &G2::zero());
    assert!(final_verify(&ml_zero_left, &ml_zero_right));
    assert!(final_verify(&ml_zero_left, &ml_zero_both));

    // e(G1, G2) * e(-G1, G2) == 1.
    let pos = miller_loop(&g1, &g2);
    let neg = miller_loop(&g1.neg(), &g2);
    assert!(final_verify(&pos.mul(&neg), &ml_zero_both));
    assert!(!final_verify(&pos, &ml_zero_both));

    // Clone, PartialEq, Debug on all three types.
    let doubled = g1.add(&g1);
    let roundtrip = G1::uncompress(&doubled.compress()).unwrap();
    assert_eq!(doubled.clone(), roundtrip);
    assert!(format!("{doubled:?}").starts_with("G1(0x"));
    assert!(format!("{g2:?}").starts_with("G2(0x"));
    assert_eq!(pos.clone(), pos);
    assert_eq!(format!("{pos:?}"), "MlResult(<opaque>)");
}
