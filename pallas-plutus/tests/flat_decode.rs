mod common;

use std::sync::Arc;

use dashu_int::{IBig, UBig};
use pallas_codec::MAX_DECODE_DEPTH;
use pallas_codec::flat::en::Encoder;
use pallas_codec::minicbor;
use pallas_plutus::uplc::flat::{
    DecodeError, MAX_CONSTR_FIELDS, MAX_TYPE_HEADER_SIZE, ScopeCheckMode, check_scope,
    decode_program, decode_program_unrestricted, decode_script,
};
use pallas_plutus::uplc::{
    Constant, DefaultFunction, Language, Program, ProtocolVersion, Term, Type,
};

use common::{ExpectedResult, load_conformance_cases};

const PV9: ProtocolVersion = ProtocolVersion::new(9, 0);
const PV10: ProtocolVersion = ProtocolVersion::new(10, 0);
const PV11: ProtocolVersion = ProtocolVersion::new(11, 0);

fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn 2 MiB test thread")
        .join()
        .expect("2 MiB stack test panicked");
}

/// Minimal flat bit-writer helper for building test fixtures.
struct FlatWriter(Encoder);

impl FlatWriter {
    fn new() -> Self {
        Self(Encoder::new())
    }

    fn version(&mut self, major: u32, minor: u32, patch: u32) -> &mut Self {
        self.nat_u64(u64::from(major));
        self.nat_u64(u64::from(minor));
        self.nat_u64(u64::from(patch));
        self
    }

    fn bits(&mut self, width: i64, value: u8) -> &mut Self {
        self.0.bits(width, value);
        self
    }

    fn bit(&mut self, value: bool) -> &mut Self {
        self.0.bool(value);
        self
    }

    fn nat_u64(&mut self, mut n: u64) -> &mut Self {
        loop {
            let mut byte = (n & 0x7f) as u8;
            n >>= 7;
            if n != 0 {
                byte |= 0x80;
            }
            self.0.bits(8, byte);
            if n == 0 {
                break;
            }
        }
        self
    }

    fn nat_ubig(&mut self, value: &UBig) -> &mut Self {
        let bytes = value.to_le_bytes();
        if bytes.is_empty() {
            self.0.bits(8, 0);
            return self;
        }
        let mut acc: u16 = 0;
        let mut bits: u32 = 0;
        let mut groups = Vec::new();
        for b in bytes {
            acc |= u16::from(b) << bits;
            bits += 8;
            while bits >= 7 {
                groups.push((acc & 0x7f) as u8);
                acc >>= 7;
                bits -= 7;
            }
        }
        if acc != 0 {
            groups.push(acc as u8);
        }
        while groups.len() > 1 && *groups.last().unwrap() == 0 {
            groups.pop();
        }
        for (idx, &g) in groups.iter().enumerate() {
            let mut byte = g;
            if idx + 1 < groups.len() {
                byte |= 0x80;
            }
            self.0.bits(8, byte);
        }
        self
    }

    fn integer(&mut self, n: &IBig) -> &mut Self {
        let encoded = if n >= &IBig::ZERO {
            let mag = n.clone().into_parts().1;
            mag << 1
        } else {
            let mag = (-n).into_parts().1;
            (mag << 1) - 1u8
        };
        self.nat_ubig(&encoded)
    }

    fn bytes(&mut self, data: &[u8]) -> &mut Self {
        self.0.bytes(data).expect("encode bytes");
        self
    }

    fn type_tags(&mut self, tags: &[u8]) -> &mut Self {
        for &tag in tags {
            self.bit(true);
            self.bits(4, tag);
        }
        self.bit(false)
    }

    fn finish(mut self) -> Vec<u8> {
        self.0
            .encode(pallas_codec::flat::filler::Filler::FillerEnd)
            .expect("encode filler");
        self.0.buffer
    }
}

fn wrap_cbor_bytes(flat: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = minicbor::Encoder::new(&mut out);
    enc.bytes(flat).expect("encode CBOR byte string");
    out
}

fn simple_error_program(version: (u32, u32, u32)) -> Vec<u8> {
    let mut w = FlatWriter::new();
    w.version(version.0, version.1, version.2).bits(4, 6);
    w.finish()
}

fn builtin_program(fun: DefaultFunction) -> Vec<u8> {
    let mut w = FlatWriter::new();
    w.version(1, 0, 0).bits(4, 7).bits(7, fun.tag());
    w.finish()
}

#[test]
fn conformance_archive_decodes_all_valid_and_rejects_parse_errors() {
    let cases = load_conformance_cases();
    assert!(
        cases.len() >= 900,
        "expected full conformance suite, got {} cases",
        cases.len()
    );

    let mut parse_errors = 0usize;
    let mut eval_failures = 0usize;
    let mut program_outputs = 0usize;

    for case in &cases {
        assert!(
            case.expected_budget.is_some(),
            "case {} is missing .budget.expected",
            case.name
        );

        let decoded = decode_program_unrestricted(&case.input_flat)
            .and_then(|prog| check_scope(&prog.term, ScopeCheckMode::Full).map(|()| prog));

        match &case.expected {
            ExpectedResult::ParseError => {
                parse_errors += 1;
                assert!(
                    decoded.is_err(),
                    "case {} expected parse/decode error, but decoded: {:?}",
                    case.name,
                    decoded.unwrap()
                );
            }
            ExpectedResult::EvaluationFailure => {
                eval_failures += 1;
                decoded.unwrap_or_else(|err| {
                    panic!(
                        "case {} (evaluation failure) failed to decode: {err}",
                        case.name
                    )
                });
            }
            ExpectedResult::ProgramFlat(expected_flat) => {
                program_outputs += 1;
                decoded.unwrap_or_else(|err| {
                    panic!("case {} input failed to decode: {err}", case.name)
                });
                decode_program_unrestricted(expected_flat)
                    .and_then(|prog| check_scope(&prog.term, ScopeCheckMode::Full).map(|()| prog))
                    .unwrap_or_else(|err| {
                        panic!("case {} expected output failed to decode: {err}", case.name)
                    });
            }
        }
    }

    assert!(parse_errors > 0, "expected parse error cases in archive");
    assert!(eval_failures > 0, "expected evaluation failure cases");
    assert!(program_outputs > 0, "expected succeeding program cases");
}

#[test]
fn spec_worked_example_index_bytestring() {
    // From `flat-serialisation.tex` Figure `fig:index-bytestring-example`:
    // (program 5.0.2 [[(builtin indexByteString) (con bytestring #1a5f783625ee8c)] (con integer 54321)])
    let flat: &[u8] = &[
        0x05, 0x00, 0x02, 0x33, 0x71, 0xc9, 0x11, 0x07, 0x1a, 0x5f, 0x78, 0x36, 0x25, 0xee, 0x8c,
        0x00, 0x48, 0x38, 0xb4, 0x01, 0x81,
    ];
    let program = decode_program_unrestricted(flat).expect("decode spec example");
    assert_eq!(
        program,
        Program {
            version: (5, 0, 2),
            term: Term::Apply {
                function: Arc::new(Term::Apply {
                    function: Arc::new(Term::Builtin(DefaultFunction::IndexByteString)),
                    argument: Arc::new(Term::Constant(Arc::new(Constant::ByteString(vec![
                        0x1a, 0x5f, 0x78, 0x36, 0x25, 0xee, 0x8c,
                    ])))),
                }),
                argument: Arc::new(Term::Constant(Arc::new(Constant::Integer(IBig::from(
                    54321
                ))))),
            },
        }
    );
}

#[test]
fn cbor_envelope_rejects_indefinite_bytes_and_handles_trailing_bytes() {
    let flat = simple_error_program((1, 0, 0));
    let definite = wrap_cbor_bytes(&flat);

    // Definite-length CBOR byte string decodes in all languages and Conway PVs.
    for lang in [Language::V1, Language::V2, Language::V3] {
        for pv in [PV9, PV10, PV11] {
            let prog = decode_script(&definite, lang, pv).expect("definite CBOR script");
            assert_eq!(prog.version, (1, 0, 0));
            assert_eq!(prog.term, Term::Error);
        }
    }

    // Indefinite-length CBOR byte string: 0x5f <definite chunk> 0xff.
    let mut indef = vec![0x5f];
    indef.extend_from_slice(&definite);
    indef.push(0xff);
    for lang in [Language::V1, Language::V2, Language::V3] {
        assert_eq!(
            decode_script(&indef, lang, PV11),
            Err(DecodeError::IndefiniteByteString)
        );
    }

    // Non-bytestring CBOR or empty input fails envelope check.
    assert!(matches!(
        decode_script(&[], Language::V3, PV11),
        Err(DecodeError::InvalidCborEnvelope(_))
    ));
    assert!(matches!(
        decode_script(&[0x01], Language::V3, PV11),
        Err(DecodeError::InvalidCborEnvelope(_))
    ));

    // Trailing CBOR bytes: allowed for V1 and V2, rejected for V3.
    let mut with_trailing = definite.clone();
    with_trailing.extend_from_slice(b"extra");
    for pv in [PV9, PV10, PV11] {
        assert!(decode_script(&with_trailing, Language::V1, pv).is_ok());
        assert!(decode_script(&with_trailing, Language::V2, pv).is_ok());
        assert_eq!(
            decode_script(&with_trailing, Language::V3, pv),
            Err(DecodeError::TrailingCborBytes { remaining: 5 })
        );
    }

    // Trailing bytes inside the flat payload are rejected in all languages.
    let mut flat_with_trailing = flat.clone();
    flat_with_trailing.push(0x00);
    let cbor_flat_trailing = wrap_cbor_bytes(&flat_with_trailing);
    for lang in [Language::V1, Language::V2, Language::V3] {
        assert_eq!(
            decode_program(&flat_with_trailing, lang, PV11),
            Err(DecodeError::TrailingFlatData)
        );
        assert_eq!(
            decode_script(&cbor_flat_trailing, lang, PV11),
            Err(DecodeError::TrailingFlatData)
        );
    }
}

#[test]
fn unsupported_protocol_versions_return_error() {
    let flat = simple_error_program((1, 0, 0));
    let cbor = wrap_cbor_bytes(&flat);

    for major in [0, 5, 7, 8, 12, 13, 99] {
        let pv = ProtocolVersion::new(major, 0);
        for lang in [Language::V1, Language::V2, Language::V3] {
            assert_eq!(
                decode_program(&flat, lang, pv),
                Err(DecodeError::UnsupportedProtocol(pv))
            );
            assert_eq!(
                decode_script(&cbor, lang, pv),
                Err(DecodeError::UnsupportedProtocol(pv))
            );
        }
    }

    // Non-zero minor versions within Conway majors 9..=11 are accepted.
    for major in [9, 10, 11] {
        assert!(decode_program(&flat, Language::V3, ProtocolVersion::new(major, 2)).is_ok());
    }
}

#[test]
fn program_version_and_term_form_availability() {
    let v100 = simple_error_program((1, 0, 0));
    let v110 = simple_error_program((1, 1, 0));
    let v120 = simple_error_program((1, 2, 0));

    for lang in [Language::V1, Language::V2, Language::V3] {
        for pv in [PV9, PV10, PV11] {
            assert!(decode_program(&v100, lang, pv).is_ok());
            assert_eq!(
                decode_program(&v120, lang, pv),
                Err(DecodeError::UnsupportedProgramVersion {
                    version: (1, 2, 0),
                    language: lang,
                    protocol: pv,
                })
            );

            let v110_expected = matches!(lang, Language::V3) || pv.major >= 11;
            let res = decode_program(&v110, lang, pv);
            if v110_expected {
                assert!(res.is_ok(), "1.1.0 should be allowed in {lang:?} @ {pv}");
            } else {
                assert_eq!(
                    res,
                    Err(DecodeError::UnsupportedProgramVersion {
                        version: (1, 1, 0),
                        language: lang,
                        protocol: pv,
                    })
                );
            }
        }
    }

    // `constr` and `case` require program version >= 1.1.0.
    let mut constr_100 = FlatWriter::new();
    constr_100.version(1, 0, 0).bits(4, 8).nat_u64(0).bit(false);
    assert_eq!(
        decode_program(&constr_100.finish(), Language::V3, PV11),
        Err(DecodeError::UnsupportedTermForm {
            form: "constr",
            version: (1, 0, 0),
        })
    );

    let mut case_100 = FlatWriter::new();
    case_100.version(1, 0, 0).bits(4, 9).bits(4, 6).bit(false);
    assert_eq!(
        decode_program(&case_100.finish(), Language::V3, PV11),
        Err(DecodeError::UnsupportedTermForm {
            form: "case",
            version: (1, 0, 0),
        })
    );

    // `constr` tag boundary: u64::MAX succeeds, 2^64 fails.
    let mut constr_max_tag = FlatWriter::new();
    constr_max_tag
        .version(1, 1, 0)
        .bits(4, 8)
        .nat_u64(u64::MAX)
        .bit(false);
    let decoded = decode_program(&constr_max_tag.finish(), Language::V3, PV11).unwrap();
    assert_eq!(
        decoded.term,
        Term::Constr {
            tag: u64::MAX,
            fields: vec![],
        }
    );

    let mut constr_overflow_tag = FlatWriter::new();
    let tag_2_64 = UBig::ONE << 64;
    constr_overflow_tag
        .version(1, 1, 0)
        .bits(4, 8)
        .nat_ubig(&tag_2_64)
        .bit(false);
    assert_eq!(
        decode_program(&constr_overflow_tag.finish(), Language::V3, PV11),
        Err(DecodeError::IntegerOverflow {
            context: "constr tag",
        })
    );

    // `constr` field count limit (`MAX_CONSTR_FIELDS = 1024`).
    let build_constr_fields = |count: usize| {
        let mut w = FlatWriter::new();
        w.version(1, 1, 0).bits(4, 8).nat_u64(0);
        for _ in 0..count {
            w.bit(true).bits(4, 6);
        }
        w.bit(false);
        w.finish()
    };
    assert!(decode_program(&build_constr_fields(MAX_CONSTR_FIELDS), Language::V3, PV11).is_ok());
    assert_eq!(
        decode_program(
            &build_constr_fields(MAX_CONSTR_FIELDS + 1),
            Language::V3,
            PV11
        ),
        Err(DecodeError::TooManyConstrFields {
            count: MAX_CONSTR_FIELDS + 1,
            max: MAX_CONSTR_FIELDS,
        })
    );

    // Unknown term tags 10..=15.
    for tag in 10..=15 {
        let mut w = FlatWriter::new();
        w.version(1, 1, 0).bits(4, tag);
        assert_eq!(
            decode_program(&w.finish(), Language::V3, PV11),
            Err(DecodeError::UnknownTermTag(tag))
        );
    }
}

#[test]
fn builtin_availability_matrix_matches_versions_table() {
    let expected_available = |fun: DefaultFunction, lang: Language, pv: ProtocolVersion| -> bool {
        let tag = fun.tag();
        match (lang, pv.major) {
            (Language::V1, 9 | 10) => tag <= 50,
            (Language::V1, 11) => tag <= 100,
            (Language::V2, 9) => tag <= 53,
            (Language::V2, 10) => tag <= 53 || tag == 73 || tag == 74,
            (Language::V2, 11) => tag <= 100,
            (Language::V3, 9) => tag <= 74,
            (Language::V3, 10) => tag <= 86,
            (Language::V3, 11) => tag <= 100,
            _ => false,
        }
    };

    for &fun in DefaultFunction::ALL {
        let flat = builtin_program(fun);
        for lang in [Language::V1, Language::V2, Language::V3] {
            for pv in [PV9, PV10, PV11] {
                let res = decode_program(&flat, lang, pv);
                if expected_available(fun, lang, pv) {
                    assert_eq!(
                        res,
                        Ok(Program {
                            version: (1, 0, 0),
                            term: Term::Builtin(fun),
                        }),
                        "{fun} should be available in {lang:?} @ {pv}"
                    );
                } else {
                    assert_eq!(
                        res,
                        Err(DecodeError::UnavailableBuiltin {
                            builtin: fun,
                            language: lang,
                            protocol: pv,
                        }),
                        "{fun} should be rejected in {lang:?} @ {pv}"
                    );
                }
            }
        }
    }

    // Unknown builtin tags 106..=127.
    for tag in 106..=127 {
        let mut w = FlatWriter::new();
        w.version(1, 0, 0).bits(4, 7).bits(7, tag);
        assert_eq!(
            decode_program(&w.finish(), Language::V3, PV11),
            Err(DecodeError::UnknownBuiltinTag(tag))
        );
    }
}

#[test]
fn constant_type_availability_bls_and_header_size() {
    // Empty `array integer` constant: [7, 12, 0] + bit(false).
    let mut empty_array = FlatWriter::new();
    empty_array
        .version(1, 0, 0)
        .bits(4, 4)
        .type_tags(&[7, 12, 0])
        .bit(false);
    let empty_array = empty_array.finish();

    // Empty `value` constant: [13] + bit(false).
    let mut empty_value = FlatWriter::new();
    empty_value
        .version(1, 0, 0)
        .bits(4, 4)
        .type_tags(&[13])
        .bit(false);
    let empty_value = empty_value.finish();

    for lang in [Language::V1, Language::V2, Language::V3] {
        for pv in [PV9, PV10] {
            assert_eq!(
                decode_program(&empty_array, lang, pv),
                Err(DecodeError::UnavailableConstantType {
                    ty: Type::Array(Arc::new(Type::Integer)),
                    language: lang,
                    protocol: pv,
                })
            );
            assert_eq!(
                decode_program(&empty_value, lang, pv),
                Err(DecodeError::UnavailableConstantType {
                    ty: Type::Value,
                    language: lang,
                    protocol: pv,
                })
            );
        }
        assert!(decode_program(&empty_array, lang, PV11).is_ok());
        assert!(decode_program(&empty_value, lang, PV11).is_ok());
    }

    // Empty list of BLS12-381 G1/G2/MlResult:
    // allowed in V3@PV9..=11 and V1/V2@PV11, rejected in V1/V2@PV9..=10.
    for (bls_tag, bls_ty) in [
        (9u8, Type::Bls12_381G1Element),
        (10u8, Type::Bls12_381G2Element),
        (11u8, Type::Bls12_381MlResult),
    ] {
        let mut empty_bls_list = FlatWriter::new();
        empty_bls_list
            .version(1, 0, 0)
            .bits(4, 4)
            .type_tags(&[7, 5, bls_tag])
            .bit(false);
        let empty_bls_list = empty_bls_list.finish();

        for lang in [Language::V1, Language::V2, Language::V3] {
            for pv in [PV9, PV10, PV11] {
                let allowed = matches!(lang, Language::V3) || pv.major >= 11;
                let res = decode_program(&empty_bls_list, lang, pv);
                if allowed {
                    assert_eq!(
                        res,
                        Ok(Program {
                            version: (1, 0, 0),
                            term: Term::Constant(Arc::new(Constant::List(
                                Arc::new(bls_ty.clone()),
                                vec![]
                            ))),
                        })
                    );
                } else {
                    assert_eq!(
                        res,
                        Err(DecodeError::UnavailableConstantType {
                            ty: bls_ty.clone(),
                            language: lang,
                            protocol: pv,
                        })
                    );
                }
            }
        }

        // Bare BLS constant and non-empty list of BLS are always unserialisable.
        let mut bare_bls = FlatWriter::new();
        bare_bls.version(1, 0, 0).bits(4, 4).type_tags(&[bls_tag]);
        assert_eq!(
            decode_program(&bare_bls.finish(), Language::V3, PV11),
            Err(DecodeError::UnserialisableConstantType(bls_ty.clone()))
        );

        let mut nonempty_bls_list = FlatWriter::new();
        nonempty_bls_list
            .version(1, 0, 0)
            .bits(4, 4)
            .type_tags(&[7, 5, bls_tag])
            .bit(true);
        assert_eq!(
            decode_program(&nonempty_bls_list.finish(), Language::V3, PV11),
            Err(DecodeError::UnserialisableConstantType(bls_ty.clone()))
        );
    }

    // Type header size limit (`MAX_TYPE_HEADER_SIZE = 32`):
    // 10 nested `pair` headers = 30 tags `[7, 7, 6, ...]`? Better:
    // 14 nested `list` (`28` tags) + `pair unit unit` (5 tags) = 33 tags;
    // 15 nested `list` (`30` tags) + `unit` (`1` tag) = 31 tags;
    // 14 nested `list` (`28` tags) + `list` (`2`) -> 31; or 10 pairs (`30`?)
    // Exact 32 tags: [7, 7, 6, 3] * 10 = 40 -> Instead: `pair` adds 4 tags per nesting
    // (`[7, 7, 6, unit]` = 4 tags). 7 `pair` wrappers (28) + 1 `list` (2) + `unit` (1) = 31.
    // Let's build exact 32 tags: `[7, 7, 6]` (3) + `unit` (1) + 14 * `[7, 5]` (28) -> wait:
    // `pair (list^14 unit) unit`: [7, 7, 6] (3) + 14*[7, 5] (28) + 3 (1) + 3 (1) = 33 tags!
    // `pair (list^13 unit) unit`: 3 + 26 + 1 + 1 = 31 tags!
    // Exact 32 tags: `list (pair (list^13 unit) unit)` = 2 + 31 = 33; wait: every valid
    // type has odd number of tags! Proof: atom=1, Apply(f,a)=len(f)+len(a)+1 => 1+1+1=3 (odd),
    // odd+odd+1=odd! So max valid <= 32 is 31 tags, and smallest invalid > 32 is 33 tags!
    let mut tags_31 = Vec::new();
    for _ in 0..15 {
        tags_31.extend_from_slice(&[7, 5]);
    }
    tags_31.push(3); // 15*2 + 1 = 31 tags
    assert_eq!(tags_31.len(), 31);
    let mut w31 = FlatWriter::new();
    w31.version(1, 0, 0)
        .bits(4, 4)
        .type_tags(&tags_31)
        .bit(false);
    assert!(decode_program(&w31.finish(), Language::V3, PV11).is_ok());

    let mut tags_33 = Vec::new();
    for _ in 0..16 {
        tags_33.extend_from_slice(&[7, 5]);
    }
    tags_33.push(3); // 16*2 + 1 = 33 tags > 32
    assert_eq!(tags_33.len(), 33);
    let mut w33 = FlatWriter::new();
    w33.version(1, 0, 0)
        .bits(4, 4)
        .type_tags(&tags_33)
        .bit(false);
    assert_eq!(
        decode_program(&w33.finish(), Language::V3, PV11),
        Err(DecodeError::TypeHeaderTooLarge {
            size: 33,
            max: MAX_TYPE_HEADER_SIZE,
        })
    );

    // Invalid type tag sequences.
    for bad_tags in [
        &[][..],
        &[5],
        &[6],
        &[12],
        &[7, 6, 0],
        &[7, 0, 1],
        &[7, 5, 5],
        &[0, 1],
        &[14],
        &[15],
    ] {
        let mut w = FlatWriter::new();
        w.version(1, 0, 0).bits(4, 4).type_tags(bad_tags);
        assert_eq!(
            decode_program(&w.finish(), Language::V3, PV11),
            Err(DecodeError::InvalidTypeTags(bad_tags.to_vec()))
        );
    }
}

#[test]
fn value_constant_validates_cip153_invariants() {
    type TokenEntry<'a> = (&'a [u8], IBig);
    type CurrencyEntry<'a> = (&'a [u8], &'a [TokenEntry<'a>]);

    let encode_value_prog = |entries: &[CurrencyEntry<'_>]| -> Vec<u8> {
        let mut w = FlatWriter::new();
        w.version(1, 0, 0).bits(4, 4).type_tags(&[13]);
        for (currency, tokens) in entries {
            w.bit(true).bytes(currency);
            for (token, qty) in *tokens {
                w.bit(true).bytes(token).integer(qty);
            }
            w.bit(false);
        }
        w.bit(false);
        w.finish()
    };

    // Valid value with i128::MIN and i128::MAX.
    let valid = encode_value_prog(&[
        (b"", &[(b"", IBig::from(i128::MIN))]),
        (
            b"policy",
            &[(b"a", IBig::from(-1i128)), (b"b", IBig::from(i128::MAX))],
        ),
    ]);
    let prog = decode_program(&valid, Language::V3, PV11).expect("valid value");
    match &prog.term {
        Term::Constant(c) => match c.as_ref() {
            Constant::Value(v) => {
                assert_eq!(v.as_map().len(), 2);
                assert_eq!(v.as_map()[&b"".to_vec()][&b"".to_vec()], i128::MIN);
                assert_eq!(v.as_map()[&b"policy".to_vec()][&b"b".to_vec()], i128::MAX);
            }
            other => panic!("expected Value constant, got {other:?}"),
        },
        other => panic!("expected Constant term, got {other:?}"),
    }

    // Currency > 32 bytes.
    let long_key = [0xaa; 33];
    let bad_currency = encode_value_prog(&[(&long_key, &[(b"t", IBig::from(1))])]);
    assert!(matches!(
        decode_program(&bad_currency, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Token > 32 bytes.
    let bad_token = encode_value_prog(&[(b"c", &[(&long_key, IBig::from(1))])]);
    assert!(matches!(
        decode_program(&bad_token, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Non-ascending currencies (duplicate and descending).
    let dup_currency = encode_value_prog(&[
        (b"a", &[(b"t", IBig::from(1))]),
        (b"a", &[(b"t", IBig::from(2))]),
    ]);
    assert!(matches!(
        decode_program(&dup_currency, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));
    let desc_currency = encode_value_prog(&[
        (b"b", &[(b"t", IBig::from(1))]),
        (b"a", &[(b"t", IBig::from(2))]),
    ]);
    assert!(matches!(
        decode_program(&desc_currency, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Non-ascending tokens.
    let desc_token = encode_value_prog(&[(b"a", &[(b"z", IBig::from(1)), (b"a", IBig::from(2))])]);
    assert!(matches!(
        decode_program(&desc_token, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Empty inner map.
    let empty_inner = encode_value_prog(&[(b"a", &[])]);
    assert!(matches!(
        decode_program(&empty_inner, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Zero quantity.
    let zero_qty = encode_value_prog(&[(b"a", &[(b"t", IBig::ZERO)])]);
    assert!(matches!(
        decode_program(&zero_qty, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));

    // Out-of-bounds quantities: i128::MAX + 1 and i128::MIN - 1.
    let too_large = encode_value_prog(&[(b"a", &[(b"t", IBig::from(i128::MAX) + 1)])]);
    assert!(matches!(
        decode_program(&too_large, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));
    let too_small = encode_value_prog(&[(b"a", &[(b"t", IBig::from(i128::MIN) - 1)])]);
    assert!(matches!(
        decode_program(&too_small, Language::V3, PV11),
        Err(DecodeError::InvalidValue(_))
    ));
}

#[test]
fn invalid_utf8_string_constant_is_rejected() {
    let mut w = FlatWriter::new();
    w.version(1, 0, 0)
        .bits(4, 4)
        .type_tags(&[2])
        .bytes(&[0xff, 0xfe]);
    assert!(matches!(
        decode_program(&w.finish(), Language::V3, PV11),
        Err(DecodeError::InvalidUtf8(_))
    ));
}

#[test]
fn data_constant_respects_plutus_data_depth_cap_on_2mib_stack() {
    run_on_2mib_stack(|| {
        let nested_data_cbor = |depth: usize| -> Vec<u8> {
            let mut cbor = Vec::with_capacity(depth + 1);
            cbor.resize(depth, 0x81); // definite 1-element CBOR array
            cbor.push(0x00); // integer 0 leaf
            cbor
        };
        let encode_data_prog = |cbor: &[u8]| -> Vec<u8> {
            let mut w = FlatWriter::new();
            w.version(1, 0, 0).bits(4, 4).type_tags(&[8]).bytes(cbor);
            w.finish()
        };

        let at_limit = encode_data_prog(&nested_data_cbor(MAX_DECODE_DEPTH - 1));
        let prog = decode_program(&at_limit, Language::V3, PV11).expect("data below depth cap");
        drop(prog);

        let over_limit = encode_data_prog(&nested_data_cbor(MAX_DECODE_DEPTH));
        assert_eq!(
            decode_program(&over_limit, Language::V3, PV11),
            Err(DecodeError::TooDeep)
        );

        let bad_cbor = encode_data_prog(&[0xff]);
        assert!(matches!(
            decode_program(&bad_cbor, Language::V3, PV11),
            Err(DecodeError::InvalidPlutusData(_))
        ));
    });
}

#[test]
fn deep_terms_and_constants_decode_iteratively_on_2mib_stack() {
    run_on_2mib_stack(|| {
        const DEPTH: usize = 100_000;

        // 100,000-deep Lambda chain ending in Var(1), plus scope check.
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEPTH {
            w.bits(4, 2); // lambda
        }
        w.bits(4, 0).nat_u64(1); // var 1
        let prog = decode_program(&w.finish(), Language::V3, PV11).expect("deep lambda");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("deep lambda in scope");
        drop(prog);

        // 100,000-deep Apply chain.
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEPTH {
            w.bits(4, 3); // apply
        }
        for _ in 0..=DEPTH {
            w.bits(4, 6); // error leaves
        }
        let prog = decode_program(&w.finish(), Language::V3, PV11).expect("deep apply");
        drop(prog);

        // 100,000-deep Delay / Force alternating chain.
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for i in 0..DEPTH {
            w.bits(4, if i % 2 == 0 { 1 } else { 5 });
        }
        w.bits(4, 6);
        let prog = decode_program(&w.finish(), Language::V3, PV11).expect("deep delay/force");
        drop(prog);

        // 100,000-deep Constr chain (single-field constrs).
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEPTH {
            w.bits(4, 8).nat_u64(0).bit(true);
        }
        w.bits(4, 6);
        for _ in 0..DEPTH {
            w.bit(false);
        }
        let prog = decode_program(&w.finish(), Language::V3, PV11).expect("deep constr");
        drop(prog);

        // 100,000-deep Case chain (scrutinee nested).
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEPTH {
            w.bits(4, 9);
        }
        w.bits(4, 6);
        for _ in 0..DEPTH {
            w.bit(false);
        }
        let prog = decode_program(&w.finish(), Language::V3, PV11).expect("deep case");
        drop(prog);

        // 20,000-deep nested List constant (unrestricted).
        const CONST_DEPTH: usize = 20_000;
        let mut w = FlatWriter::new();
        w.version(1, 0, 0).bits(4, 4);
        for _ in 0..CONST_DEPTH {
            w.bit(true).bits(4, 7).bit(true).bits(4, 5);
        }
        w.bit(true).bits(4, 3).bit(false); // leaf unit
        for _ in 0..CONST_DEPTH {
            w.bit(true); // 1-element list
        }
        for _ in 0..CONST_DEPTH {
            w.bit(false); // end of each list
        }
        let prog = decode_program_unrestricted(&w.finish()).expect("deep list constant");
        drop(prog);
    });
}

#[test]
fn scope_check_modes_handle_constr_and_case() {
    let constr_free = Term::Constr {
        tag: 0,
        fields: vec![Arc::new(Term::Var(1))],
    };
    assert_eq!(
        check_scope(&constr_free, ScopeCheckMode::Full),
        Err(DecodeError::FreeVariable { index: 1, depth: 0 })
    );
    assert_eq!(
        check_scope(&constr_free, ScopeCheckMode::NoCaseConstr),
        Ok(())
    );

    let case_free = Term::Case {
        scrutinee: Arc::new(Term::Var(0)),
        branches: vec![Arc::new(Term::Var(2))],
    };
    assert_eq!(
        check_scope(&case_free, ScopeCheckMode::Full),
        Err(DecodeError::FreeVariable { index: 0, depth: 0 })
    );
    assert_eq!(
        check_scope(&case_free, ScopeCheckMode::NoCaseConstr),
        Ok(())
    );
}
