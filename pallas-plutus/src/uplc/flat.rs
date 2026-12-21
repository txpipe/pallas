//! Flat deserialisation for Untyped Plutus Core programs and CBOR-wrapped
//! on-chain Plutus scripts.
//!
//! Implements the flat binary grammar from `flat-serialisation.tex`, the
//! ledger script envelope rules from `PlutusLedgerApi.Common.SerialisedScript`,
//! and the Conway-era availability tables from
//! `PlutusLedgerApi.Common.Versions` (Plutus tag `1.73.0.0`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use dashu_int::ops::BitTest;
use dashu_int::{IBig, UBig};
use pallas_codec::flat::de::{Decoder, Error as FlatError};
use pallas_codec::minicbor::{self, data::Type as CborType};
use pallas_primitives::PlutusData;

use super::{
    Constant, ConstantArray, ConstantList, Data, DefaultFunction, Language, Program,
    ProtocolVersion, Term, Type, Value,
};

/// Maximum number of 4-bit tags in a constant's type header accepted by ledger
/// script decoding (`PlutusLedgerApi.Common.Versions.maxHeaderSize`).
pub const MAX_TYPE_HEADER_SIZE: usize = 32;

/// Maximum number of fields in a `constr` term accepted by ledger script
/// decoding (`PlutusLedgerApi.Common.Versions.maxConstrFields`).
pub const MAX_CONSTR_FIELDS: usize = 1024;

/// Controls whether [`check_scope`] inspects `constr` and `case` subterms
/// (`UntypedPlutusCore.Check.Scope.ScopeCheckMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeCheckMode {
    /// Checks every term form, including `constr` and `case`.
    Full,
    /// Skips `constr` and `case` subterms (pre-Dijkstra / Conway ledger mode).
    NoCaseConstr,
}

/// Errors returned when decoding a flat-encoded UPLC program or CBOR-wrapped
/// on-chain Plutus script.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The protocol major version is outside the supported Conway range (`9`, `10`, `11`).
    #[error("unsupported protocol version: {0}")]
    UnsupportedProtocol(ProtocolVersion),

    /// The outer CBOR script envelope is malformed or not a byte string.
    #[error("invalid script CBOR envelope: {0}")]
    InvalidCborEnvelope(String),

    /// The outer CBOR script envelope used an indefinite-length byte string.
    #[error("indefinite-length CBOR byte string is not allowed for Plutus scripts")]
    IndefiniteByteString,

    /// Trailing bytes followed the CBOR script byte string (rejected for V3).
    #[error("trailing bytes after CBOR script: {remaining} byte(s)")]
    TrailingCborBytes {
        /// Number of unconsumed bytes after the CBOR byte string.
        remaining: usize,
    },

    /// Low-level flat bit-stream decoding failed.
    #[error("flat decoding error: {0}")]
    Flat(String),

    /// Trailing bits or bytes remained after the program's final filler.
    #[error("trailing flat data after program filler")]
    TrailingFlatData,

    /// A program version component did not fit in `u32`.
    #[error("program version component overflows u32")]
    VersionOverflow,

    /// The program's UPLC version is not available for `(language, protocol)`.
    #[error(
        "Plutus Core version {}.{}.{} is not available in {language:?} at protocol version {protocol}",
        version.0,
        version.1,
        version.2
    )]
    UnsupportedProgramVersion {
        /// Decoded UPLC version `(major, minor, patch)`.
        version: (u32, u32, u32),
        /// Target Plutus ledger language.
        language: Language,
        /// Target Cardano protocol version.
        protocol: ProtocolVersion,
    },

    /// A 4-bit term tag is not one of the defined UPLC term tags (`0..=9`).
    #[error("unknown term tag: {0}")]
    UnknownTermTag(u8),

    /// A term form (`constr` or `case`) is not allowed in the program's UPLC version.
    #[error(
        "term form `{form}` requires Plutus Core version 1.1.0 or later, got {}.{}.{}",
        version.0,
        version.1,
        version.2
    )]
    UnsupportedTermForm {
        /// Name of the rejected term form (`"constr"` or `"case"`).
        form: &'static str,
        /// Program's UPLC version.
        version: (u32, u32, u32),
    },

    /// A `constr` term has more fields than `MAX_CONSTR_FIELDS`.
    #[error("constr has {count} fields, exceeding maximum {max}")]
    TooManyConstrFields {
        /// Number of fields encountered before failing.
        count: usize,
        /// Maximum permitted field count.
        max: usize,
    },

    /// A `constr` tag or de Bruijn index overflowed its fixed integer width.
    #[error("{context} overflows 64-bit unsigned integer")]
    IntegerOverflow {
        /// Field whose unsigned integer overflowed.
        context: &'static str,
    },

    /// A 7-bit built-in function tag is not a known [`DefaultFunction`].
    #[error("unknown built-in function tag: {0}")]
    UnknownBuiltinTag(u8),

    /// A built-in function is not available for `(language, protocol)`.
    #[error(
        "built-in function `{builtin}` is not available in {language:?} at protocol version {protocol}"
    )]
    UnavailableBuiltin {
        /// The unavailable built-in function.
        builtin: DefaultFunction,
        /// Target Plutus ledger language.
        language: Language,
        /// Target Cardano protocol version.
        protocol: ProtocolVersion,
    },

    /// A constant's 4-bit type tag list is empty, ill-kinded, unknown, or has extra tags.
    #[error("invalid constant type tags: {0:?}")]
    InvalidTypeTags(Vec<u8>),

    /// A constant's type header has more tags than `MAX_TYPE_HEADER_SIZE`.
    #[error("constant type header size {size} exceeds maximum {max}")]
    TypeHeaderTooLarge {
        /// Number of 4-bit tags in the header.
        size: usize,
        /// Maximum permitted header size.
        max: usize,
    },

    /// A constant value of a BLS12-381 type has no flat serialisation format.
    #[error("constant of type `{0:?}` cannot be deserialised from flat")]
    UnserialisableConstantType(Type),

    /// A `data` constant's CBOR payload failed to decode as [`PlutusData`].
    #[error("invalid CBOR in Plutus Data constant: {0}")]
    InvalidPlutusData(String),

    /// A `value` constant violated CIP-153 canonical or range invariants.
    #[error("invalid value constant: {0}")]
    InvalidValue(&'static str),

    /// A `string` constant contained invalid UTF-8 bytes.
    #[error("invalid UTF-8 in string constant: {0}")]
    InvalidUtf8(String),

    /// A term failed de Bruijn scope checking (free variable or index 0).
    #[error("free variable with de Bruijn index {index} at binder depth {depth}")]
    FreeVariable {
        /// Out-of-scope de Bruijn index (`0` or `> depth`).
        index: usize,
        /// Number of enclosing lambda binders.
        depth: usize,
    },

    /// Nesting exceeded an explicit decode depth limit.
    #[error("nesting exceeds decode depth limit")]
    TooDeep,
}

impl From<FlatError> for DecodeError {
    fn from(err: FlatError) -> Self {
        Self::Flat(err.to_string())
    }
}

#[derive(Clone, Copy)]
struct LedgerPolicy {
    language: Language,
    protocol: ProtocolVersion,
}

/// Decodes an on-chain CBOR-wrapped Plutus script under the rules of
/// `PlutusLedgerApi.Common.SerialisedScript` for Conway protocol majors
/// `9`, `10`, and `11`.
///
/// Expects a definite-length CBOR byte string holding a flat-encoded UPLC
/// program. Indefinite-length byte strings are rejected. Trailing bytes after
/// the CBOR byte string are allowed for Plutus V1 and V2 and rejected for V3.
pub fn decode_script(
    cbor: &[u8],
    language: Language,
    protocol: ProtocolVersion,
) -> Result<Program, DecodeError> {
    ensure_conway(protocol)?;

    let mut decoder = minicbor::Decoder::new(cbor);
    match decoder.datatype() {
        Ok(CborType::Bytes) => {}
        Ok(CborType::BytesIndef) => return Err(DecodeError::IndefiniteByteString),
        Ok(other) => {
            return Err(DecodeError::InvalidCborEnvelope(format!(
                "expected definite-length byte string, got {other:?}"
            )));
        }
        Err(err) => return Err(DecodeError::InvalidCborEnvelope(err.to_string())),
    }

    let flat = decoder
        .bytes()
        .map_err(|err| DecodeError::InvalidCborEnvelope(err.to_string()))?;
    let program = decode_program(flat, language, protocol)?;

    let remaining = cbor.len().saturating_sub(decoder.position());
    if remaining > 0 && matches!(language, Language::V3) {
        return Err(DecodeError::TrailingCborBytes { remaining });
    }

    Ok(program)
}

/// Decodes a flat-encoded UPLC program under the Conway availability and ledger
/// rules for `(language, protocol)` (protocol majors `9`, `10`, and `11`).
pub fn decode_program(
    flat: &[u8],
    language: Language,
    protocol: ProtocolVersion,
) -> Result<Program, DecodeError> {
    ensure_conway(protocol)?;
    decode_program_inner(flat, Some(LedgerPolicy { language, protocol }))
}

/// Decodes a flat-encoded UPLC program without ledger language or protocol
/// version availability restrictions (matching `UnrestrictedProgram` in
/// `UntypedPlutusCore.Core.Instance.Flat`).
pub fn decode_program_unrestricted(flat: &[u8]) -> Result<Program, DecodeError> {
    decode_program_inner(flat, None)
}

/// Checks iteratively that `term` is closed under de Bruijn indexing: every
/// [`Term::Var`] index must satisfy `1 <= index <= enclosing_lambdas`.
pub fn check_scope(term: &Term, mode: ScopeCheckMode) -> Result<(), DecodeError> {
    let mut pending = vec![(0usize, term)];
    while let Some((depth, current)) = pending.pop() {
        match current {
            Term::Var(index) => {
                if *index == 0 || *index > depth {
                    return Err(DecodeError::FreeVariable {
                        index: *index,
                        depth,
                    });
                }
            }
            Term::Lambda(body) => {
                let next_depth = depth.checked_add(1).ok_or(DecodeError::TooDeep)?;
                pending.push((next_depth, body));
            }
            Term::Delay(inner) | Term::Force(inner) => pending.push((depth, inner)),
            Term::Apply { function, argument } => {
                pending.push((depth, argument));
                pending.push((depth, function));
            }
            Term::Constr { fields, .. } => {
                if mode == ScopeCheckMode::Full {
                    for field in fields.iter().rev() {
                        pending.push((depth, field));
                    }
                }
            }
            Term::Case {
                scrutinee,
                branches,
            } => {
                if mode == ScopeCheckMode::Full {
                    for branch in branches.iter().rev() {
                        pending.push((depth, branch));
                    }
                    pending.push((depth, scrutinee));
                }
            }
            Term::Constant(_) | Term::Error | Term::Builtin(_) => {}
        }
    }
    Ok(())
}

fn ensure_conway(protocol: ProtocolVersion) -> Result<(), DecodeError> {
    if matches!(protocol.major, 9..=11) {
        Ok(())
    } else {
        Err(DecodeError::UnsupportedProtocol(protocol))
    }
}

fn is_program_version_available(
    version: (u32, u32, u32),
    language: Language,
    protocol: ProtocolVersion,
) -> bool {
    match version {
        (1, 0, 0) => true,
        (1, 1, 0) => match language {
            Language::V1 | Language::V2 => protocol.major >= 11,
            Language::V3 => true,
        },
        _ => false,
    }
}

fn is_builtin_available(
    fun: DefaultFunction,
    language: Language,
    protocol: ProtocolVersion,
) -> bool {
    let tag = fun.tag();
    match (language, protocol.major) {
        (Language::V1, 9 | 10) => tag <= 50,
        (Language::V1, 11) => tag <= 100,
        (Language::V2, 9) => tag <= 53,
        (Language::V2, 10) => tag <= 53 || (73..=74).contains(&tag),
        (Language::V2, 11) => tag <= 100,
        (Language::V3, 9) => tag <= 74,
        (Language::V3, 10) => tag <= 86,
        (Language::V3, 11) => tag <= 100,
        _ => false,
    }
}

fn decode_program_inner(flat: &[u8], policy: Option<LedgerPolicy>) -> Result<Program, DecodeError> {
    let mut d = Decoder::new(flat);
    let version = (
        decode_version_component(&mut d)?,
        decode_version_component(&mut d)?,
        decode_version_component(&mut d)?,
    );

    if let Some(policy) = policy
        && !is_program_version_available(version, policy.language, policy.protocol)
    {
        return Err(DecodeError::UnsupportedProgramVersion {
            version,
            language: policy.language,
            protocol: policy.protocol,
        });
    }

    let term = decode_term(&mut d, version, policy)?;
    d.filler()?;
    if !d.is_exhausted() {
        return Err(DecodeError::TrailingFlatData);
    }

    Ok(Program { version, term })
}

fn decode_version_component(d: &mut Decoder<'_>) -> Result<u32, DecodeError> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    for _ in 0..5 {
        let byte = d.bits8(8)?;
        val |= u64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return u32::try_from(val).map_err(|_| DecodeError::VersionOverflow);
        }
    }
    let mut bytes = Vec::with_capacity(8);
    let mut acc: u16 = (val >> 32) as u16;
    let mut bits: u32 = shift - 32;
    bytes.extend_from_slice(&(val as u32).to_le_bytes());
    loop {
        let byte = d.bits8(8)?;
        acc |= u16::from(byte & 0x7f) << bits;
        bits += 7;
        if bits >= 8 {
            bytes.push(acc as u8);
            acc >>= 8;
            bits -= 8;
        }
        if byte & 0x80 == 0 {
            break;
        }
    }
    if acc != 0 {
        bytes.push(acc as u8);
    }
    let value = UBig::from_le_bytes(&bytes);
    u32::try_from(&value).map_err(|_| DecodeError::VersionOverflow)
}

fn decode_word64(d: &mut Decoder<'_>, context: &'static str) -> Result<u64, DecodeError> {
    d.word64().map_err(|err| match err {
        FlatError::Message(_) => DecodeError::IntegerOverflow { context },
        other => other.into(),
    })
}

fn decode_integer(d: &mut Decoder<'_>) -> Result<IBig, DecodeError> {
    let mut val: u128 = 0;
    let mut shift: u32 = 0;
    for _ in 0..18 {
        let byte = d.bits8(8)?;
        val |= u128::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            let half = (val >> 1) as i128;
            return Ok(if val & 1 != 0 {
                IBig::from(-(half + 1))
            } else {
                IBig::from(half)
            });
        }
    }
    // Pack the 126 accumulated bits (15 full bytes + 6 leftover bits) and continue.
    let mut bytes = Vec::with_capacity(24);
    bytes.extend_from_slice(&val.to_le_bytes()[..15]);
    let mut acc: u16 = ((val >> 120) & 0x3f) as u16;
    let mut bits: u32 = 6;
    loop {
        let byte = d.bits8(8)?;
        acc |= u16::from(byte & 0x7f) << bits;
        bits += 7;
        if bits >= 8 {
            bytes.push(acc as u8);
            acc >>= 8;
            bits -= 8;
        }
        if byte & 0x80 == 0 {
            break;
        }
    }
    if acc != 0 {
        bytes.push(acc as u8);
    }
    let unsigned = UBig::from_le_bytes(&bytes);
    let is_odd = unsigned.bit(0);
    let half = unsigned >> 1;
    if is_odd {
        Ok(-IBig::from(half + 1u8))
    } else {
        Ok(IBig::from(half))
    }
}

enum TermFrame {
    Delay,
    Lambda,
    Force,
    ApplyFn,
    ApplyArg(Arc<Term>),
    Constr {
        tag: u64,
        fields: Vec<Arc<Term>>,
    },
    CaseScrutinee,
    CaseBranches {
        scrutinee: Arc<Term>,
        branches: Vec<Arc<Term>>,
    },
}

fn decode_term(
    d: &mut Decoder<'_>,
    version: (u32, u32, u32),
    policy: Option<LedgerPolicy>,
) -> Result<Term, DecodeError> {
    let mut frames: Vec<TermFrame> = Vec::with_capacity(64);
    let max_constr_fields = policy.map(|_| MAX_CONSTR_FIELDS);

    loop {
        let tag = d.bits8(4)?;
        let mut term = match tag {
            0 => {
                let index_u64 = decode_word64(d, "de Bruijn index")?;
                let index =
                    usize::try_from(index_u64).map_err(|_| DecodeError::IntegerOverflow {
                        context: "de Bruijn index",
                    })?;
                Term::Var(index)
            }
            1 => {
                frames.push(TermFrame::Delay);
                continue;
            }
            2 => {
                frames.push(TermFrame::Lambda);
                continue;
            }
            3 => {
                frames.push(TermFrame::ApplyFn);
                continue;
            }
            4 => {
                let ty = decode_type(d, policy.is_some())?;
                let constant = decode_constant(d, &ty)?;
                Term::Constant(Arc::new(constant))
            }
            5 => {
                frames.push(TermFrame::Force);
                continue;
            }
            6 => Term::Error,
            7 => {
                let builtin_tag = d.bits8(7)?;
                let builtin = DefaultFunction::try_from(builtin_tag)
                    .map_err(|_| DecodeError::UnknownBuiltinTag(builtin_tag))?;
                if let Some(policy) = policy
                    && !is_builtin_available(builtin, policy.language, policy.protocol)
                {
                    return Err(DecodeError::UnavailableBuiltin {
                        builtin,
                        language: policy.language,
                        protocol: policy.protocol,
                    });
                }
                Term::Builtin(builtin)
            }
            8 => {
                if version < (1, 1, 0) {
                    return Err(DecodeError::UnsupportedTermForm {
                        form: "constr",
                        version,
                    });
                }
                let constr_tag = decode_word64(d, "constr tag")?;
                if d.bit()? {
                    frames.push(TermFrame::Constr {
                        tag: constr_tag,
                        fields: Vec::new(),
                    });
                    continue;
                }
                Term::Constr {
                    tag: constr_tag,
                    fields: Vec::new(),
                }
            }
            9 => {
                if version < (1, 1, 0) {
                    return Err(DecodeError::UnsupportedTermForm {
                        form: "case",
                        version,
                    });
                }
                frames.push(TermFrame::CaseScrutinee);
                continue;
            }
            other => return Err(DecodeError::UnknownTermTag(other)),
        };

        loop {
            match frames.pop() {
                None => return Ok(term),
                Some(TermFrame::Delay) => term = Term::Delay(Arc::new(term)),
                Some(TermFrame::Lambda) => term = Term::Lambda(Arc::new(term)),
                Some(TermFrame::Force) => term = Term::Force(Arc::new(term)),
                Some(TermFrame::ApplyFn) => {
                    frames.push(TermFrame::ApplyArg(Arc::new(term)));
                    break;
                }
                Some(TermFrame::ApplyArg(function)) => {
                    term = Term::Apply {
                        function,
                        argument: Arc::new(term),
                    };
                }
                Some(TermFrame::Constr {
                    tag: constr_tag,
                    mut fields,
                }) => {
                    fields.push(Arc::new(term));
                    if let Some(max) = max_constr_fields
                        && fields.len() > max
                    {
                        return Err(DecodeError::TooManyConstrFields {
                            count: fields.len(),
                            max,
                        });
                    }
                    if d.bit()? {
                        frames.push(TermFrame::Constr {
                            tag: constr_tag,
                            fields,
                        });
                        break;
                    }
                    term = Term::Constr {
                        tag: constr_tag,
                        fields,
                    };
                }
                Some(TermFrame::CaseScrutinee) => {
                    let scrutinee = Arc::new(term);
                    if d.bit()? {
                        frames.push(TermFrame::CaseBranches {
                            scrutinee,
                            branches: Vec::new(),
                        });
                        break;
                    }
                    term = Term::Case {
                        scrutinee,
                        branches: Vec::new(),
                    };
                }
                Some(TermFrame::CaseBranches {
                    scrutinee,
                    mut branches,
                }) => {
                    branches.push(Arc::new(term));
                    if d.bit()? {
                        frames.push(TermFrame::CaseBranches {
                            scrutinee,
                            branches,
                        });
                        break;
                    }
                    term = Term::Case {
                        scrutinee,
                        branches,
                    };
                }
            }
        }
    }
}

enum KindedType {
    Star(Arc<Type>),
    ProtoList,
    ProtoArray,
    ProtoPair,
    PairPartial(Arc<Type>),
}

enum TypeFrame {
    NeedFn,
    NeedArg(KindedType),
}

fn apply_kinded(fun: KindedType, arg: KindedType) -> Option<KindedType> {
    match (fun, arg) {
        (KindedType::ProtoList, KindedType::Star(elem)) => {
            Some(KindedType::Star(Arc::new(Type::List(elem))))
        }
        (KindedType::ProtoArray, KindedType::Star(elem)) => {
            Some(KindedType::Star(Arc::new(Type::Array(elem))))
        }
        (KindedType::ProtoPair, KindedType::Star(fst)) => Some(KindedType::PairPartial(fst)),
        (KindedType::PairPartial(fst), KindedType::Star(snd)) => {
            Some(KindedType::Star(Arc::new(Type::Pair(fst, snd))))
        }
        _ => None,
    }
}

fn decode_type(d: &mut Decoder<'_>, enforce_limits: bool) -> Result<Arc<Type>, DecodeError> {
    let mut buf = [0u8; MAX_TYPE_HEADER_SIZE];
    let mut len = 0usize;
    let mut overflow: Option<Vec<u8>> = None;
    while d.bit()? {
        let tag = d.bits8(4)?;
        if let Some(vec) = &mut overflow {
            vec.push(tag);
        } else if len < MAX_TYPE_HEADER_SIZE {
            buf[len] = tag;
            len += 1;
        } else {
            let mut vec = Vec::with_capacity(MAX_TYPE_HEADER_SIZE + 8);
            vec.extend_from_slice(&buf);
            vec.push(tag);
            overflow = Some(vec);
        }
    }

    let tags: &[u8] = overflow.as_deref().unwrap_or(&buf[..len]);
    let ty = parse_type_tags(tags)?;

    if enforce_limits && tags.len() > MAX_TYPE_HEADER_SIZE {
        return Err(DecodeError::TypeHeaderTooLarge {
            size: tags.len(),
            max: MAX_TYPE_HEADER_SIZE,
        });
    }

    Ok(ty)
}

fn primitive_type_arc(tag: u8) -> Option<Arc<Type>> {
    match tag {
        0 => Some(Type::integer_arc()),
        1 => Some(Type::bytestring_arc()),
        2 => Some(Type::string_arc()),
        3 => Some(Type::unit_arc()),
        4 => Some(Type::bool_arc()),
        8 => Some(Type::data_arc()),
        9 => Some(Type::bls_g1_arc()),
        10 => Some(Type::bls_g2_arc()),
        11 => Some(Type::bls_ml_arc()),
        13 => Some(Type::value_arc()),
        _ => None,
    }
}

fn parse_type_tags(tags: &[u8]) -> Result<Arc<Type>, DecodeError> {
    if let [single] = tags
        && let Some(ty) = primitive_type_arc(*single)
    {
        return Ok(ty);
    }
    let invalid = || DecodeError::InvalidTypeTags(tags.to_vec());
    let mut frames: Vec<TypeFrame> = Vec::new();
    let mut idx = 0usize;

    let root = 'outer: loop {
        let Some(&tag) = tags.get(idx) else {
            return Err(invalid());
        };
        idx += 1;

        let mut value = match tag {
            5 => KindedType::ProtoList,
            6 => KindedType::ProtoPair,
            7 => {
                frames.push(TypeFrame::NeedFn);
                continue;
            }
            12 => KindedType::ProtoArray,
            other => match primitive_type_arc(other) {
                Some(ty) => KindedType::Star(ty),
                None => return Err(invalid()),
            },
        };

        loop {
            match frames.pop() {
                None => break 'outer value,
                Some(TypeFrame::NeedFn) => {
                    frames.push(TypeFrame::NeedArg(value));
                    break;
                }
                Some(TypeFrame::NeedArg(fun)) => {
                    value = apply_kinded(fun, value).ok_or_else(invalid)?;
                }
            }
        }
    };

    if idx != tags.len() {
        return Err(invalid());
    }

    match root {
        KindedType::Star(ty) => Ok(ty),
        _ => Err(invalid()),
    }
}

/// Maximum byte length of a definite byte string, indefinite byte string chunk,
/// or bignum payload inside a `data` constant (`data-cbor.tex` `dBlock`).
const MAX_PLUTUS_DATA_BYTES_LEN: u64 = 64;

fn unit_constant() -> Arc<Constant> {
    Constant::unit_arc()
}

/// Precomputes shared `Constant` values for every all-`unit` subtree of `root`
/// (`unit` and `pair` trees whose leaves are all `unit`), which consume zero
/// flat input bits.
fn collect_all_unit_subtrees(root: &Type) -> HashMap<*const Type, Arc<Constant>> {
    let mut results: HashMap<*const Type, Option<Arc<Constant>>> = HashMap::new();
    let mut stack: Vec<(&Type, bool)> = vec![(root, false)];

    while let Some((ty, expanded)) = stack.pop() {
        let key = ty as *const Type;
        if results.contains_key(&key) {
            continue;
        }
        if !expanded {
            match ty {
                Type::Unit => {
                    results.insert(key, Some(unit_constant()));
                }
                Type::Pair(fst, snd) => {
                    stack.push((ty, true));
                    stack.push((snd, false));
                    stack.push((fst, false));
                }
                Type::List(elem) | Type::Array(elem) => {
                    results.insert(key, None);
                    stack.push((elem, false));
                }
                Type::Integer
                | Type::ByteString
                | Type::String
                | Type::Bool
                | Type::Data
                | Type::Bls12_381G1Element
                | Type::Bls12_381G2Element
                | Type::Bls12_381MlResult
                | Type::Value => {
                    results.insert(key, None);
                }
            }
        } else if let Type::Pair(fst, snd) = ty {
            let fst_key = fst.as_ref() as *const Type;
            let snd_key = snd.as_ref() as *const Type;
            let pair = match (
                results.get(&fst_key).and_then(Option::as_ref),
                results.get(&snd_key).and_then(Option::as_ref),
            ) {
                (Some(f), Some(s)) => Some(Arc::new(Constant::Pair(Arc::clone(f), Arc::clone(s)))),
                _ => None,
            };
            results.insert(key, pair);
        }
    }

    results
        .into_iter()
        .filter_map(|(k, v)| v.map(|arc| (k, arc)))
        .collect()
}

enum DecodedConst {
    Owned(Constant),
    Shared(Arc<Constant>),
}

impl DecodedConst {
    fn into_constant(self) -> Constant {
        match self {
            Self::Owned(c) => c,
            Self::Shared(arc) => match arc.as_ref() {
                Constant::Unit => Constant::Unit,
                Constant::Pair(f, s) => Constant::Pair(Arc::clone(f), Arc::clone(s)),
                other => other.clone(),
            },
        }
    }

    fn into_arc(self) -> Arc<Constant> {
        match self {
            Self::Owned(Constant::Unit) => unit_constant(),
            Self::Owned(c) => Arc::new(c),
            Self::Shared(arc) => arc,
        }
    }
}

enum ConstFrame<'a> {
    List {
        elem_ty: &'a Arc<Type>,
        items: Vec<Arc<Constant>>,
    },
    Array {
        elem_ty: &'a Arc<Type>,
        items: Vec<Arc<Constant>>,
    },
    PairFst {
        snd_ty: &'a Arc<Type>,
    },
    PairSnd {
        fst: Arc<Constant>,
    },
}

fn decode_constant(d: &mut Decoder<'_>, root_ty: &Arc<Type>) -> Result<Constant, DecodeError> {
    let mut frames: Vec<ConstFrame<'_>> = Vec::new();
    let mut unit_cache: Option<HashMap<*const Type, Arc<Constant>>> = None;
    let mut cur_ty = root_ty;

    loop {
        let mut value = match cur_ty.as_ref() {
            Type::Integer => DecodedConst::Owned(Constant::Integer(decode_integer(d)?)),
            Type::ByteString => DecodedConst::Owned(Constant::ByteString(d.bytes()?)),
            Type::String => {
                let text = String::from_utf8(d.bytes()?)
                    .map_err(|err| DecodeError::InvalidUtf8(err.to_string()))?;
                DecodedConst::Owned(Constant::String(text))
            }
            Type::Unit => DecodedConst::Shared(unit_constant()),
            Type::Bool => DecodedConst::Shared(Constant::bool_arc(d.bit()?)),
            Type::Data => DecodedConst::Owned(decode_plutus_data(&d.bytes()?)?),
            Type::Value => DecodedConst::Owned(Constant::Value(decode_value(d)?)),
            Type::Bls12_381G1Element | Type::Bls12_381G2Element | Type::Bls12_381MlResult => {
                return Err(DecodeError::UnserialisableConstantType(
                    cur_ty.as_ref().clone(),
                ));
            }
            Type::List(elem_ty) | Type::Array(elem_ty) => {
                let is_array = matches!(cur_ty.as_ref(), Type::Array(_));
                if d.bit()? {
                    if unit_cache.is_none() {
                        unit_cache = Some(collect_all_unit_subtrees(root_ty));
                    }
                    frames.push(if is_array {
                        ConstFrame::Array {
                            elem_ty,
                            items: Vec::new(),
                        }
                    } else {
                        ConstFrame::List {
                            elem_ty,
                            items: Vec::new(),
                        }
                    });
                    cur_ty = elem_ty;
                    continue;
                }
                DecodedConst::Owned(if is_array {
                    Constant::Array(Arc::clone(elem_ty), ConstantArray::new())
                } else {
                    Constant::List(Arc::clone(elem_ty), ConstantList::new())
                })
            }
            Type::Pair(fst_ty, snd_ty) => {
                if let Some(shared) = unit_cache
                    .as_ref()
                    .and_then(|cache| cache.get(&(cur_ty.as_ref() as *const Type)))
                {
                    DecodedConst::Shared(Arc::clone(shared))
                } else {
                    frames.push(ConstFrame::PairFst { snd_ty });
                    cur_ty = fst_ty;
                    continue;
                }
            }
        };

        loop {
            match frames.pop() {
                None => return Ok(value.into_constant()),
                Some(ConstFrame::List { elem_ty, mut items }) => {
                    items.push(value.into_arc());
                    if d.bit()? {
                        frames.push(ConstFrame::List { elem_ty, items });
                        cur_ty = elem_ty;
                        break;
                    }
                    let items = items.into_iter().collect();
                    value = DecodedConst::Owned(Constant::List(Arc::clone(elem_ty), items));
                }
                Some(ConstFrame::Array { elem_ty, mut items }) => {
                    items.push(value.into_arc());
                    if d.bit()? {
                        frames.push(ConstFrame::Array { elem_ty, items });
                        cur_ty = elem_ty;
                        break;
                    }
                    value = DecodedConst::Owned(Constant::Array(
                        Arc::clone(elem_ty),
                        ConstantArray::from(items),
                    ));
                }
                Some(ConstFrame::PairFst { snd_ty }) => {
                    frames.push(ConstFrame::PairSnd {
                        fst: value.into_arc(),
                    });
                    cur_ty = snd_ty;
                    break;
                }
                Some(ConstFrame::PairSnd { fst }) => {
                    value = DecodedConst::Owned(Constant::Pair(fst, value.into_arc()));
                }
            }
        }
    }
}

fn decode_plutus_data(bytes: &[u8]) -> Result<Constant, DecodeError> {
    let mut decoder = minicbor::Decoder::new(bytes);
    let data = decoder.decode::<PlutusData>().map_err(|err| {
        let message = err.to_string();
        if message.contains("decode depth limit") {
            DecodeError::TooDeep
        } else {
            DecodeError::InvalidPlutusData(message)
        }
    })?;
    // Guard `PlutusData` so any validation error drops deep trees iteratively.
    let consumed = &bytes[..decoder.position()];
    let guard = super::data::PlutusDataGuard::new(data);
    validate_plutus_data_cbor(consumed)?;
    let data = Data::try_from(guard.into_inner())
        .map_err(|err| DecodeError::InvalidPlutusData(err.to_string()))?;
    Ok(Constant::Data(data))
}

fn read_cbor_head(bytes: &[u8], pos: usize) -> Result<(u8, u8, u64, usize), DecodeError> {
    let first = *bytes
        .get(pos)
        .ok_or_else(|| DecodeError::InvalidPlutusData("unexpected end of CBOR".into()))?;
    let major = first >> 5;
    let ai = first & 0x1f;
    let (arg, head_len) = match ai {
        0..=23 => (u64::from(ai), 1usize),
        24 => {
            let b = *bytes
                .get(pos + 1)
                .ok_or_else(|| DecodeError::InvalidPlutusData("truncated CBOR head".into()))?;
            (u64::from(b), 2)
        }
        25 => {
            let slice: [u8; 2] = bytes
                .get(pos + 1..pos + 3)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| DecodeError::InvalidPlutusData("truncated CBOR head".into()))?;
            (u64::from(u16::from_be_bytes(slice)), 3)
        }
        26 => {
            let slice: [u8; 4] = bytes
                .get(pos + 1..pos + 5)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| DecodeError::InvalidPlutusData("truncated CBOR head".into()))?;
            (u64::from(u32::from_be_bytes(slice)), 5)
        }
        27 => {
            let slice: [u8; 8] = bytes
                .get(pos + 1..pos + 9)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| DecodeError::InvalidPlutusData("truncated CBOR head".into()))?;
            (u64::from_be_bytes(slice), 9)
        }
        31 => (0, 1),
        _ => {
            return Err(DecodeError::InvalidPlutusData(format!(
                "invalid CBOR additional info: {ai}"
            )));
        }
    };
    Ok((major, ai, arg, head_len))
}

/// Validates ledger CBOR rules linearly over the bytes consumed by `PlutusData`:
/// byte-string leaves/chunks/bignum payloads at most 64 bytes (`dBlock`), and
/// bignum tags 2 and 3 encoded in one byte (`0xc2`/`0xc3`). The spec prose
/// allows non-minimal tag heads, while the Haskell reference (`cborg`'s token
/// table) recognises only `0xc2`/`0xc3` as bignums and rejects longer heads.
fn validate_plutus_data_cbor(consumed: &[u8]) -> Result<(), DecodeError> {
    let mut pos = 0usize;
    while pos < consumed.len() {
        let (major, ai, arg, head_len) = read_cbor_head(consumed, pos)?;
        match major {
            0 | 1 => {
                if ai == 31 {
                    return Err(DecodeError::InvalidPlutusData(
                        "indefinite-length integer".into(),
                    ));
                }
                pos = pos
                    .checked_add(head_len)
                    .ok_or_else(|| DecodeError::InvalidPlutusData("CBOR offset overflow".into()))?;
            }
            2 => {
                if ai == 31 {
                    pos += 1;
                } else {
                    if arg > MAX_PLUTUS_DATA_BYTES_LEN {
                        return Err(DecodeError::InvalidPlutusData(format!(
                            "byte string length {arg} exceeds maximum {MAX_PLUTUS_DATA_BYTES_LEN}"
                        )));
                    }
                    pos = pos
                        .checked_add(head_len)
                        .and_then(|p| p.checked_add(arg as usize))
                        .ok_or_else(|| {
                            DecodeError::InvalidPlutusData("CBOR byte string out of bounds".into())
                        })?;
                    if pos > consumed.len() {
                        return Err(DecodeError::InvalidPlutusData(
                            "truncated CBOR byte string".into(),
                        ));
                    }
                }
            }
            4 | 5 => {
                pos = pos
                    .checked_add(head_len)
                    .ok_or_else(|| DecodeError::InvalidPlutusData("CBOR offset overflow".into()))?;
            }
            6 => {
                if ai == 31 {
                    return Err(DecodeError::InvalidPlutusData(
                        "indefinite-length tag".into(),
                    ));
                }
                if (arg == 2 || arg == 3) && head_len > 1 {
                    return Err(DecodeError::InvalidPlutusData(format!(
                        "non-minimal CBOR tag {arg} for bignum"
                    )));
                }
                pos = pos
                    .checked_add(head_len)
                    .ok_or_else(|| DecodeError::InvalidPlutusData("CBOR offset overflow".into()))?;
            }
            7 if ai == 31 => {
                pos += 1;
            }
            _ => {
                return Err(DecodeError::InvalidPlutusData(format!(
                    "unexpected CBOR major type {major} (ai={ai})"
                )));
            }
        }
    }
    Ok(())
}

fn decode_value(d: &mut Decoder<'_>) -> Result<Value, DecodeError> {
    let mut outer: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>> = BTreeMap::new();

    while d.bit()? {
        let currency = d.bytes()?;
        if currency.len() > Value::MAX_KEY_LEN {
            return Err(DecodeError::InvalidValue(
                "currency symbol exceeds 32 bytes",
            ));
        }
        if let Some((prev, _)) = outer.last_key_value()
            && prev.as_slice() >= currency.as_slice()
        {
            return Err(DecodeError::InvalidValue(
                "currency symbols are not strictly ascending",
            ));
        }

        let mut inner: BTreeMap<Vec<u8>, i128> = BTreeMap::new();
        while d.bit()? {
            let token = d.bytes()?;
            if token.len() > Value::MAX_KEY_LEN {
                return Err(DecodeError::InvalidValue("token name exceeds 32 bytes"));
            }
            if let Some((prev, _)) = inner.last_key_value()
                && prev.as_slice() >= token.as_slice()
            {
                return Err(DecodeError::InvalidValue(
                    "token names are not strictly ascending",
                ));
            }

            let raw_qty = decode_integer(d)?;
            let qty = i128::try_from(&raw_qty).map_err(|_| {
                DecodeError::InvalidValue("quantity out of signed 128-bit integer bounds")
            })?;
            if qty == 0 {
                return Err(DecodeError::InvalidValue("zero quantity"));
            }
            inner.insert(token, qty);
        }

        if inner.is_empty() {
            return Err(DecodeError::InvalidValue("empty inner token map"));
        }
        outer.insert(currency, inner);
    }

    Ok(Value::from_validated_map(outer))
}
