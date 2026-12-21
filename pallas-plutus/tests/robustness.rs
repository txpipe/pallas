mod common;

use std::sync::{Arc, LazyLock};

use dashu_int::{IBig, UBig};
use pallas_codec::MAX_DECODE_DEPTH;
use pallas_codec::flat::en::Encoder;
use pallas_codec::minicbor;
use pallas_crypto::bls12_381;
use pallas_plutus::uplc::flat::{
    DecodeError, MAX_TYPE_HEADER_SIZE, ScopeCheckMode, check_scope, decode_program,
    decode_program_unrestricted, decode_script,
};
use pallas_plutus::uplc::machine::DEFAULT_SLIPPAGE;
use pallas_plutus::uplc::{
    Bls12_381G1Element, Bls12_381G2Element, Bls12_381MlResult, Constant, CostModel, Data,
    DefaultFunction, ExBudget, Language, MachineCosts, MachineError, Program, ProtocolVersion,
    SemanticsVariant, Term, Type, Value,
};
use proptest::prelude::*;

const PV9: ProtocolVersion = ProtocolVersion::new(9, 0);
const PV10: ProtocolVersion = ProtocolVersion::new(10, 0);
const PV11: ProtocolVersion = ProtocolVersion::new(11, 0);
const CONWAY_LANGUAGES: [Language; 3] = [Language::V1, Language::V2, Language::V3];
const CONWAY_PROTOCOLS: [ProtocolVersion; 3] = [PV9, PV10, PV11];
const ALL_SEMANTICS: [SemanticsVariant; 7] = [
    SemanticsVariant::A,
    SemanticsVariant::B,
    SemanticsVariant::C,
    SemanticsVariant::D,
    SemanticsVariant::E,
    SemanticsVariant::F,
    SemanticsVariant::G,
];

const DEEP_TERM_DEPTH: usize = 100_000;
const SMALL_STACK_BYTES: usize = 2 * 1024 * 1024;

static G1_ZERO: LazyLock<Bls12_381G1Element> = LazyLock::new(Bls12_381G1Element::zero);
static G1_GEN: LazyLock<Bls12_381G1Element> = LazyLock::new(Bls12_381G1Element::generator);
static G2_ZERO: LazyLock<Bls12_381G2Element> = LazyLock::new(Bls12_381G2Element::zero);
static G2_GEN: LazyLock<Bls12_381G2Element> = LazyLock::new(Bls12_381G2Element::generator);
static ML_ZERO: LazyLock<Bls12_381MlResult> = LazyLock::new(|| {
    Bls12_381MlResult::from_ml_result(bls12_381::miller_loop(
        &bls12_381::G1::zero(),
        &bls12_381::G2::zero(),
    ))
});
static ML_GEN: LazyLock<Bls12_381MlResult> = LazyLock::new(|| {
    Bls12_381MlResult::from_ml_result(bls12_381::miller_loop(
        &bls12_381::G1::generator(),
        &bls12_381::G2::generator(),
    ))
});

fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK_BYTES)
        .spawn(f)
        .expect("spawn 2 MiB test thread")
        .join()
        .expect("2 MiB stack test panicked");
}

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
            n.clone().into_parts().1 << 1
        } else {
            ((-n).into_parts().1 << 1) - 1u8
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
    let mut out = Vec::with_capacity(flat.len() + 9);
    let mut enc = minicbor::Encoder::new(&mut out);
    enc.bytes(flat).expect("encode CBOR byte string");
    out
}

type TokenEntries = Vec<(Vec<u8>, i128)>;
type ValueEntry = (Vec<u8>, TokenEntries);

fn encode_value_constant(entries: &[ValueEntry]) -> Value {
    let mut w = FlatWriter::new();
    w.version(1, 0, 0).bits(4, 4).type_tags(&[13]);
    for (currency, tokens) in entries {
        w.bit(true).bytes(currency);
        for (token, qty) in tokens {
            w.bit(true).bytes(token).integer(&IBig::from(*qty));
        }
        w.bit(false);
    }
    w.bit(false);
    let prog = decode_program(&w.finish(), Language::V3, PV11).expect("valid value fixture");
    match &prog.term {
        Term::Constant(c) => match c.as_ref() {
            Constant::Value(v) => v.clone(),
            other => panic!("expected Value, got {other:?}"),
        },
        other => panic!("expected Constant, got {other:?}"),
    }
}

fn max_step_budget(costs: &MachineCosts) -> ExBudget {
    let all = [
        costs.var,
        costs.constant,
        costs.lam,
        costs.delay,
        costs.force,
        costs.apply,
        costs.builtin,
        costs.constr,
        costs.case,
    ];
    ExBudget::new(
        all.iter().map(|b| b.cpu).max().unwrap_or(0),
        all.iter().map(|b| b.mem).max().unwrap_or(0),
    )
}

fn assert_unit_budget_bounded(
    budget: ExBudget,
    result: &Result<pallas_plutus::uplc::CekValue, MachineError>,
    spent: ExBudget,
) {
    assert!(spent.cpu >= 0, "negative spent cpu: {spent:?}");
    assert!(spent.mem >= 0, "negative spent mem: {spent:?}");
    let slippage = i64::from(DEFAULT_SLIPPAGE);
    assert!(
        spent.cpu <= budget.cpu.saturating_add(slippage),
        "unit cpu exceeded budget by more than one slippage batch: spent={spent:?}, budget={budget:?}"
    );
    assert!(
        spent.mem <= budget.mem,
        "unit mem exceeded budget: spent={spent:?}, budget={budget:?}"
    );
    if !matches!(result, Err(MachineError::OutOfBudget)) {
        assert!(
            spent.cpu <= budget.cpu && spent.mem <= budget.mem,
            "non-OOB outcome exceeded budget: result={result:?}, spent={spent:?}, budget={budget:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Property test strategies
// ---------------------------------------------------------------------------

fn arb_boundary_ibig() -> impl Strategy<Value = IBig> {
    prop_oneof![
        any::<i64>().prop_map(IBig::from),
        any::<i128>().prop_map(IBig::from),
        Just(IBig::ZERO),
        Just(IBig::ONE),
        Just(-IBig::ONE),
        Just(IBig::from(255u64)),
        Just(IBig::from(256u64)),
        Just(IBig::from(u64::MAX)),
        Just(IBig::from(u64::MAX) + IBig::ONE),
        Just(IBig::from(i128::MIN)),
        Just(IBig::from(i128::MAX)),
        Just(IBig::from(1u8) << 127),
        Just(-(IBig::from(1u8) << 127) - IBig::ONE),
        Just(IBig::from(1u8) << 256),
        Just(-(IBig::from(1u8) << 256)),
        Just((IBig::from(1u8) << 4095) - IBig::ONE),
        Just(IBig::from(1u8) << 4095),
        Just(-(IBig::from(1u8) << 4095)),
        Just(-(IBig::from(1u8) << 4095) - IBig::ONE),
        Just((IBig::from(1u8) << 8191) - IBig::ONE),
        Just(IBig::from(1u8) << 8191),
        Just(-(IBig::from(1u8) << 8191)),
        Just(-(IBig::from(1u8) << 8191) - IBig::ONE),
        Just(IBig::from(1u8) << 8192),
    ]
}

fn arb_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..=64),
        Just(Vec::new()),
        prop::collection::vec(any::<u8>(), 32..=32),
        prop::collection::vec(any::<u8>(), 33..=33),
        prop::collection::vec(any::<u8>(), 48..=48),
        prop::collection::vec(any::<u8>(), 64..=64),
        prop::collection::vec(any::<u8>(), 96..=96),
        Just(vec![0u8; 48]),
        Just(vec![0xc0; 48]),
        Just(vec![0u8; 96]),
        Just(vec![0xc0; 96]),
        Just(vec![0xaa; 65]),
    ]
}

fn arb_string() -> impl Strategy<Value = String> {
    prop_oneof![
        "[ -~]{0,32}",
        "(\\PC){0,24}",
        Just(String::new()),
        Just("héllo 🌍🦀".to_owned()),
    ]
}

fn arb_data() -> impl Strategy<Value = Data> {
    let leaf = prop_oneof![
        arb_boundary_ibig().prop_map(Data::integer),
        arb_bytes().prop_map(Data::bytes),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            (
                arb_boundary_ibig(),
                prop::collection::vec(inner.clone(), 0..=3)
            )
                .prop_map(|(tag, fields)| Data::constr(tag, fields)),
            prop::collection::vec((inner.clone(), inner.clone()), 0..=3).prop_map(Data::map),
            prop::collection::vec(inner, 0..=4).prop_map(Data::list),
        ]
    })
}

fn arb_value() -> impl Strategy<Value = Value> {
    let key = prop::collection::vec(any::<u8>(), 0..=4);
    let qty = prop_oneof![
        Just(1i128),
        Just(-1i128),
        Just(i128::MAX),
        Just(i128::MIN),
        (-10_000i128..=10_000i128).prop_filter("non-zero", |q| *q != 0),
    ];
    prop_oneof![
        Just(Value::empty()),
        prop::collection::btree_map(
            key.clone(),
            prop::collection::btree_map(key, qty, 1..=3),
            1..=3
        )
        .prop_map(|map| {
            let entries: Vec<ValueEntry> = map
                .into_iter()
                .map(|(c, ts)| (c, ts.into_iter().collect()))
                .collect();
            encode_value_constant(&entries)
        }),
    ]
}

fn arb_g1() -> impl Strategy<Value = Bls12_381G1Element> {
    prop_oneof![Just(G1_ZERO.clone()), Just(G1_GEN.clone())]
}

fn arb_g2() -> impl Strategy<Value = Bls12_381G2Element> {
    prop_oneof![Just(G2_ZERO.clone()), Just(G2_GEN.clone())]
}

fn arb_ml() -> impl Strategy<Value = Bls12_381MlResult> {
    prop_oneof![Just(ML_ZERO.clone()), Just(ML_GEN.clone())]
}

fn arb_base_type() -> impl Strategy<Value = Type> {
    prop_oneof![
        Just(Type::Integer),
        Just(Type::ByteString),
        Just(Type::String),
        Just(Type::Unit),
        Just(Type::Bool),
        Just(Type::Data),
        Just(Type::Bls12_381G1Element),
        Just(Type::Bls12_381G2Element),
        Just(Type::Bls12_381MlResult),
        Just(Type::Value),
    ]
}

fn arb_type() -> impl Strategy<Value = Type> {
    arb_base_type().prop_recursive(2, 8, 2, |inner| {
        prop_oneof![
            inner.clone().prop_map(|t| Type::List(Arc::new(t))),
            inner.clone().prop_map(|t| Type::Array(Arc::new(t))),
            (inner.clone(), inner).prop_map(|(a, b)| Type::Pair(Arc::new(a), Arc::new(b))),
        ]
    })
}

fn arb_typed_constant(ty: Type) -> BoxedStrategy<Constant> {
    match &ty {
        Type::Integer => arb_boundary_ibig().prop_map(Constant::Integer).boxed(),
        Type::ByteString => arb_bytes().prop_map(Constant::ByteString).boxed(),
        Type::String => arb_string().prop_map(Constant::String).boxed(),
        Type::Unit => Just(Constant::Unit).boxed(),
        Type::Bool => any::<bool>().prop_map(Constant::Bool).boxed(),
        Type::Data => arb_data().prop_map(Constant::Data).boxed(),
        Type::Bls12_381G1Element => arb_g1().prop_map(Constant::Bls12_381G1Element).boxed(),
        Type::Bls12_381G2Element => arb_g2().prop_map(Constant::Bls12_381G2Element).boxed(),
        Type::Bls12_381MlResult => arb_ml().prop_map(Constant::Bls12_381MlResult).boxed(),
        Type::Value => arb_value().prop_map(Constant::Value).boxed(),
        Type::List(elem_ty) => {
            let elem_ty_arc = Arc::clone(elem_ty);
            let elem_strat = arb_typed_constant(elem_ty.as_ref().clone());
            prop::collection::vec(elem_strat, 0..=4)
                .prop_map(move |items| Constant::List(Arc::clone(&elem_ty_arc), items.into()))
                .boxed()
        }
        Type::Array(elem_ty) => {
            let elem_ty_arc = Arc::clone(elem_ty);
            let elem_strat = arb_typed_constant(elem_ty.as_ref().clone());
            prop::collection::vec(elem_strat, 0..=4)
                .prop_map(move |items| Constant::Array(Arc::clone(&elem_ty_arc), items.into()))
                .boxed()
        }
        Type::Pair(fst_ty, snd_ty) => (
            arb_typed_constant(fst_ty.as_ref().clone()),
            arb_typed_constant(snd_ty.as_ref().clone()),
        )
            .prop_map(|(a, b)| Constant::Pair(Arc::new(a), Arc::new(b)))
            .boxed(),
    }
}

fn arb_constant() -> BoxedStrategy<Constant> {
    arb_type().prop_flat_map(arb_typed_constant).boxed()
}

fn arb_builtin() -> impl Strategy<Value = DefaultFunction> {
    (0..DefaultFunction::ALL.len()).prop_map(|i| DefaultFunction::ALL[i])
}

fn arb_any_term_leaf(depth: usize) -> BoxedStrategy<Arc<Term>> {
    if depth > 0 {
        prop_oneof![
            (1..=depth).prop_map(|i| Arc::new(Term::Var(i))),
            arb_constant().prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
            Just(Arc::new(Term::Error)),
            arb_builtin().prop_map(|f| Arc::new(Term::Builtin(f))),
        ]
        .boxed()
    } else {
        prop_oneof![
            arb_constant().prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
            Just(Arc::new(Term::Error)),
            arb_builtin().prop_map(|f| Arc::new(Term::Builtin(f))),
        ]
        .boxed()
    }
}

fn arb_pure_term_leaf(depth: usize) -> BoxedStrategy<Arc<Term>> {
    if depth > 0 {
        prop_oneof![
            (1..=depth).prop_map(|i| Arc::new(Term::Var(i))),
            arb_constant().prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
            Just(Arc::new(Term::Error)),
        ]
        .boxed()
    } else {
        prop_oneof![
            arb_constant().prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
            Just(Arc::new(Term::Error)),
        ]
        .boxed()
    }
}

fn arb_closed_term_with(fuel: u8, depth: usize, allow_builtins: bool) -> BoxedStrategy<Arc<Term>> {
    if fuel == 0 {
        return if allow_builtins {
            arb_any_term_leaf(depth)
        } else {
            arb_pure_term_leaf(depth)
        };
    }

    let next = fuel - 1;
    let leaf = if allow_builtins {
        arb_any_term_leaf(depth)
    } else {
        arb_pure_term_leaf(depth)
    };

    let common_forms = prop_oneof![
        3 => leaf,
        2 => arb_closed_term_with(next, depth, allow_builtins).prop_map(|t| Arc::new(Term::Delay(t))),
        2 => arb_closed_term_with(next, depth + 1, allow_builtins).prop_map(|t| Arc::new(Term::Lambda(t))),
        2 => arb_closed_term_with(next, depth, allow_builtins).prop_map(|t| Arc::new(Term::Force(t))),
        3 => (
            arb_closed_term_with(next, depth, allow_builtins),
            arb_closed_term_with(next, depth, allow_builtins),
        )
            .prop_map(|(function, argument)| Arc::new(Term::Apply { function, argument })),
        2 => (
            0u64..=8,
            prop::collection::vec(arb_closed_term_with(next, depth, allow_builtins), 0..=3),
        )
            .prop_map(|(tag, fields)| Arc::new(Term::Constr { tag, fields })),
        2 => (
            arb_closed_term_with(next, depth, allow_builtins),
            prop::collection::vec(arb_closed_term_with(next, depth, allow_builtins), 0..=3),
        )
            .prop_map(|(scrutinee, branches)| Arc::new(Term::Case { scrutinee, branches })),
        // Non-terminating self-application to exercise budget exhaustion.
        1 => Just({
            let omega_half = Arc::new(Term::Lambda(Arc::new(Term::Apply {
                function: Arc::new(Term::Var(1)),
                argument: Arc::new(Term::Var(1)),
            })));
            Arc::new(Term::Apply {
                function: Arc::clone(&omega_half),
                argument: omega_half,
            })
        }),
    ];

    if allow_builtins {
        prop_oneof![
            5 => common_forms,
            2 => arb_builtin_app(),
        ]
        .boxed()
    } else {
        common_forms.boxed()
    }
}

fn builtin_arg_types(fun: DefaultFunction) -> Vec<Type> {
    use DefaultFunction::*;
    let data = Type::Data;
    let pair_data = Type::Pair(Arc::new(Type::Data), Arc::new(Type::Data));
    match fun {
        AddInteger
        | SubtractInteger
        | MultiplyInteger
        | DivideInteger
        | QuotientInteger
        | RemainderInteger
        | ModInteger
        | EqualsInteger
        | LessThanInteger
        | LessThanEqualsInteger => vec![Type::Integer, Type::Integer],
        AppendByteString | EqualsByteString | LessThanByteString | LessThanEqualsByteString => {
            vec![Type::ByteString, Type::ByteString]
        }
        ConsByteString => vec![Type::Integer, Type::ByteString],
        IndexByteString | ShiftByteString | RotateByteString => {
            vec![Type::ByteString, Type::Integer]
        }
        SliceByteString => vec![Type::Integer, Type::Integer, Type::ByteString],
        LengthOfByteString
        | Sha2_256
        | Sha3_256
        | Blake2b256
        | Blake2b224
        | Keccak256
        | Ripemd160
        | DecodeUtf8
        | ComplementByteString
        | CountSetBits
        | FindFirstSetBit
        | Bls12_381G1Uncompress
        | Bls12_381G2Uncompress => vec![Type::ByteString],
        VerifyEd25519Signature
        | VerifyEcdsaSecp256k1Signature
        | VerifySchnorrSecp256k1Signature => {
            vec![Type::ByteString, Type::ByteString, Type::ByteString]
        }
        AppendString | EqualsString => vec![Type::String, Type::String],
        EncodeUtf8 => vec![Type::String],
        IfThenElse => vec![Type::Bool, Type::Integer, Type::Integer],
        ChooseUnit => vec![Type::Unit, Type::Integer],
        Trace => vec![Type::String, Type::Integer],
        FstPair | SndPair => vec![Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool))],
        ChooseList => vec![Type::List(Arc::new(Type::Integer)), Type::Unit, Type::Unit],
        MkCons => vec![Type::Integer, Type::List(Arc::new(Type::Integer))],
        HeadList | TailList | NullList => vec![Type::List(Arc::new(Type::Integer))],
        ChooseData => vec![
            data,
            Type::Integer,
            Type::Integer,
            Type::Integer,
            Type::Integer,
            Type::Integer,
        ],
        ConstrData => vec![Type::Integer, Type::List(Arc::new(data))],
        MapData => vec![Type::List(Arc::new(pair_data))],
        ListData => vec![Type::List(Arc::new(data))],
        IData => vec![Type::Integer],
        BData => vec![Type::ByteString],
        UnConstrData | UnMapData | UnListData | UnIData | UnBData | SerialiseData | UnValueData => {
            vec![data]
        }
        EqualsData | MkPairData => vec![data.clone(), data],
        MkNilData | MkNilPairData => vec![Type::Unit],
        Bls12_381G1Add | Bls12_381G1Equal => {
            vec![Type::Bls12_381G1Element, Type::Bls12_381G1Element]
        }
        Bls12_381G1Neg | Bls12_381G1Compress => vec![Type::Bls12_381G1Element],
        Bls12_381G1ScalarMul => vec![Type::Integer, Type::Bls12_381G1Element],
        Bls12_381G1HashToGroup | Bls12_381G2HashToGroup => {
            vec![Type::ByteString, Type::ByteString]
        }
        Bls12_381G2Add | Bls12_381G2Equal => {
            vec![Type::Bls12_381G2Element, Type::Bls12_381G2Element]
        }
        Bls12_381G2Neg | Bls12_381G2Compress => vec![Type::Bls12_381G2Element],
        Bls12_381G2ScalarMul => vec![Type::Integer, Type::Bls12_381G2Element],
        Bls12_381MillerLoop => vec![Type::Bls12_381G1Element, Type::Bls12_381G2Element],
        Bls12_381MulMlResult | Bls12_381FinalVerify => {
            vec![Type::Bls12_381MlResult, Type::Bls12_381MlResult]
        }
        IntegerToByteString => vec![Type::Bool, Type::Integer, Type::Integer],
        ByteStringToInteger => vec![Type::Bool, Type::ByteString],
        AndByteString | OrByteString | XorByteString => {
            vec![Type::Bool, Type::ByteString, Type::ByteString]
        }
        ReadBit => vec![Type::ByteString, Type::Integer],
        WriteBits => vec![
            Type::ByteString,
            Type::List(Arc::new(Type::Integer)),
            Type::Bool,
        ],
        ReplicateByte => vec![Type::Integer, Type::Integer],
        ExpModInteger => vec![Type::Integer, Type::Integer, Type::Integer],
        DropList => vec![Type::Integer, Type::List(Arc::new(Type::Integer))],
        LengthOfArray => vec![Type::Array(Arc::new(Type::Integer))],
        ListToArray => vec![Type::List(Arc::new(Type::Integer))],
        IndexArray => vec![Type::Array(Arc::new(Type::Integer)), Type::Integer],
        MultiIndexArray => vec![
            Type::Array(Arc::new(Type::Integer)),
            Type::List(Arc::new(Type::Integer)),
        ],
        Bls12_381G1MultiScalarMul => vec![
            Type::List(Arc::new(Type::Integer)),
            Type::List(Arc::new(Type::Bls12_381G1Element)),
        ],
        Bls12_381G2MultiScalarMul => vec![
            Type::List(Arc::new(Type::Integer)),
            Type::List(Arc::new(Type::Bls12_381G2Element)),
        ],
        InsertCoin => vec![
            Type::ByteString,
            Type::ByteString,
            Type::Integer,
            Type::Value,
        ],
        LookupCoin => vec![Type::ByteString, Type::ByteString, Type::Value],
        UnionValue | ValueContains => vec![Type::Value, Type::Value],
        ValueData | Policies | AssetCount => vec![Type::Value],
        ScaleValue => vec![Type::Integer, Type::Value],
        KeepPolicies | DropPolicies => vec![Type::List(Arc::new(Type::ByteString)), Type::Value],
    }
}

fn canonical_constant_for_type(ty: &Type) -> Constant {
    match ty {
        Type::Integer => Constant::Integer(IBig::from(1)),
        Type::ByteString => Constant::ByteString(vec![1, 2, 3]),
        Type::String => Constant::String("abc".into()),
        Type::Unit => Constant::Unit,
        Type::Bool => Constant::Bool(true),
        Type::Data => Constant::Data(Data::constr(0, vec![Data::integer(1)])),
        Type::Bls12_381G1Element => Constant::Bls12_381G1Element(G1_GEN.clone()),
        Type::Bls12_381G2Element => Constant::Bls12_381G2Element(G2_GEN.clone()),
        Type::Bls12_381MlResult => Constant::Bls12_381MlResult(ML_GEN.clone()),
        Type::Value => Constant::Value(encode_value_constant(&[(
            b"aa".to_vec(),
            vec![(b"bb".to_vec(), 1)],
        )])),
        Type::List(elem) => Constant::List(
            Arc::clone(elem),
            vec![canonical_constant_for_type(elem)].into(),
        ),
        Type::Array(elem) => Constant::Array(
            Arc::clone(elem),
            vec![canonical_constant_for_type(elem)].into(),
        ),
        Type::Pair(fst, snd) => Constant::Pair(
            Arc::new(canonical_constant_for_type(fst)),
            Arc::new(canonical_constant_for_type(snd)),
        ),
    }
}

fn arb_builtin_arg(expected: Type) -> BoxedStrategy<Arc<Term>> {
    prop_oneof![
        4 => arb_typed_constant(expected)
            .prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
        2 => arb_constant().prop_map(|c| Arc::new(Term::Constant(Arc::new(c)))),
        1 => prop_oneof![
            Just(Arc::new(Term::Error)),
            Just(Arc::new(Term::Lambda(Arc::new(Term::Var(1))))),
            Just(Arc::new(Term::Delay(Arc::new(Term::Constant(Arc::new(Constant::Unit)))))),
            Just(Arc::new(Term::Constr { tag: 0, fields: vec![] })),
        ],
    ]
    .boxed()
}

fn arb_builtin_app() -> BoxedStrategy<Arc<Term>> {
    arb_builtin()
        .prop_flat_map(|fun| {
            let expected_args = builtin_arg_types(fun);
            let force_strat = prop_oneof![
                6 => Just(fun.force_count()),
                1 => 0usize..=3,
            ];
            let arg_strats: Vec<BoxedStrategy<Arc<Term>>> =
                expected_args.into_iter().map(arb_builtin_arg).collect();
            (Just(fun), force_strat, arg_strats)
        })
        .prop_map(|(fun, forces, args)| {
            let mut term = Arc::new(Term::Builtin(fun));
            for _ in 0..forces {
                term = Arc::new(Term::Force(term));
            }
            for argument in args {
                term = Arc::new(Term::Apply {
                    function: term,
                    argument,
                });
            }
            term
        })
        .boxed()
}

fn arb_program(allow_builtins: bool) -> BoxedStrategy<Program> {
    (
        prop_oneof![Just((1, 0, 0)), Just((1, 1, 0)), Just((1, 2, 0))],
        arb_closed_term_with(3, 0, allow_builtins),
    )
        .prop_map(|(version, term)| Program {
            version,
            term: Arc::unwrap_or_clone(term),
        })
        .boxed()
}

fn arb_semantics() -> impl Strategy<Value = SemanticsVariant> {
    (0..ALL_SEMANTICS.len()).prop_map(|i| ALL_SEMANTICS[i])
}

// ---------------------------------------------------------------------------
// Property tests
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn decode_script_arbitrary_bytes_never_panics(
        bytes in prop::collection::vec(any::<u8>(), 0..=512),
        extra_major in 0u32..=15,
        minor in 0u32..=3,
    ) {
        let costs = CostModel::unit();
        let budget = ExBudget::new(1_000, 1_000);
        for lang in CONWAY_LANGUAGES {
            for pv in CONWAY_PROTOCOLS {
                if let Ok(program) = decode_script(&bytes, lang, pv) {
                    let _ = check_scope(&program.term, ScopeCheckMode::Full);
                    let outcome = program.eval(&costs, budget);
                    assert_unit_budget_bounded(budget, &outcome.result, outcome.spent);
                }
            }
            let _ = decode_script(&bytes, lang, ProtocolVersion::new(extra_major, minor));
        }
    }

    #[test]
    fn decode_script_cbor_wrapped_arbitrary_flat_never_panics(
        prefix in prop_oneof![Just(None), Just(Some((1u32, 0u32, 0u32))), Just(Some((1, 1, 0)))],
        payload in prop::collection::vec(any::<u8>(), 0..=512),
        trailing in prop::collection::vec(any::<u8>(), 0..=8),
    ) {
        let mut flat = Vec::with_capacity(payload.len() + 3);
        if let Some((maj, min, pat)) = prefix {
            flat.extend_from_slice(&[maj as u8, min as u8, pat as u8]);
        }
        flat.extend_from_slice(&payload);
        let mut cbor = wrap_cbor_bytes(&flat);
        cbor.extend_from_slice(&trailing);

        let costs = CostModel::unit();
        let budget = ExBudget::new(1_000, 1_000);
        for lang in CONWAY_LANGUAGES {
            for pv in CONWAY_PROTOCOLS {
                if let Ok(program) = decode_script(&cbor, lang, pv) {
                    let _ = check_scope(&program.term, ScopeCheckMode::Full);
                    let outcome = program.eval(&costs, budget);
                    assert_unit_budget_bounded(budget, &outcome.result, outcome.spent);
                }
            }
        }
    }

    #[test]
    fn eval_arbitrary_well_formed_program_unit_budget_bounded(
        program in arb_program(true),
        sem in arb_semantics(),
        cpu in 0i64..=600,
        mem in 0i64..=600,
    ) {
        prop_assert!(
            check_scope(&program.term, ScopeCheckMode::Full).is_ok(),
            "generated program was not closed: {program:?}"
        );
        let costs = CostModel::unit().with_semantics(sem);
        let budget = ExBudget::new(cpu, mem);
        let outcome = program.eval(&costs, budget);
        assert_unit_budget_bounded(budget, &outcome.result, outcome.spent);
    }

    #[test]
    fn eval_arbitrary_well_formed_program_realistic_cost_model_never_panics(
        program in arb_program(true),
        lang_idx in 0usize..3,
        pv_idx in 0usize..3,
        cpu in 0i64..=50_000_000,
        mem in 0i64..=100_000,
    ) {
        let lang = CONWAY_LANGUAGES[lang_idx];
        let pv = CONWAY_PROTOCOLS[pv_idx];
        let budget = ExBudget::new(cpu, mem);

        for costs in [
            common::default_cost_model_for_testing(),
            CostModel::mainnet_default(lang, pv),
        ] {
            let outcome = program.eval(&costs, budget);
            assert!(outcome.spent.cpu >= 0, "negative cpu: {:?}", outcome.spent);
            assert!(outcome.spent.mem >= 0, "negative mem: {:?}", outcome.spent);
            if !matches!(outcome.result, Err(MachineError::OutOfBudget)) {
                assert!(
                    outcome.spent.cpu <= budget.cpu && outcome.spent.mem <= budget.mem,
                    "non-OOB exceeded budget: {:?} > {:?}",
                    outcome.spent,
                    budget
                );
            }
        }
    }

    #[test]
    fn eval_pure_cek_program_realistic_budget_within_one_slippage_batch(
        program in arb_program(false),
        cpu in 0i64..=10_000_000,
        mem in 0i64..=50_000,
    ) {
        let costs = common::default_cost_model_for_testing();
        let step_max = max_step_budget(&costs.machine);
        let slippage = i64::from(DEFAULT_SLIPPAGE);
        let budget = ExBudget::new(cpu, mem);
        let outcome = program.eval(&costs, budget);
        let cpu_slack = costs.machine.startup.cpu.max(step_max.cpu.saturating_mul(slippage));
        let mem_slack = costs.machine.startup.mem.max(step_max.mem.saturating_mul(slippage));
        assert!(outcome.spent.cpu >= 0 && outcome.spent.mem >= 0);
        assert!(
            outcome.spent.cpu <= budget.cpu.saturating_add(cpu_slack),
            "pure CEK cpu exceeded one slippage batch: spent={:?}, budget={budget:?}, slack={cpu_slack}",
            outcome.spent
        );
        assert!(
            outcome.spent.mem <= budget.mem.saturating_add(mem_slack),
            "pure CEK mem exceeded one slippage batch: spent={:?}, budget={budget:?}, slack={mem_slack}",
            outcome.spent
        );
        if !matches!(outcome.result, Err(MachineError::OutOfBudget)) {
            assert!(outcome.spent.cpu <= budget.cpu && outcome.spent.mem <= budget.mem);
        }
    }
}

#[test]
fn every_builtin_right_and_wrong_typed_args_never_panics() {
    let testing_costs = common::default_cost_model_for_testing();
    let wrong_const = Arc::new(Term::Constant(Arc::new(Constant::Unit)));
    let alt_wrong_const = Arc::new(Term::Constant(Arc::new(Constant::Bool(false))));
    let non_const = Arc::new(Term::Lambda(Arc::new(Term::Var(1))));

    let build = |fun: DefaultFunction, forces: usize, args: Vec<Arc<Term>>| -> Program {
        let mut term = Arc::new(Term::Builtin(fun));
        for _ in 0..forces {
            term = Arc::new(Term::Force(term));
        }
        for argument in args {
            term = Arc::new(Term::Apply {
                function: term,
                argument,
            });
        }
        Program {
            version: (1, 1, 0),
            term: Arc::unwrap_or_clone(term),
        }
    };

    for &fun in DefaultFunction::ALL {
        let expected_types = builtin_arg_types(fun);
        assert_eq!(
            expected_types.len(),
            fun.arity(),
            "arity mismatch for {fun}"
        );
        let right_args: Vec<Arc<Term>> = expected_types
            .iter()
            .map(|ty| Arc::new(Term::Constant(Arc::new(canonical_constant_for_type(ty)))))
            .collect();

        let mut programs = vec![
            build(fun, fun.force_count(), right_args.clone()),
            build(fun, fun.force_count() + 1, right_args.clone()),
        ];
        if fun.force_count() > 0 {
            programs.push(build(fun, fun.force_count() - 1, right_args.clone()));
        }
        for idx in 0..right_args.len() {
            let mut bad_const = right_args.clone();
            bad_const[idx] = if expected_types[idx] == Type::Unit {
                Arc::clone(&alt_wrong_const)
            } else {
                Arc::clone(&wrong_const)
            };
            programs.push(build(fun, fun.force_count(), bad_const));

            let mut bad_non_const = right_args.clone();
            bad_non_const[idx] = Arc::clone(&non_const);
            programs.push(build(fun, fun.force_count(), bad_non_const));
        }

        for program in &programs {
            for sem in ALL_SEMANTICS {
                let unit_costs = CostModel::unit().with_semantics(sem);
                let unit_budget = ExBudget::new(250, 250);
                let out = program.eval(&unit_costs, unit_budget);
                assert_unit_budget_bounded(unit_budget, &out.result, out.spent);
            }
            let budget = ExBudget::new(100_000_000, 1_000_000);
            let out = program.eval(&testing_costs, budget);
            assert!(out.spent.cpu >= 0 && out.spent.mem >= 0);
        }
    }
}

// ---------------------------------------------------------------------------
// Small-stack (2 MiB) tests
// ---------------------------------------------------------------------------

fn nested_data_cbor(depth: usize, cycle_kinds: bool) -> Vec<u8> {
    let mut cbor = Vec::with_capacity(depth * 3 + 1);
    for i in 0..depth {
        if !cycle_kinds {
            cbor.push(0x81); // definite 1-element list
        } else {
            match i % 3 {
                0 => cbor.push(0x81),                 // list [x]
                1 => cbor.extend([0xd8, 0x79, 0x81]), // constr 0 [x]
                _ => cbor.extend([0xa1, 0x00]),       // map {0: x}
            }
        }
    }
    cbor.push(0x00); // integer 0 leaf
    cbor
}

fn nested_data_cbor_with_leaf(depth: usize, leaf_byte: u8) -> Vec<u8> {
    let mut cbor = Vec::with_capacity(depth * 3 + 1);
    for i in 0..depth {
        match i % 3 {
            0 => cbor.push(0x81),
            1 => cbor.extend([0xd8, 0x79, 0x81]),
            _ => cbor.extend([0xa1, 0x00]),
        }
    }
    cbor.push(leaf_byte);
    cbor
}

fn encode_data_const_script(cbor: &[u8]) -> Vec<u8> {
    let mut w = FlatWriter::new();
    w.version(1, 0, 0).bits(4, 4).type_tags(&[8]).bytes(cbor);
    wrap_cbor_bytes(&w.finish())
}

#[test]
fn stack_2mib_deep_apply_script() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        // Right-nested: [id [id ... [id 42] ...]]
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 3); // apply
            w.bits(4, 2).bits(4, 0).nat_u64(1); // (lam v1)
        }
        w.bits(4, 4).type_tags(&[0]).integer(&IBig::from(42));
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep apply");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep apply");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert_eq!(
            outcome
                .result
                .as_ref()
                .expect("eval deep apply")
                .discharge(),
            Term::Constant(Arc::new(Constant::Integer(IBig::from(42))))
        );
        drop(prog);
        drop(outcome);

        // Left-nested: [[...[ [r r] () ] () ] ...] where r = (lam (lam [v2 v2])).
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 3); // apply
        }
        w.bits(4, 3); // [r r]
        for _ in 0..2 {
            w.bits(4, 2)
                .bits(4, 2)
                .bits(4, 3)
                .bits(4, 0)
                .nat_u64(2)
                .bits(4, 0)
                .nat_u64(2);
        }
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 4).type_tags(&[3]); // ()
        }
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode left apply");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope left apply");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert!(outcome.result.is_ok());
        drop(prog);
        drop(outcome);
    });
}

#[test]
fn stack_2mib_deep_lambda_script() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        // 100,000-deep lambda chain ending in Var(1).
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 2);
        }
        w.bits(4, 0).nat_u64(1);
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep lambda");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep lambda");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        let discharged = outcome
            .result
            .as_ref()
            .expect("eval deep lambda")
            .discharge();
        drop(discharged);
        drop(outcome);
        drop(prog);

        // 100,000 nested applied lambdas referencing outermost binder Var(100_000).
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 3).bits(4, 2);
        }
        w.bits(4, 0).nat_u64(DEEP_TERM_DEPTH as u64);
        for i in 0..DEEP_TERM_DEPTH {
            if i == DEEP_TERM_DEPTH - 1 {
                w.bits(4, 4).type_tags(&[0]).integer(&IBig::from(42));
            } else {
                w.bits(4, 4).type_tags(&[3]);
            }
        }
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode applied lambdas");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope applied lambdas");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert_eq!(
            outcome
                .result
                .as_ref()
                .expect("eval applied lambdas")
                .discharge(),
            Term::Constant(Arc::new(Constant::Integer(IBig::from(42))))
        );
        drop(outcome);
        drop(prog);
    });
}

#[test]
fn stack_2mib_deep_delay_and_force_scripts() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        // 100,000-deep Delay chain.
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 1);
        }
        w.bits(4, 4).type_tags(&[0]).integer(&IBig::from(7));
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep delay");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep delay");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        let discharged = outcome
            .result
            .as_ref()
            .expect("eval deep delay")
            .discharge();
        drop(discharged);
        drop(outcome);
        drop(prog);

        // 100,000 Force around 100,000 Delay around 42.
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 5);
        }
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 1);
        }
        w.bits(4, 4).type_tags(&[0]).integer(&IBig::from(42));
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode force/delay");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope force/delay");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert_eq!(
            outcome
                .result
                .as_ref()
                .expect("eval force/delay")
                .discharge(),
            Term::Constant(Arc::new(Constant::Integer(IBig::from(42))))
        );
        drop(outcome);
        drop(prog);

        // 100,000 Force around Unit fails cleanly.
        let mut w = FlatWriter::new();
        w.version(1, 0, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 5);
        }
        w.bits(4, 4).type_tags(&[3]);
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep force");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep force");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert!(matches!(
            outcome.result,
            Err(MachineError::NonPolymorphicInstantiation)
        ));
        drop(outcome);
        drop(prog);
    });
}

#[test]
fn stack_2mib_deep_constr_script() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 8).nat_u64(0).bit(true);
        }
        w.bits(4, 4).type_tags(&[3]);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bit(false);
        }
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep constr");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep constr");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        let discharged = outcome
            .result
            .as_ref()
            .expect("eval deep constr")
            .discharge();
        drop(discharged);
        drop(outcome);
        drop(prog);
    });
}

#[test]
fn stack_2mib_deep_case_script() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        // 100,000-deep scrutinee-nested Case chain.
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 9);
        }
        w.bits(4, 8).nat_u64(0).bit(false);
        for i in 0..DEEP_TERM_DEPTH {
            if i == DEEP_TERM_DEPTH - 1 {
                w.bit(true)
                    .bits(4, 4)
                    .type_tags(&[0])
                    .integer(&IBig::from(42))
                    .bit(false);
            } else {
                w.bit(true).bits(4, 8).nat_u64(0).bit(false).bit(false);
            }
        }
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep case scrutinee");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep case scrutinee");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert_eq!(
            outcome
                .result
                .as_ref()
                .expect("eval deep case scrutinee")
                .discharge(),
            Term::Constant(Arc::new(Constant::Integer(IBig::from(42))))
        );
        drop(outcome);
        drop(prog);

        // 100,000-deep branch-nested Case chain.
        let mut w = FlatWriter::new();
        w.version(1, 1, 0);
        for _ in 0..DEEP_TERM_DEPTH {
            w.bits(4, 9).bits(4, 8).nat_u64(0).bit(false).bit(true);
        }
        w.bits(4, 4).type_tags(&[0]).integer(&IBig::from(42));
        for _ in 0..DEEP_TERM_DEPTH {
            w.bit(false);
        }
        let script = wrap_cbor_bytes(&w.finish());
        let prog = decode_script(&script, Language::V3, PV11).expect("decode deep case branch");
        check_scope(&prog.term, ScopeCheckMode::Full).expect("scope deep case branch");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        assert_eq!(
            outcome
                .result
                .as_ref()
                .expect("eval deep case branch")
                .discharge(),
            Term::Constant(Arc::new(Constant::Integer(IBig::from(42))))
        );
        drop(outcome);
        drop(prog);
    });
}

#[test]
fn stack_2mib_nested_data_list_and_pair_at_depth_cap() {
    run_on_2mib_stack(|| {
        let costs = CostModel::unit();

        // Data nested to MAX_DECODE_DEPTH - 1 (list-only and mixed list/constr/map).
        for cycle in [false, true] {
            let ok_script =
                encode_data_const_script(&nested_data_cbor(MAX_DECODE_DEPTH - 1, cycle));
            let prog = decode_script(&ok_script, Language::V3, PV11).expect("data below depth cap");
            let outcome = prog.eval(&costs, ExBudget::MAX);
            let discharged = outcome.result.as_ref().expect("eval deep data").discharge();
            drop(discharged);
            drop(outcome);
            drop(prog);

            let too_deep_script =
                encode_data_const_script(&nested_data_cbor(MAX_DECODE_DEPTH, cycle));
            assert_eq!(
                decode_script(&too_deep_script, Language::V3, PV11),
                Err(DecodeError::TooDeep)
            );
        }

        // List constant at ledger type-header cap (15 nested lists = 31 tags ok, 16 = 33 rejected).
        let encode_nested_list_script = |depth: usize| -> Vec<u8> {
            let mut w = FlatWriter::new();
            w.version(1, 0, 0).bits(4, 4);
            for _ in 0..depth {
                w.bit(true).bits(4, 7).bit(true).bits(4, 5);
            }
            w.bit(true).bits(4, 3).bit(false);
            for _ in 0..depth {
                w.bit(true);
            }
            for _ in 0..depth {
                w.bit(false);
            }
            w.finish()
        };
        let list_31 = wrap_cbor_bytes(&encode_nested_list_script(15));
        let prog = decode_script(&list_31, Language::V3, PV11).expect("15 nested lists");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);

        let list_33 = wrap_cbor_bytes(&encode_nested_list_script(16));
        assert_eq!(
            decode_script(&list_33, Language::V3, PV11),
            Err(DecodeError::TypeHeaderTooLarge {
                size: 33,
                max: MAX_TYPE_HEADER_SIZE,
            })
        );

        // Unrestricted list constant nested to MAX_DECODE_DEPTH.
        let list_deep_flat = encode_nested_list_script(MAX_DECODE_DEPTH);
        let prog = decode_program_unrestricted(&list_deep_flat).expect("unrestricted deep list");
        if let Term::Constant(c) = &prog.term {
            let ty = c.ty();
            let c2 = c.clone();
            assert_eq!(*c, c2);
            drop(c2);
            drop(ty);
        }
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);

        // list data holding Data at MAX_DECODE_DEPTH - 1 via decode_script.
        let deep_data = nested_data_cbor(MAX_DECODE_DEPTH - 1, true);
        let mut w = FlatWriter::new();
        w.version(1, 0, 0)
            .bits(4, 4)
            .type_tags(&[7, 5, 8])
            .bit(true)
            .bytes(&deep_data)
            .bit(false);
        let prog = decode_script(&wrap_cbor_bytes(&w.finish()), Language::V3, PV11)
            .expect("list of deep data");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);

        // Pair constant at ledger type-header cap (7 nested pairs = 29 tags ok, 8 = 33 rejected).
        let encode_nested_pair_script = |depth: usize| -> Vec<u8> {
            let mut w = FlatWriter::new();
            w.version(1, 0, 0).bits(4, 4);
            for _ in 0..depth {
                w.bit(true)
                    .bits(4, 7)
                    .bit(true)
                    .bits(4, 7)
                    .bit(true)
                    .bits(4, 6);
            }
            w.bit(true).bits(4, 3);
            for _ in 0..depth {
                w.bit(true).bits(4, 3);
            }
            w.bit(false);
            w.finish()
        };
        let pair_29 = wrap_cbor_bytes(&encode_nested_pair_script(7));
        let prog = decode_script(&pair_29, Language::V3, PV11).expect("7 nested pairs");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);

        let pair_33 = wrap_cbor_bytes(&encode_nested_pair_script(8));
        assert_eq!(
            decode_script(&pair_33, Language::V3, PV11),
            Err(DecodeError::TypeHeaderTooLarge {
                size: 33,
                max: MAX_TYPE_HEADER_SIZE,
            })
        );

        // Unrestricted pair constant nested to MAX_DECODE_DEPTH.
        let pair_deep_flat = encode_nested_pair_script(MAX_DECODE_DEPTH);
        let prog = decode_program_unrestricted(&pair_deep_flat).expect("unrestricted deep pair");
        if let Term::Constant(c) = &prog.term {
            let ty = c.ty();
            let c2 = c.clone();
            assert_eq!(*c, c2);
            drop(c2);
            drop(ty);
        }
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);

        // pair data data holding Data at MAX_DECODE_DEPTH - 1 via decode_script.
        let mut w = FlatWriter::new();
        w.version(1, 0, 0)
            .bits(4, 4)
            .type_tags(&[7, 7, 6, 8, 8])
            .bytes(&deep_data)
            .bytes(&deep_data);
        let prog = decode_script(&wrap_cbor_bytes(&w.finish()), Language::V3, PV11)
            .expect("pair of deep data");
        let outcome = prog.eval(&costs, ExBudget::MAX);
        drop(outcome);
        drop(prog);
    });
}

#[test]
fn stack_2mib_equals_data_serialise_data_and_drop_at_depth_cap() {
    run_on_2mib_stack(|| {
        let depth = MAX_DECODE_DEPTH - 1;
        let cbor_zero = nested_data_cbor_with_leaf(depth, 0x00);
        let cbor_one = nested_data_cbor_with_leaf(depth, 0x01);

        let mainnet_costs = CostModel::mainnet_default(Language::V3, PV11);
        let unit_costs = CostModel::unit();

        // equalsData on two independently decoded (unshared) deep Data values (equal).
        let mut w = FlatWriter::new();
        w.version(1, 0, 0)
            .bits(4, 3)
            .bits(4, 3)
            .bits(4, 7)
            .bits(7, DefaultFunction::EqualsData.tag())
            .bits(4, 4)
            .type_tags(&[8])
            .bytes(&cbor_zero)
            .bits(4, 4)
            .type_tags(&[8])
            .bytes(&cbor_zero);
        let eq_true_script = wrap_cbor_bytes(&w.finish());
        let prog_eq_true =
            decode_script(&eq_true_script, Language::V3, PV11).expect("decode equalsData true");
        for costs in [&unit_costs, &mainnet_costs] {
            let outcome = prog_eq_true.eval(costs, ExBudget::MAX);
            assert_eq!(
                outcome
                    .result
                    .as_ref()
                    .expect("eval equalsData true")
                    .discharge(),
                Term::Constant(Arc::new(Constant::Bool(true)))
            );
            drop(outcome);
        }
        drop(prog_eq_true);

        // equalsData on two independently decoded deep Data values (differing leaf).
        let mut w = FlatWriter::new();
        w.version(1, 0, 0)
            .bits(4, 3)
            .bits(4, 3)
            .bits(4, 7)
            .bits(7, DefaultFunction::EqualsData.tag())
            .bits(4, 4)
            .type_tags(&[8])
            .bytes(&cbor_zero)
            .bits(4, 4)
            .type_tags(&[8])
            .bytes(&cbor_one);
        let eq_false_script = wrap_cbor_bytes(&w.finish());
        let prog_eq_false =
            decode_script(&eq_false_script, Language::V3, PV11).expect("decode equalsData false");
        for costs in [&unit_costs, &mainnet_costs] {
            let outcome = prog_eq_false.eval(costs, ExBudget::MAX);
            assert_eq!(
                outcome
                    .result
                    .as_ref()
                    .expect("eval equalsData false")
                    .discharge(),
                Term::Constant(Arc::new(Constant::Bool(false)))
            );
            drop(outcome);
        }
        drop(prog_eq_false);

        // serialiseData on deep Data and re-decode the output as a Data constant.
        let mut w = FlatWriter::new();
        w.version(1, 0, 0)
            .bits(4, 3)
            .bits(4, 7)
            .bits(7, DefaultFunction::SerialiseData.tag())
            .bits(4, 4)
            .type_tags(&[8])
            .bytes(&cbor_zero);
        let ser_script = wrap_cbor_bytes(&w.finish());
        let prog_ser =
            decode_script(&ser_script, Language::V3, PV11).expect("decode serialiseData");
        for costs in [&unit_costs, &mainnet_costs] {
            let outcome = prog_ser.eval(costs, ExBudget::MAX);
            let discharged = outcome
                .result
                .as_ref()
                .expect("eval serialiseData")
                .discharge();
            let Term::Constant(c) = &discharged else {
                panic!("expected Constant, got {discharged:?}");
            };
            let Constant::ByteString(encoded) = c.as_ref() else {
                panic!("expected ByteString, got {c:?}");
            };
            let redecoded = decode_script(&encode_data_const_script(encoded), Language::V3, PV11)
                .expect("re-decode serialised deep data");
            drop(redecoded);
            drop(discharged);
            drop(outcome);
        }
        drop(prog_ser);
    });
}
