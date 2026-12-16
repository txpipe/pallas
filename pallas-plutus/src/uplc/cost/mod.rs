//! Execution budgeting, per-step machine costs, semantics variants, and cost models.
//!
//! Models `ExBudget`, `CekMachineCosts`, `BuiltinSemanticsVariant`, and `CostModel`
//! from `IntersectMBO/plutus` at tag `1.73.0.0`.

use crate::uplc::{Language, ProtocolVersion};

/// Execution budget in CPU picoseconds and memory 64-bit words (`ExBudget`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ExBudget {
    /// CPU units (picoseconds).
    pub cpu: i64,
    /// Memory units (64-bit machine words).
    pub mem: i64,
}

impl ExBudget {
    /// Zero execution budget.
    pub const ZERO: Self = Self { cpu: 0, mem: 0 };

    /// Maximum representable execution budget (`i64::MAX` for both counters).
    pub const MAX: Self = Self {
        cpu: i64::MAX,
        mem: i64::MAX,
    };

    /// Creates a new execution budget from CPU and memory units.
    #[inline]
    pub const fn new(cpu: i64, mem: i64) -> Self {
        Self { cpu, mem }
    }

    /// Component-wise saturating addition (`ExBudget` `Semigroup`).
    #[inline]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self {
            cpu: self.cpu.saturating_add(rhs.cpu),
            mem: self.mem.saturating_add(rhs.mem),
        }
    }

    /// Component-wise saturating subtraction (`minusExBudget`).
    #[inline]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self {
            cpu: self.cpu.saturating_sub(rhs.cpu),
            mem: self.mem.saturating_sub(rhs.mem),
        }
    }

    /// Component-wise saturating scalar multiplication (`stimes`).
    #[inline]
    pub const fn saturating_mul(self, factor: i64) -> Self {
        Self {
            cpu: self.cpu.saturating_mul(factor),
            mem: self.mem.saturating_mul(factor),
        }
    }
}

/// Per-step execution costs of the CEK machine (`CekMachineCosts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MachineCosts {
    /// General startup overhead (`cekStartupCost`).
    pub startup: ExBudget,
    /// Variable lookup step (`cekVarCost`).
    pub var: ExBudget,
    /// Constant evaluation step (`cekConstCost`).
    pub constant: ExBudget,
    /// Lambda evaluation step (`cekLamCost`).
    pub lam: ExBudget,
    /// Delay evaluation step (`cekDelayCost`).
    pub delay: ExBudget,
    /// Force evaluation step (`cekForceCost`).
    pub force: ExBudget,
    /// Application step (`cekApplyCost`).
    pub apply: ExBudget,
    /// Builtin reference step (`cekBuiltinCost`).
    pub builtin: ExBudget,
    /// Constructor step (`cekConstrCost`, UPLC 1.1.0+).
    pub constr: ExBudget,
    /// Case dispatch step (`cekCaseCost`, UPLC 1.1.0+).
    pub case: ExBudget,
}

impl Default for MachineCosts {
    fn default() -> Self {
        Self {
            startup: ExBudget::MAX,
            var: ExBudget::MAX,
            constant: ExBudget::MAX,
            lam: ExBudget::MAX,
            delay: ExBudget::MAX,
            force: ExBudget::MAX,
            apply: ExBudget::MAX,
            builtin: ExBudget::MAX,
            constr: ExBudget::MAX,
            case: ExBudget::MAX,
        }
    }
}

impl MachineCosts {
    /// Unit machine costs (`unitCekMachineCosts`): `0` for startup, `1` CPU / `0` memory per step.
    pub const fn unit() -> Self {
        let step = ExBudget::new(1, 0);
        Self {
            startup: ExBudget::ZERO,
            var: step,
            constant: step,
            lam: step,
            delay: step,
            force: step,
            apply: step,
            builtin: step,
            constr: step,
            case: step,
        }
    }
}

/// Built-in function semantics variant (`BuiltinSemanticsVariant DefaultFun`).
///
/// Controls protocol-dependent builtin behaviour and whether `case` on built-in
/// constants (and `data`) is enabled, following
/// `PlutusLedgerApi.Common.ProtocolVersions` and `PlutusLedgerApi.Common.Eval`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SemanticsVariant {
    /// Pre-Conway Plutus V1/V2 (`DefaultFunSemanticsVariantA`).
    A,
    /// Chang/Plomin (PV 9–10) Plutus V1/V2 (`DefaultFunSemanticsVariantB`).
    B,
    /// Chang/Plomin (PV 9–10) Plutus V3 (`DefaultFunSemanticsVariantC`).
    C,
    /// van Rossem (PV 11) Plutus V1/V2 (`DefaultFunSemanticsVariantD`).
    D,
    /// van Rossem (PV 11) Plutus V3 (`DefaultFunSemanticsVariantE`).
    E,
    /// Dijkstra (PV 12+) Plutus V1/V2 (`DefaultFunSemanticsVariantF`).
    F,
    /// Dijkstra (PV 12+) Plutus V3/V4 and conformance default (`DefaultFunSemanticsVariantG`).
    #[default]
    G,
}

impl SemanticsVariant {
    /// Selects the semantics variant for a ledger language and protocol version,
    /// matching `PlutusLedgerApi.V{1,2,3}.EvaluationContext`.
    pub const fn for_language_and_protocol(language: Language, protocol: ProtocolVersion) -> Self {
        match language {
            Language::V1 | Language::V2 => {
                if protocol.major < 9 {
                    Self::A
                } else if protocol.major < 11 {
                    Self::B
                } else if protocol.major < 12 {
                    Self::D
                } else {
                    Self::F
                }
            }
            Language::V3 => {
                if protocol.major < 11 {
                    Self::C
                } else if protocol.major < 12 {
                    Self::E
                } else {
                    Self::G
                }
            }
        }
    }
}

/// Built-in function costing table placeholder filled in by the costing module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuiltinCosts;

impl BuiltinCosts {
    /// Creates a unit built-in costing table.
    pub const fn unit() -> Self {
        Self
    }
}

/// Complete CEK machine cost model and active built-in semantics variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostModel {
    /// Per-step CEK machine costs.
    pub machine: MachineCosts,
    /// Built-in function costing table.
    pub builtins: BuiltinCosts,
    /// Active built-in semantics variant.
    pub semantics: SemanticsVariant,
}

impl CostModel {
    /// Combines machine step costs and a builtin costing table into a [`CostModel`]
    /// using the default (latest) [`SemanticsVariant`].
    pub const fn new(machine: MachineCosts, builtins: BuiltinCosts) -> Self {
        Self {
            machine,
            builtins,
            semantics: SemanticsVariant::G,
        }
    }

    /// Sets the active [`SemanticsVariant`] on this cost model.
    pub const fn with_semantics(mut self, semantics: SemanticsVariant) -> Self {
        self.semantics = semantics;
        self
    }

    /// Creates a unit cost model (`1` CPU and `0` memory per step, latest semantics).
    pub const fn unit() -> Self {
        Self {
            machine: MachineCosts::unit(),
            builtins: BuiltinCosts::unit(),
            semantics: SemanticsVariant::G,
        }
    }
}
