//! Built-in function runtime table and execution context seam.
//!
//! Each [`DefaultFunction`] maps to one [`BuiltinFn`] entry in [`BUILTIN_TABLE`]
//! indexed by its 7-bit flat tag (`DefaultFunction::tag`).

use crate::uplc::DefaultFunction;
use crate::uplc::cost::{BuiltinCosts, CostModel, ExBudget, SemanticsVariant};

use super::{BudgetTracker, CekValue, MachineError};

/// Execution context passed to every built-in function implementation.
pub struct BuiltinContext<'a> {
    costs: &'a CostModel,
    budget: &'a mut BudgetTracker,
    logs: &'a mut Vec<String>,
}

impl<'a> BuiltinContext<'a> {
    pub(super) fn new(
        costs: &'a CostModel,
        budget: &'a mut BudgetTracker,
        logs: &'a mut Vec<String>,
    ) -> Self {
        Self {
            costs,
            budget,
            logs,
        }
    }

    /// Returns the built-in costing table.
    pub fn builtin_costs(&self) -> &'a BuiltinCosts {
        &self.costs.builtins
    }

    /// Returns the active built-in semantics variant.
    pub fn semantics(&self) -> SemanticsVariant {
        self.costs.semantics
    }

    /// Returns the active cost model.
    pub fn cost_model(&self) -> &'a CostModel {
        self.costs
    }

    /// Charges `cost` against the remaining execution budget, returning
    /// [`MachineError::OutOfBudget`] if either counter drops below zero.
    pub fn spend(&mut self, cost: ExBudget) -> Result<(), MachineError> {
        self.budget.spend(cost)
    }

    /// Appends a message to the script's trace log.
    pub fn log(&mut self, message: impl Into<String>) {
        self.logs.push(message.into());
    }
}

/// Signature of a built-in function implementation registered in [`BUILTIN_TABLE`].
///
/// Invoked only once the builtin has received its exact `force_count()` forces
/// and `arity()` value arguments in application order.
pub type BuiltinFn = fn(&mut BuiltinContext<'_>, Vec<CekValue>) -> Result<CekValue, MachineError>;

/// Dispatch table of built-in functions indexed by `DefaultFunction::tag()`.
pub type BuiltinTable = [BuiltinFn; DefaultFunction::ALL.len()];

fn unimplemented_builtin<const TAG: u8>(
    _ctx: &mut BuiltinContext<'_>,
    _args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::try_from(TAG).expect("valid DefaultFunction tag");
    Err(MachineError::BuiltinNotImplemented(fun))
}

/// Default built-in function dispatch table indexed by `DefaultFunction::tag()`.
pub const BUILTIN_TABLE: BuiltinTable = [
    // Batch 1: Integers (0..=9)
    unimplemented_builtin::<{ DefaultFunction::AddInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::SubtractInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MultiplyInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::DivideInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::QuotientInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::RemainderInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ModInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::EqualsInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LessThanInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LessThanEqualsInteger as u8 }>,
    // Batch 1: Bytestrings (10..=17)
    unimplemented_builtin::<{ DefaultFunction::AppendByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ConsByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::SliceByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LengthOfByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::IndexByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::EqualsByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LessThanByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LessThanEqualsByteString as u8 }>,
    // Batch 1: Cryptography and hashes (18..=21)
    unimplemented_builtin::<{ DefaultFunction::Sha2_256 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Sha3_256 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Blake2b256 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::VerifyEd25519Signature as u8 }>,
    // Batch 1: Strings (22..=25)
    unimplemented_builtin::<{ DefaultFunction::AppendString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::EqualsString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::EncodeUtf8 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::DecodeUtf8 as u8 }>,
    // Batch 1: Bool, Unit, Tracing (26..=28)
    unimplemented_builtin::<{ DefaultFunction::IfThenElse as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ChooseUnit as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Trace as u8 }>,
    // Batch 1: Pairs (29..=30)
    unimplemented_builtin::<{ DefaultFunction::FstPair as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::SndPair as u8 }>,
    // Batch 1: Lists (31..=35)
    unimplemented_builtin::<{ DefaultFunction::ChooseList as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MkCons as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::HeadList as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::TailList as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::NullList as u8 }>,
    // Batch 1: Data (36..=50)
    unimplemented_builtin::<{ DefaultFunction::ChooseData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ConstrData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MapData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ListData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::IData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::BData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnConstrData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnMapData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnListData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnIData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnBData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::EqualsData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MkPairData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MkNilData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::MkNilPairData as u8 }>,
    // Batch 2 (51)
    unimplemented_builtin::<{ DefaultFunction::SerialiseData as u8 }>,
    // Batch 3: Secp256k1 (52..=53)
    unimplemented_builtin::<{ DefaultFunction::VerifyEcdsaSecp256k1Signature as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::VerifySchnorrSecp256k1Signature as u8 }>,
    // Batch 4: BLS12-381 G1 (54..=60)
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1Add as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1Neg as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1ScalarMul as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1Equal as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1Compress as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1Uncompress as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1HashToGroup as u8 }>,
    // Batch 4: BLS12-381 G2 (61..=67)
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2Add as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2Neg as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2ScalarMul as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2Equal as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2Compress as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2Uncompress as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2HashToGroup as u8 }>,
    // Batch 4: BLS12-381 Pairing (68..=70)
    unimplemented_builtin::<{ DefaultFunction::Bls12_381MillerLoop as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381MulMlResult as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381FinalVerify as u8 }>,
    // Batch 4: Additional hashes and conversions (71..=74)
    unimplemented_builtin::<{ DefaultFunction::Keccak256 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Blake2b224 as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::IntegerToByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ByteStringToInteger as u8 }>,
    // Batch 5: Logical, bitwise, and RIPEMD-160 (75..=86)
    unimplemented_builtin::<{ DefaultFunction::AndByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::OrByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::XorByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ComplementByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ReadBit as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::WriteBits as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ReplicateByte as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ShiftByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::RotateByteString as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::CountSetBits as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::FindFirstSetBit as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Ripemd160 as u8 }>,
    // Batch 6: ExpMod, DropList, Arrays, BLS MSM, Values (87..=100)
    unimplemented_builtin::<{ DefaultFunction::ExpModInteger as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::DropList as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LengthOfArray as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ListToArray as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::IndexArray as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G1MultiScalarMul as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Bls12_381G2MultiScalarMul as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::InsertCoin as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::LookupCoin as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnionValue as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ValueContains as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ValueData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::UnValueData as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::ScaleValue as u8 }>,
    // Batch 7: MultiIndexArray and Value policy operations (101..=105)
    unimplemented_builtin::<{ DefaultFunction::MultiIndexArray as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::Policies as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::AssetCount as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::KeepPolicies as u8 }>,
    unimplemented_builtin::<{ DefaultFunction::DropPolicies as u8 }>,
];

/// Looks up the runtime function for `fun` in [`BUILTIN_TABLE`].
#[inline]
pub const fn lookup_builtin(fun: DefaultFunction) -> BuiltinFn {
    BUILTIN_TABLE[fun.tag() as usize]
}
