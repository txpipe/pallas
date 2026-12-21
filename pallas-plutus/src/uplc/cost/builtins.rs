//! Built-in function costing table indexed by [`DefaultFunction`].
//!
//! Mirrors `PlutusCore.Evaluation.Machine.BuiltinCostModel` and the five
//! `builtinCostModel{A..E}.json` shape configurations at Plutus tag `1.73.0.0`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use crate::uplc::{DefaultFunction, Language};

use super::function::{
    ConstantOrLinear, ConstantOrTwoArguments, CostingFun, ExpModCosting, ModelFiveArguments,
    ModelFourArguments, ModelOneArgument, ModelSixArguments, ModelThreeArguments,
    ModelTwoArguments, OneVariableLinear, OneVariableQuadratic, SubtractedSizes, TwoVariableLinear,
    TwoVariableQuadratic, TwoVariableWithInteraction,
};
use super::size::ExMemoryUsage;
use super::{CostModelError, ExBudget};

/// Builtin costing-shape variant corresponding to `builtinCostModel{A..E}.json`.
///
/// The five variants differ in the costing shapes of `multiplyInteger`,
/// `verifyEd25519Signature`, `divideInteger`, `quotientInteger`,
/// `remainderInteger`, and `modInteger` (see `ExBudgetingDefaults.hs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CostModelVariant {
    /// Variant A (Plutus V1/V2 before protocol version 9).
    A,
    /// Variant B (Plutus V1/V2 at protocol versions 9 and 10).
    B,
    /// Variant C (Plutus V3 at protocol versions 9 and 10).
    C,
    /// Variant D (Plutus V1/V2 at protocol version 11 and later).
    D,
    /// Variant E (Plutus V3 at protocol version 11 and later).
    E,
}

/// Arity-tagged CPU and memory costing functions for a single built-in function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuiltinCostingFun {
    /// One-argument builtin costing pair.
    One(CostingFun<ModelOneArgument>),
    /// Two-argument builtin costing pair.
    Two(CostingFun<ModelTwoArguments>),
    /// Three-argument builtin costing pair.
    Three(CostingFun<ModelThreeArguments>),
    /// Four-argument builtin costing pair.
    Four(CostingFun<ModelFourArguments>),
    /// Five-argument builtin costing pair.
    Five(CostingFun<ModelFiveArguments>),
    /// Six-argument builtin costing pair.
    Six(CostingFun<ModelSixArguments>),
}

impl BuiltinCostingFun {
    /// Returns the number of value arguments this costing function expects.
    pub const fn arity(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Two(_) => 2,
            Self::Three(_) => 3,
            Self::Four(_) => 4,
            Self::Five(_) => 5,
            Self::Six(_) => 6,
        }
    }

    /// Returns the one-argument costing pair if this variant is [`Self::One`].
    pub const fn as_one(&self) -> Option<&CostingFun<ModelOneArgument>> {
        match self {
            Self::One(f) => Some(f),
            _ => None,
        }
    }

    /// Returns the two-argument costing pair if this variant is [`Self::Two`].
    pub const fn as_two(&self) -> Option<&CostingFun<ModelTwoArguments>> {
        match self {
            Self::Two(f) => Some(f),
            _ => None,
        }
    }

    /// Returns the three-argument costing pair if this variant is [`Self::Three`].
    pub const fn as_three(&self) -> Option<&CostingFun<ModelThreeArguments>> {
        match self {
            Self::Three(f) => Some(f),
            _ => None,
        }
    }

    /// Returns the four-argument costing pair if this variant is [`Self::Four`].
    pub const fn as_four(&self) -> Option<&CostingFun<ModelFourArguments>> {
        match self {
            Self::Four(f) => Some(f),
            _ => None,
        }
    }

    /// Returns the five-argument costing pair if this variant is [`Self::Five`].
    pub const fn as_five(&self) -> Option<&CostingFun<ModelFiveArguments>> {
        match self {
            Self::Five(f) => Some(f),
            _ => None,
        }
    }

    /// Returns the six-argument costing pair if this variant is [`Self::Six`].
    pub const fn as_six(&self) -> Option<&CostingFun<ModelSixArguments>> {
        match self {
            Self::Six(f) => Some(f),
            _ => None,
        }
    }
}

/// Table mapping every [`DefaultFunction`] to its optional CPU and memory costing pair.
///
/// Builtins whose parameters were absent when constructing the table hold `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinCosts {
    entries: Box<[Option<BuiltinCostingFun>; DefaultFunction::ALL.len()]>,
}

impl BuiltinCosts {
    /// Creates an empty table where every builtin has no costing entry.
    pub fn empty() -> Self {
        Self {
            entries: Box::new(std::array::from_fn(|_| None)),
        }
    }

    /// Creates a table charging `1` CPU and `0` memory for every builtin (`unitCostBuiltinCostModel`).
    pub fn unit() -> Self {
        let entries = Box::new(std::array::from_fn(|idx| {
            let fun = DefaultFunction::ALL[idx];
            let entry = match fun.arity() {
                1 => BuiltinCostingFun::One(CostingFun::new(
                    ModelOneArgument::ConstantCost(1),
                    ModelOneArgument::ConstantCost(0),
                )),
                2 => BuiltinCostingFun::Two(CostingFun::new(
                    ModelTwoArguments::ConstantCost(1),
                    ModelTwoArguments::ConstantCost(0),
                )),
                3 => BuiltinCostingFun::Three(CostingFun::new(
                    ModelThreeArguments::ConstantCost(1),
                    ModelThreeArguments::ConstantCost(0),
                )),
                4 => BuiltinCostingFun::Four(CostingFun::new(
                    ModelFourArguments::ConstantCost(1),
                    ModelFourArguments::ConstantCost(0),
                )),
                5 => BuiltinCostingFun::Five(CostingFun::new(
                    ModelFiveArguments::ConstantCost(1),
                    ModelFiveArguments::ConstantCost(0),
                )),
                6 => BuiltinCostingFun::Six(CostingFun::new(
                    ModelSixArguments::ConstantCost(1),
                    ModelSixArguments::ConstantCost(0),
                )),
                other => unreachable!("unsupported builtin arity {other}"),
            };
            Some(entry)
        }));
        Self { entries }
    }

    /// Builds a table from named builtin parameters for the given costing-shape `variant`.
    ///
    /// Unknown parameter names fail with [`CostModelError::UnknownParameter`]. Any builtin with
    /// one or more missing parameters is left as `None`.
    pub fn from_named_params<'a>(
        variant: CostModelVariant,
        params: impl IntoIterator<Item = (&'a str, i64)>,
    ) -> Result<Self, CostModelError> {
        let mut src = MapSource(
            params
                .into_iter()
                .map(|(name, value)| (name, (value, false)))
                .collect(),
        );

        let mut table = Self::empty();
        for &fun in DefaultFunction::ALL {
            let spec = builtin_spec(variant, fun);
            let name = fun.name();
            let cpu_prefix = format!("{name}-cpu-arguments");
            let mem_prefix = format!("{name}-memory-arguments");
            table.entries[usize::from(fun.tag())] =
                build_entry(spec, &cpu_prefix, &mem_prefix, &mut src);
        }

        if let Some(unknown) = src
            .0
            .iter()
            .filter_map(|(&k, &(_, consumed))| (!consumed).then_some(k))
            .min()
        {
            return Err(CostModelError::UnknownParameter(unknown.to_owned()));
        }

        Ok(table)
    }

    /// Returns all valid named builtin parameter keys for `variant`.
    pub fn param_names(variant: CostModelVariant) -> Vec<String> {
        let mut collector = NameCollector(Vec::new());
        for &fun in DefaultFunction::ALL {
            let spec = builtin_spec(variant, fun);
            let name = fun.name();
            let cpu_prefix = format!("{name}-cpu-arguments");
            let mem_prefix = format!("{name}-memory-arguments");
            let _ = build_entry(spec, &cpu_prefix, &mem_prefix, &mut collector);
        }
        collector.0
    }

    /// Returns `true` if every [`DefaultFunction`] has a costing entry.
    pub fn is_complete(&self) -> bool {
        self.entries.iter().all(Option::is_some)
    }

    /// Returns the costing entry for `fun`, if present.
    #[inline]
    pub fn get(&self, fun: DefaultFunction) -> Option<&BuiltinCostingFun> {
        self.entries[usize::from(fun.tag())].as_ref()
    }

    /// Sets or clears the costing entry for `fun`, validating that its arity matches `fun.arity()`.
    pub fn set(
        &mut self,
        fun: DefaultFunction,
        cost: Option<BuiltinCostingFun>,
    ) -> Result<(), CostModelError> {
        if let Some(ref entry) = cost {
            let expected = fun.arity();
            let actual = entry.arity();
            if expected != actual {
                return Err(CostModelError::ArityMismatch {
                    fun,
                    expected,
                    actual,
                });
            }
        }
        self.entries[usize::from(fun.tag())] = cost;
        Ok(())
    }

    /// Returns the one-argument costing function for `fun`, if present and arity 1.
    #[inline]
    pub fn get_one(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelOneArgument>> {
        self.get(fun).and_then(BuiltinCostingFun::as_one)
    }

    /// Returns the two-argument costing function for `fun`, if present and arity 2.
    #[inline]
    pub fn get_two(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelTwoArguments>> {
        self.get(fun).and_then(BuiltinCostingFun::as_two)
    }

    /// Returns the three-argument costing function for `fun`, if present and arity 3.
    #[inline]
    pub fn get_three(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelThreeArguments>> {
        self.get(fun).and_then(BuiltinCostingFun::as_three)
    }

    /// Returns the four-argument costing function for `fun`, if present and arity 4.
    #[inline]
    pub fn get_four(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelFourArguments>> {
        self.get(fun).and_then(BuiltinCostingFun::as_four)
    }

    /// Returns the five-argument costing function for `fun`, if present and arity 5.
    #[inline]
    pub fn get_five(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelFiveArguments>> {
        self.get(fun).and_then(BuiltinCostingFun::as_five)
    }

    /// Returns the six-argument costing function for `fun`, if present and arity 6.
    #[inline]
    pub fn get_six(&self, fun: DefaultFunction) -> Option<&CostingFun<ModelSixArguments>> {
        self.get(fun).and_then(BuiltinCostingFun::as_six)
    }

    /// Evaluates a one-argument builtin's cost from a precomputed size `x`, returning `None` if
    /// absent or mismatched.
    ///
    /// The caller has already paid to measure `x`. Prefer [`Self::eval_one_lazy`] when `x` may
    /// require a traversal so constant-cost builtins skip measurement.
    #[inline]
    pub fn eval_one(&self, fun: DefaultFunction, x: i64) -> Option<ExBudget> {
        self.get_one(fun).map(|f| f.eval(x))
    }

    /// Evaluates a one-argument builtin's cost lazily, measuring `x` only if required by the
    /// CPU or memory shape. Returns `None` if absent or mismatched.
    #[inline]
    pub fn eval_one_lazy(&self, fun: DefaultFunction, x: impl ExMemoryUsage) -> Option<ExBudget> {
        self.get_one(fun).map(|f| f.eval_lazy(x))
    }

    #[inline]
    pub(crate) fn eval_one_lazy_bounded(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        limit: Option<(i128, i128)>,
    ) -> Option<ExBudget> {
        self.get_one(fun).map(|f| f.eval_lazy_bounded(x, limit))
    }

    /// Evaluates a two-argument builtin's cost from precomputed sizes `(x, y)`, returning `None`
    /// if absent or mismatched.
    ///
    /// The caller has already paid to measure both arguments. Prefer [`Self::eval_two_lazy`] so
    /// unused arguments are skipped and `MinSize` or diagonal shapes bound traversal to the
    /// smaller argument.
    #[inline]
    pub fn eval_two(&self, fun: DefaultFunction, x: i64, y: i64) -> Option<ExBudget> {
        self.get_two(fun).map(|f| f.eval(x, y))
    }

    /// Evaluates a two-argument builtin's cost lazily, skipping unused arguments and bounding
    /// `MinSize` and diagonal comparisons to the smaller argument. Returns `None` if absent or
    /// mismatched.
    #[inline]
    pub fn eval_two_lazy(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
    ) -> Option<ExBudget> {
        self.get_two(fun).map(|f| f.eval_lazy(x, y))
    }

    #[inline]
    pub(crate) fn eval_two_lazy_bounded(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        limit: Option<(i128, i128)>,
    ) -> Option<ExBudget> {
        self.get_two(fun).map(|f| f.eval_lazy_bounded(x, y, limit))
    }

    /// Evaluates a three-argument builtin's cost from precomputed sizes `(x, y, z)`, returning
    /// `None` if absent or mismatched.
    ///
    /// The caller has already paid to measure all three arguments. Prefer
    /// [`Self::eval_three_lazy`] when any argument may require a traversal.
    #[inline]
    pub fn eval_three(&self, fun: DefaultFunction, x: i64, y: i64, z: i64) -> Option<ExBudget> {
        self.get_three(fun).map(|f| f.eval(x, y, z))
    }

    /// Evaluates a three-argument builtin's cost lazily, measuring only the arguments used by
    /// the CPU or memory shape. Returns `None` if absent or mismatched.
    #[inline]
    pub fn eval_three_lazy(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
    ) -> Option<ExBudget> {
        self.get_three(fun).map(|f| f.eval_lazy(x, y, z))
    }

    /// Evaluates a four-argument builtin's cost from precomputed sizes `(x, y, z, u)`, returning
    /// `None` if absent or mismatched.
    ///
    /// The caller has already paid to measure all four arguments. Prefer
    /// [`Self::eval_four_lazy`] when any argument may require a traversal.
    #[inline]
    pub fn eval_four(
        &self,
        fun: DefaultFunction,
        x: i64,
        y: i64,
        z: i64,
        u: i64,
    ) -> Option<ExBudget> {
        self.get_four(fun).map(|f| f.eval(x, y, z, u))
    }

    /// Evaluates a four-argument builtin's cost lazily, measuring only the arguments used by the
    /// CPU or memory shape. Returns `None` if absent or mismatched.
    #[inline]
    pub fn eval_four_lazy(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
    ) -> Option<ExBudget> {
        self.get_four(fun).map(|f| f.eval_lazy(x, y, z, u))
    }

    /// Evaluates a six-argument builtin's cost from precomputed sizes, returning `None` if
    /// absent or mismatched.
    ///
    /// The caller has already paid to measure all six arguments. Prefer [`Self::eval_six_lazy`]
    /// to skip measurement on constant-cost builtins.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn eval_six(
        &self,
        fun: DefaultFunction,
        x: i64,
        y: i64,
        z: i64,
        u: i64,
        v: i64,
        w: i64,
    ) -> Option<ExBudget> {
        self.get_six(fun).map(|f| f.eval(x, y, z, u, v, w))
    }

    /// Evaluates a six-argument builtin's cost lazily without measuring unused arguments.
    /// Returns `None` if absent or mismatched.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn eval_six_lazy(
        &self,
        fun: DefaultFunction,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
        v: impl ExMemoryUsage,
        w: impl ExMemoryUsage,
    ) -> Option<ExBudget> {
        self.get_six(fun).map(|f| f.eval_lazy(x, y, z, u, v, w))
    }
}

trait ParamSource {
    fn take(&mut self, key: &str) -> Option<i64>;

    fn field(&mut self, prefix: &str, field: &str) -> Option<i64> {
        let key = format!("{prefix}-{field}");
        self.take(&key)
    }

    fn nested_prefix<'a>(&mut self, prefix: &'a str) -> Cow<'a, str> {
        Cow::Owned(format!("{prefix}-model-arguments"))
    }
}

struct PositionalSource<'a> {
    values: &'a [i64],
    indices: &'a [Option<usize>],
    cursor: usize,
}

impl ParamSource for PositionalSource<'_> {
    #[inline]
    fn take(&mut self, _key: &str) -> Option<i64> {
        let idx = self.indices[self.cursor];
        self.cursor += 1;
        idx.and_then(|i| self.values.get(i).copied())
    }

    #[inline]
    fn field(&mut self, _prefix: &str, _field: &str) -> Option<i64> {
        self.take("")
    }

    #[inline]
    fn nested_prefix<'a>(&mut self, _prefix: &'a str) -> Cow<'a, str> {
        Cow::Borrowed("")
    }
}

pub(crate) struct BuiltinLedgerLayout {
    indices: Vec<Option<usize>>,
}

impl BuiltinLedgerLayout {
    fn build(language: Language, variant: CostModelVariant) -> Self {
        let positions: HashMap<&'static str, usize> = super::params::param_names(language)
            .iter()
            .enumerate()
            .map(|(i, &name)| (name, i))
            .collect();
        let indices = BuiltinCosts::param_names(variant)
            .into_iter()
            .map(|key| positions.get(key.as_str()).copied())
            .collect();
        Self { indices }
    }

    pub(crate) fn get(language: Language, variant: CostModelVariant) -> &'static Self {
        static LAYOUTS: LazyLock<[[BuiltinLedgerLayout; 5]; 3]> = LazyLock::new(|| {
            let variants = [
                CostModelVariant::A,
                CostModelVariant::B,
                CostModelVariant::C,
                CostModelVariant::D,
                CostModelVariant::E,
            ];
            let langs = [Language::V1, Language::V2, Language::V3];
            std::array::from_fn(|l| {
                std::array::from_fn(|v| BuiltinLedgerLayout::build(langs[l], variants[v]))
            })
        });
        let l = match language {
            Language::V1 => 0,
            Language::V2 => 1,
            Language::V3 => 2,
        };
        let v = match variant {
            CostModelVariant::A => 0,
            CostModelVariant::B => 1,
            CostModelVariant::C => 2,
            CostModelVariant::D => 3,
            CostModelVariant::E => 4,
        };
        &LAYOUTS[l][v]
    }

    pub(crate) fn build_builtins(&self, variant: CostModelVariant, values: &[i64]) -> BuiltinCosts {
        let mut src = PositionalSource {
            values,
            indices: &self.indices,
            cursor: 0,
        };
        let mut table = BuiltinCosts::empty();
        for &fun in DefaultFunction::ALL {
            let spec = builtin_spec(variant, fun);
            table.entries[usize::from(fun.tag())] = build_entry(spec, "", "", &mut src);
        }
        debug_assert_eq!(src.cursor, self.indices.len());
        table
    }
}

struct MapSource<'a>(HashMap<&'a str, (i64, bool)>);

impl ParamSource for MapSource<'_> {
    fn take(&mut self, key: &str) -> Option<i64> {
        let entry = self.0.get_mut(key)?;
        entry.1 = true;
        Some(entry.0)
    }
}

struct NameCollector(Vec<String>);

impl ParamSource for NameCollector {
    fn take(&mut self, key: &str) -> Option<i64> {
        self.0.push(key.to_owned());
        None
    }
}

#[derive(Clone, Copy)]
enum S1 {
    Constant,
    LinearInX,
    QuadraticInX,
}

#[derive(Clone, Copy)]
enum S2 {
    Constant,
    LinearInX,
    LinearInY,
    LinearInY2,
    LinearInXAndY,
    AddedSizes,
    SubtractedSizes,
    MultipliedSizes,
    MinSize,
    MaxSize,
    LinearOnDiagonal,
    ConstAboveDiagonal(&'static S2),
    AboveAndBelowDiagonal(&'static S2),
    QuadraticInY,
    QuadraticInXAndY,
    WithInteractionInXAndY,
}

#[derive(Clone, Copy)]
enum S3 {
    Constant,
    LinearInX,
    LinearInY,
    LinearInZ,
    QuadraticInZ,
    LiteralInYOrLinearInZ,
    LinearInMaxYZ,
    LinearInYAndZ,
    ExpModCost,
}

#[derive(Clone, Copy)]
enum S4 {
    LinearInU,
}

#[derive(Clone, Copy)]
enum S6 {
    Constant,
}

#[derive(Clone, Copy)]
enum BuiltinSpec {
    One(S1, S1),
    Two(S2, S2),
    Three(S3, S3),
    Four(S4, S4),
    Six(S6, S6),
}

const S2_MULTIPLIED: S2 = S2::MultipliedSizes;
const S2_QUADRATIC_XY: S2 = S2::QuadraticInXAndY;
const S2_LINEAR_XY: S2 = S2::LinearInXAndY;

fn builtin_spec(variant: CostModelVariant, fun: DefaultFunction) -> BuiltinSpec {
    use BuiltinSpec::*;
    use CostModelVariant as V;
    use DefaultFunction as F;

    match fun {
        // Variant-dependent shapes (the 6 builtins differing across A..E).
        F::MultiplyInteger => match variant {
            V::A => Two(S2::AddedSizes, S2::AddedSizes),
            V::B | V::C | V::D | V::E => Two(S2::MultipliedSizes, S2::AddedSizes),
        },
        F::VerifyEd25519Signature => match variant {
            V::A => Three(S3::LinearInZ, S3::Constant),
            V::B | V::C | V::D | V::E => Three(S3::LinearInY, S3::Constant),
        },
        F::DivideInteger => match variant {
            V::A | V::B => Two(S2::ConstAboveDiagonal(&S2_MULTIPLIED), S2::SubtractedSizes),
            V::C => Two(
                S2::ConstAboveDiagonal(&S2_QUADRATIC_XY),
                S2::SubtractedSizes,
            ),
            V::D => Two(
                S2::AboveAndBelowDiagonal(&S2_MULTIPLIED),
                S2::SubtractedSizes,
            ),
            V::E => Two(
                S2::AboveAndBelowDiagonal(&S2_QUADRATIC_XY),
                S2::SubtractedSizes,
            ),
        },
        F::QuotientInteger => match variant {
            V::A | V::B | V::D => Two(S2::ConstAboveDiagonal(&S2_MULTIPLIED), S2::SubtractedSizes),
            V::C | V::E => Two(
                S2::ConstAboveDiagonal(&S2_QUADRATIC_XY),
                S2::SubtractedSizes,
            ),
        },
        F::RemainderInteger => match variant {
            V::A | V::B => Two(S2::ConstAboveDiagonal(&S2_MULTIPLIED), S2::SubtractedSizes),
            V::C | V::E => Two(S2::ConstAboveDiagonal(&S2_QUADRATIC_XY), S2::LinearInY),
            V::D => Two(S2::ConstAboveDiagonal(&S2_MULTIPLIED), S2::LinearInY2),
        },
        F::ModInteger => match variant {
            V::A | V::B => Two(S2::ConstAboveDiagonal(&S2_MULTIPLIED), S2::SubtractedSizes),
            V::C => Two(S2::ConstAboveDiagonal(&S2_QUADRATIC_XY), S2::LinearInY),
            V::D => Two(S2::AboveAndBelowDiagonal(&S2_MULTIPLIED), S2::LinearInY2),
            V::E => Two(S2::AboveAndBelowDiagonal(&S2_QUADRATIC_XY), S2::LinearInY),
        },

        // Integers
        F::AddInteger | F::SubtractInteger => Two(S2::MaxSize, S2::MaxSize),
        F::EqualsInteger | F::LessThanInteger | F::LessThanEqualsInteger => {
            Two(S2::MinSize, S2::Constant)
        }

        // Bytestrings
        F::AppendByteString => Two(S2::AddedSizes, S2::AddedSizes),
        F::ConsByteString => Two(S2::LinearInY, S2::AddedSizes),
        F::SliceByteString => Three(S3::LinearInZ, S3::LinearInZ),
        F::LengthOfByteString => One(S1::Constant, S1::Constant),
        F::IndexByteString => Two(S2::Constant, S2::Constant),
        F::EqualsByteString => Two(S2::LinearOnDiagonal, S2::Constant),
        F::LessThanByteString | F::LessThanEqualsByteString => Two(S2::MinSize, S2::Constant),

        // Cryptography and hashes
        F::Sha2_256 | F::Sha3_256 | F::Blake2b256 | F::Keccak256 | F::Blake2b224 | F::Ripemd160 => {
            One(S1::LinearInX, S1::Constant)
        }
        F::VerifyEcdsaSecp256k1Signature => Three(S3::Constant, S3::Constant),
        F::VerifySchnorrSecp256k1Signature => Three(S3::LinearInY, S3::Constant),

        // Strings
        F::AppendString => Two(S2::AddedSizes, S2::AddedSizes),
        F::EqualsString => Two(S2::LinearOnDiagonal, S2::Constant),
        F::EncodeUtf8 | F::DecodeUtf8 => One(S1::LinearInX, S1::LinearInX),

        // Bool, Unit, Tracing, Pairs, Lists
        F::IfThenElse | F::ChooseList => Three(S3::Constant, S3::Constant),
        F::ChooseUnit | F::Trace | F::MkCons => Two(S2::Constant, S2::Constant),
        F::FstPair | F::SndPair | F::HeadList | F::TailList | F::NullList => {
            One(S1::Constant, S1::Constant)
        }

        // Data
        F::ChooseData => Six(S6::Constant, S6::Constant),
        F::ConstrData | F::MkPairData => Two(S2::Constant, S2::Constant),
        F::MapData
        | F::ListData
        | F::IData
        | F::BData
        | F::UnConstrData
        | F::UnMapData
        | F::UnListData
        | F::UnIData
        | F::UnBData
        | F::MkNilData
        | F::MkNilPairData => One(S1::Constant, S1::Constant),
        F::EqualsData => Two(S2::MinSize, S2::Constant),
        F::SerialiseData => One(S1::LinearInX, S1::LinearInX),

        // BLS12-381
        F::Bls12_381G1Add
        | F::Bls12_381G1Equal
        | F::Bls12_381G2Add
        | F::Bls12_381G2Equal
        | F::Bls12_381MillerLoop
        | F::Bls12_381MulMlResult
        | F::Bls12_381FinalVerify => Two(S2::Constant, S2::Constant),
        F::Bls12_381G1Neg
        | F::Bls12_381G1Compress
        | F::Bls12_381G1Uncompress
        | F::Bls12_381G2Neg
        | F::Bls12_381G2Compress
        | F::Bls12_381G2Uncompress => One(S1::Constant, S1::Constant),
        F::Bls12_381G1ScalarMul
        | F::Bls12_381G1HashToGroup
        | F::Bls12_381G1MultiScalarMul
        | F::Bls12_381G2ScalarMul
        | F::Bls12_381G2HashToGroup
        | F::Bls12_381G2MultiScalarMul => Two(S2::LinearInX, S2::Constant),

        // Bitwise and integer/bytestring conversions
        F::IntegerToByteString => Three(S3::QuadraticInZ, S3::LiteralInYOrLinearInZ),
        F::ByteStringToInteger => Two(S2::QuadraticInY, S2::LinearInY),
        F::AndByteString | F::OrByteString | F::XorByteString => {
            Three(S3::LinearInYAndZ, S3::LinearInMaxYZ)
        }
        F::ComplementByteString => One(S1::LinearInX, S1::LinearInX),
        F::ReadBit => Two(S2::Constant, S2::Constant),
        F::WriteBits => Three(S3::LinearInY, S3::LinearInX),
        F::ReplicateByte | F::ShiftByteString | F::RotateByteString => {
            Two(S2::LinearInX, S2::LinearInX)
        }
        F::CountSetBits | F::FindFirstSetBit => One(S1::LinearInX, S1::Constant),

        // Batch 6: ExpMod, DropList, Arrays, Values
        F::ExpModInteger => Three(S3::ExpModCost, S3::LinearInZ),
        F::DropList => Two(S2::LinearInX, S2::Constant),
        F::LengthOfArray => One(S1::Constant, S1::Constant),
        F::ListToArray => One(S1::LinearInX, S1::LinearInX),
        F::IndexArray => Two(S2::Constant, S2::Constant),
        F::InsertCoin => Four(S4::LinearInU, S4::LinearInU),
        F::LookupCoin => Three(S3::LinearInZ, S3::Constant),
        F::UnionValue => Two(S2::WithInteractionInXAndY, S2::AddedSizes),
        F::ValueContains => Two(S2::ConstAboveDiagonal(&S2_LINEAR_XY), S2::Constant),
        F::ValueData => One(S1::LinearInX, S1::LinearInX),
        F::UnValueData => One(S1::QuadraticInX, S1::LinearInX),
        F::ScaleValue => Two(S2::LinearInY, S2::LinearInY),

        // Batch 7: MultiIndexArray and Value policies
        F::MultiIndexArray => Two(S2::QuadraticInY, S2::LinearInY),
        F::Policies => One(S1::LinearInX, S1::LinearInX),
        F::AssetCount => One(S1::Constant, S1::Constant),
        F::KeepPolicies | F::DropPolicies => Two(S2::MultipliedSizes, S2::MultipliedSizes),
    }
}

fn parse_linear1(src: &mut impl ParamSource, p: &str) -> Option<OneVariableLinear> {
    let intercept = src.field(p, "intercept");
    let slope = src.field(p, "slope");
    Some(OneVariableLinear {
        intercept: intercept?,
        slope: slope?,
    })
}

fn parse_linear2(src: &mut impl ParamSource, p: &str) -> Option<TwoVariableLinear> {
    let intercept = src.field(p, "intercept");
    let slope1 = src.field(p, "slope1");
    let slope2 = src.field(p, "slope2");
    Some(TwoVariableLinear {
        intercept: intercept?,
        slope1: slope1?,
        slope2: slope2?,
    })
}

fn parse_quad1(src: &mut impl ParamSource, p: &str) -> Option<OneVariableQuadratic> {
    let c0 = src.field(p, "c0");
    let c1 = src.field(p, "c1");
    let c2 = src.field(p, "c2");
    Some(OneVariableQuadratic {
        c0: c0?,
        c1: c1?,
        c2: c2?,
    })
}

fn parse_quad2(src: &mut impl ParamSource, p: &str) -> Option<TwoVariableQuadratic> {
    let minimum = src.field(p, "minimum");
    let c00 = src.field(p, "c00");
    let c10 = src.field(p, "c10");
    let c01 = src.field(p, "c01");
    let c20 = src.field(p, "c20");
    let c11 = src.field(p, "c11");
    let c02 = src.field(p, "c02");
    Some(TwoVariableQuadratic {
        minimum: minimum?,
        c00: c00?,
        c10: c10?,
        c01: c01?,
        c20: c20?,
        c11: c11?,
        c02: c02?,
    })
}

fn parse_subtracted(src: &mut impl ParamSource, p: &str) -> Option<SubtractedSizes> {
    let intercept = src.field(p, "intercept");
    let slope = src.field(p, "slope");
    let minimum = src.field(p, "minimum");
    Some(SubtractedSizes {
        intercept: intercept?,
        slope: slope?,
        minimum: minimum?,
    })
}

fn parse_s1(shape: S1, p: &str, src: &mut impl ParamSource) -> Option<ModelOneArgument> {
    match shape {
        S1::Constant => src.take(p).map(ModelOneArgument::ConstantCost),
        S1::LinearInX => parse_linear1(src, p).map(ModelOneArgument::LinearInX),
        S1::QuadraticInX => parse_quad1(src, p).map(ModelOneArgument::QuadraticInX),
    }
}

fn parse_s2(shape: S2, p: &str, src: &mut impl ParamSource) -> Option<ModelTwoArguments> {
    match shape {
        S2::Constant => src.take(p).map(ModelTwoArguments::ConstantCost),
        S2::LinearInX => parse_linear1(src, p).map(ModelTwoArguments::LinearInX),
        S2::LinearInY => parse_linear1(src, p).map(ModelTwoArguments::LinearInY),
        S2::LinearInY2 => parse_subtracted(src, p).map(ModelTwoArguments::LinearInY2),
        S2::LinearInXAndY => parse_linear2(src, p).map(ModelTwoArguments::LinearInXAndY),
        S2::AddedSizes => parse_linear1(src, p).map(ModelTwoArguments::AddedSizes),
        S2::SubtractedSizes => parse_subtracted(src, p).map(ModelTwoArguments::SubtractedSizes),
        S2::MultipliedSizes => parse_linear1(src, p).map(ModelTwoArguments::MultipliedSizes),
        S2::MinSize => parse_linear1(src, p).map(ModelTwoArguments::MinSize),
        S2::MaxSize => parse_linear1(src, p).map(ModelTwoArguments::MaxSize),
        S2::LinearOnDiagonal => {
            let constant = src.field(p, "constant");
            let intercept = src.field(p, "intercept");
            let slope = src.field(p, "slope");
            Some(ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
                constant: constant?,
                intercept: intercept?,
                slope: slope?,
            }))
        }
        S2::ConstAboveDiagonal(inner) => {
            let constant = src.field(p, "constant");
            let nested_prefix = src.nested_prefix(p);
            let model = parse_s2(*inner, &nested_prefix, src);
            Some(ModelTwoArguments::ConstAboveDiagonal(
                ConstantOrTwoArguments {
                    constant: constant?,
                    model: Box::new(model?),
                },
            ))
        }
        S2::AboveAndBelowDiagonal(inner) => {
            let constant = src.field(p, "constant");
            let nested_prefix = src.nested_prefix(p);
            let model = parse_s2(*inner, &nested_prefix, src);
            Some(ModelTwoArguments::AboveAndBelowDiagonal(
                ConstantOrTwoArguments {
                    constant: constant?,
                    model: Box::new(model?),
                },
            ))
        }
        S2::QuadraticInY => parse_quad1(src, p).map(ModelTwoArguments::QuadraticInY),
        S2::QuadraticInXAndY => parse_quad2(src, p).map(ModelTwoArguments::QuadraticInXAndY),
        S2::WithInteractionInXAndY => {
            let c00 = src.field(p, "c00");
            let c10 = src.field(p, "c10");
            let c01 = src.field(p, "c01");
            let c11 = src.field(p, "c11");
            Some(ModelTwoArguments::WithInteractionInXAndY(
                TwoVariableWithInteraction {
                    c00: c00?,
                    c10: c10?,
                    c01: c01?,
                    c11: c11?,
                },
            ))
        }
    }
}

fn parse_s3(shape: S3, p: &str, src: &mut impl ParamSource) -> Option<ModelThreeArguments> {
    match shape {
        S3::Constant => src.take(p).map(ModelThreeArguments::ConstantCost),
        S3::LinearInX => parse_linear1(src, p).map(ModelThreeArguments::LinearInX),
        S3::LinearInY => parse_linear1(src, p).map(ModelThreeArguments::LinearInY),
        S3::LinearInZ => parse_linear1(src, p).map(ModelThreeArguments::LinearInZ),
        S3::QuadraticInZ => parse_quad1(src, p).map(ModelThreeArguments::QuadraticInZ),
        S3::LiteralInYOrLinearInZ => {
            parse_linear1(src, p).map(ModelThreeArguments::LiteralInYOrLinearInZ)
        }
        S3::LinearInMaxYZ => parse_linear1(src, p).map(ModelThreeArguments::LinearInMaxYZ),
        S3::LinearInYAndZ => parse_linear2(src, p).map(ModelThreeArguments::LinearInYAndZ),
        S3::ExpModCost => {
            let coefficient00 = src.field(p, "coefficient00");
            let coefficient11 = src.field(p, "coefficient11");
            let coefficient12 = src.field(p, "coefficient12");
            Some(ModelThreeArguments::ExpModCost(ExpModCosting {
                coefficient00: coefficient00?,
                coefficient11: coefficient11?,
                coefficient12: coefficient12?,
            }))
        }
    }
}

fn parse_s4(shape: S4, p: &str, src: &mut impl ParamSource) -> Option<ModelFourArguments> {
    match shape {
        S4::LinearInU => parse_linear1(src, p).map(ModelFourArguments::LinearInU),
    }
}

fn parse_s6(shape: S6, p: &str, src: &mut impl ParamSource) -> Option<ModelSixArguments> {
    match shape {
        S6::Constant => src.take(p).map(ModelSixArguments::ConstantCost),
    }
}

fn build_entry(
    spec: BuiltinSpec,
    cpu_p: &str,
    mem_p: &str,
    src: &mut impl ParamSource,
) -> Option<BuiltinCostingFun> {
    match spec {
        BuiltinSpec::One(c, m) => {
            let cpu = parse_s1(c, cpu_p, src);
            let mem = parse_s1(m, mem_p, src);
            Some(BuiltinCostingFun::One(CostingFun::new(cpu?, mem?)))
        }
        BuiltinSpec::Two(c, m) => {
            let cpu = parse_s2(c, cpu_p, src);
            let mem = parse_s2(m, mem_p, src);
            Some(BuiltinCostingFun::Two(CostingFun::new(cpu?, mem?)))
        }
        BuiltinSpec::Three(c, m) => {
            let cpu = parse_s3(c, cpu_p, src);
            let mem = parse_s3(m, mem_p, src);
            Some(BuiltinCostingFun::Three(CostingFun::new(cpu?, mem?)))
        }
        BuiltinSpec::Four(c, m) => {
            let cpu = parse_s4(c, cpu_p, src);
            let mem = parse_s4(m, mem_p, src);
            Some(BuiltinCostingFun::Four(CostingFun::new(cpu?, mem?)))
        }
        BuiltinSpec::Six(c, m) => {
            let cpu = parse_s6(c, cpu_p, src);
            let mem = parse_s6(m, mem_p, src);
            Some(BuiltinCostingFun::Six(CostingFun::new(cpu?, mem?)))
        }
    }
}
