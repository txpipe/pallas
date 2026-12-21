//! Execution budgeting, costing functions, value size measures, semantics variants, and
//! cost models.
//!
//! Models `ExBudget`, `CekMachineCosts`, `BuiltinCostModel`, `CostingFun.Core`,
//! `ExMemoryUsage`, `BuiltinSemanticsVariant`, and `CostModel` from `IntersectMBO/plutus` at
//! tag `1.73.0.0`.

mod builtins;
pub mod function;
pub mod params;
pub mod size;

use std::sync::LazyLock;

use builtins::BuiltinLedgerLayout;
pub use builtins::{BuiltinCostingFun, BuiltinCosts, CostModelVariant};

use crate::uplc::{DefaultFunction, Language, ProtocolVersion};

/// Prefix identifying CEK machine step cost parameters (`cekMachineCostsPrefix`).
const MACHINE_COST_PREFIX: &str = "cek";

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

    /// Builds [`MachineCosts`] from named `cek*` parameters.
    ///
    /// Missing parameters default to `i64::MAX` (matching `tagWithParamNames` padding for
    /// earlier parameter sets that omit `cekConstrCost` and `cekCaseCost`). Unknown parameter
    /// names fail with [`CostModelError::UnknownParameter`].
    pub fn from_named_params<'a>(
        params: impl IntoIterator<Item = (&'a str, i64)>,
    ) -> Result<Self, CostModelError> {
        let mut costs = Self::default();
        for (name, value) in params {
            match name {
                "cekStartupCost-exBudgetCPU" => costs.startup.cpu = value,
                "cekStartupCost-exBudgetMemory" => costs.startup.mem = value,
                "cekVarCost-exBudgetCPU" => costs.var.cpu = value,
                "cekVarCost-exBudgetMemory" => costs.var.mem = value,
                "cekConstCost-exBudgetCPU" => costs.constant.cpu = value,
                "cekConstCost-exBudgetMemory" => costs.constant.mem = value,
                "cekLamCost-exBudgetCPU" => costs.lam.cpu = value,
                "cekLamCost-exBudgetMemory" => costs.lam.mem = value,
                "cekDelayCost-exBudgetCPU" => costs.delay.cpu = value,
                "cekDelayCost-exBudgetMemory" => costs.delay.mem = value,
                "cekForceCost-exBudgetCPU" => costs.force.cpu = value,
                "cekForceCost-exBudgetMemory" => costs.force.mem = value,
                "cekApplyCost-exBudgetCPU" => costs.apply.cpu = value,
                "cekApplyCost-exBudgetMemory" => costs.apply.mem = value,
                "cekBuiltinCost-exBudgetCPU" => costs.builtin.cpu = value,
                "cekBuiltinCost-exBudgetMemory" => costs.builtin.mem = value,
                "cekConstrCost-exBudgetCPU" => costs.constr.cpu = value,
                "cekConstrCost-exBudgetMemory" => costs.constr.mem = value,
                "cekCaseCost-exBudgetCPU" => costs.case.cpu = value,
                "cekCaseCost-exBudgetMemory" => costs.case.mem = value,
                other => return Err(CostModelError::UnknownParameter(other.to_owned())),
            }
        }
        Ok(costs)
    }

    /// Returns all 20 named CEK machine cost parameter keys.
    pub const fn param_names() -> &'static [&'static str] {
        &[
            "cekStartupCost-exBudgetCPU",
            "cekStartupCost-exBudgetMemory",
            "cekVarCost-exBudgetCPU",
            "cekVarCost-exBudgetMemory",
            "cekConstCost-exBudgetCPU",
            "cekConstCost-exBudgetMemory",
            "cekLamCost-exBudgetCPU",
            "cekLamCost-exBudgetMemory",
            "cekDelayCost-exBudgetCPU",
            "cekDelayCost-exBudgetMemory",
            "cekForceCost-exBudgetCPU",
            "cekForceCost-exBudgetMemory",
            "cekApplyCost-exBudgetCPU",
            "cekApplyCost-exBudgetMemory",
            "cekBuiltinCost-exBudgetCPU",
            "cekBuiltinCost-exBudgetMemory",
            "cekConstrCost-exBudgetCPU",
            "cekConstrCost-exBudgetMemory",
            "cekCaseCost-exBudgetCPU",
            "cekCaseCost-exBudgetMemory",
        ]
    }
}

/// Built-in function semantics variant (`BuiltinSemanticsVariant DefaultFun`).
///
/// Selects protocol-dependent builtin behaviour and whether `case` may scrutinise built-in
/// constants, following `PlutusLedgerApi.MachineParameters`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SemanticsVariant {
    /// Plutus V1/V2 before protocol version 9 (`DefaultFunSemanticsVariantA`).
    A,
    /// Plutus V1/V2 at protocol versions 9 and 10 (`DefaultFunSemanticsVariantB`).
    B,
    /// Plutus V3 at protocol versions 9 and 10 (`DefaultFunSemanticsVariantC`).
    C,
    /// Plutus V1/V2 at protocol version 11 (`DefaultFunSemanticsVariantD`).
    D,
    /// Plutus V3 at protocol version 11 (`DefaultFunSemanticsVariantE`).
    E,
    /// Plutus V1/V2 at protocol version 12 and later (`DefaultFunSemanticsVariantF`).
    F,
    /// Plutus V3 at protocol version 12 and later (`DefaultFunSemanticsVariantG`); the
    /// reference's default, which the conformance suite runs under.
    #[default]
    G,
}

impl SemanticsVariant {
    /// Selects the semantics variant for a ledger language and protocol version
    /// (`machineParametersFor` in `PlutusLedgerApi.MachineParameters`).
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

    /// Returns the builtin costing shapes this variant is costed with
    /// (`cekCostModelForVariant`): `F` reuses the shapes of `D`, and `G` those of `E`.
    pub const fn cost_model_variant(self) -> CostModelVariant {
        match self {
            Self::A => CostModelVariant::A,
            Self::B => CostModelVariant::B,
            Self::C => CostModelVariant::C,
            Self::D | Self::F => CostModelVariant::D,
            Self::E | Self::G => CostModelVariant::E,
        }
    }
}

/// Complete CEK machine and built-in function cost model (`CostModel`), with the
/// built-in semantics variant evaluation runs under.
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
    /// Combines machine step costs and a builtin costing table into a [`CostModel`] under
    /// the default (latest) [`SemanticsVariant`].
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

    /// Creates a unit cost model (`1` CPU and `0` memory per step and per builtin call) under
    /// the default (latest) [`SemanticsVariant`].
    pub fn unit() -> Self {
        Self::new(MachineCosts::unit(), BuiltinCosts::unit())
    }

    /// Builds a [`CostModel`] from combined named machine (`cek*`) and builtin parameters.
    ///
    /// Splits parameters on the `"cek"` prefix as `CostModelInterface.applyCostModelParams` does.
    /// The model starts under the semantics variant of the same letter as `variant`, the
    /// earliest one costed with those shapes; variants `F` and `G` share the shapes of `D`
    /// and `E` and are selected with [`CostModel::with_semantics`].
    pub fn from_named_params<'a>(
        variant: CostModelVariant,
        params: impl IntoIterator<Item = (&'a str, i64)>,
    ) -> Result<Self, CostModelError> {
        let mut machine_params = Vec::new();
        let mut builtin_params = Vec::new();
        for (name, value) in params {
            if name.starts_with(MACHINE_COST_PREFIX) {
                machine_params.push((name, value));
            } else {
                builtin_params.push((name, value));
            }
        }
        let machine = MachineCosts::from_named_params(machine_params)?;
        let builtins = BuiltinCosts::from_named_params(variant, builtin_params)?;
        let semantics = match variant {
            CostModelVariant::A => SemanticsVariant::A,
            CostModelVariant::B => SemanticsVariant::B,
            CostModelVariant::C => SemanticsVariant::C,
            CostModelVariant::D => SemanticsVariant::D,
            CostModelVariant::E => SemanticsVariant::E,
        };
        Ok(Self {
            machine,
            builtins,
            semantics,
        })
    }

    /// Builds a [`CostModel`] from the ledger's positional parameter array for `language`
    /// and `protocol`.
    ///
    /// Selects [`SemanticsVariant`] and the matching costing-shape variant from `language`
    /// and `protocol.major`. Trailing values beyond the language's [`params`] table are
    /// ignored; missing machine parameters default to `i64::MAX`, and any builtin missing
    /// one or more parameters has no cost entry so calling it fails evaluation.
    pub fn from_ledger(
        language: Language,
        protocol: ProtocolVersion,
        values: &[i64],
    ) -> Result<Self, CostModelError> {
        let semantics = SemanticsVariant::for_language_and_protocol(language, protocol);
        let variant = semantics.cost_model_variant();
        let machine = machine_costs_from_ledger(language, values);
        let builtins = BuiltinLedgerLayout::get(language, variant).build_builtins(variant, values);
        Ok(Self {
            machine,
            builtins,
            semantics,
        })
    }

    /// Returns the [`CostModel`] built from the parameter arrays in force on Cardano
    /// mainnet at epoch 661, using the semantics and costing-shape variants for `language`
    /// and `protocol`.
    pub fn mainnet_default(language: Language, protocol: ProtocolVersion) -> Self {
        Self::from_ledger(language, protocol, params::mainnet_default_values(language))
            .expect("mainnet default cost model parameters match language table")
    }
}

fn machine_costs_from_ledger(language: Language, values: &[i64]) -> MachineCosts {
    static INDICES: LazyLock<[[Option<usize>; 20]; 3]> = LazyLock::new(|| {
        let langs = [Language::V1, Language::V2, Language::V3];
        let keys = MachineCosts::param_names();
        std::array::from_fn(|l| {
            let names = params::param_names(langs[l]);
            std::array::from_fn(|k| names.iter().position(|&n| n == keys[k]))
        })
    });
    let idx = &INDICES[match language {
        Language::V1 => 0,
        Language::V2 => 1,
        Language::V3 => 2,
    }];
    let get = |k: usize| -> i64 {
        idx[k]
            .and_then(|pos| values.get(pos).copied())
            .unwrap_or(i64::MAX)
    };
    MachineCosts {
        startup: ExBudget::new(get(0), get(1)),
        var: ExBudget::new(get(2), get(3)),
        constant: ExBudget::new(get(4), get(5)),
        lam: ExBudget::new(get(6), get(7)),
        delay: ExBudget::new(get(8), get(9)),
        force: ExBudget::new(get(10), get(11)),
        apply: ExBudget::new(get(12), get(13)),
        builtin: ExBudget::new(get(14), get(15)),
        constr: ExBudget::new(get(16), get(17)),
        case: ExBudget::new(get(18), get(19)),
    }
}

/// Error returned when constructing or mutating a cost model.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CostModelError {
    /// A named cost model parameter does not match any parameter of the target variant.
    #[error("unknown cost model parameter: {0}")]
    UnknownParameter(String),
    /// A costing function's arity does not match the target [`DefaultFunction`].
    #[error("costing function arity {actual} does not match {fun} (expected {expected})")]
    ArityMismatch {
        /// Target built-in function.
        fun: DefaultFunction,
        /// Arity required by `fun`.
        expected: usize,
        /// Arity of the supplied costing function.
        actual: usize,
    },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::function::{CostingFun, ModelOneArgument, ModelTwoArguments};
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn cost_types_are_send_and_sync() {
        assert_send_sync::<ExBudget>();
        assert_send_sync::<MachineCosts>();
        assert_send_sync::<BuiltinCosts>();
        assert_send_sync::<BuiltinCostingFun>();
        assert_send_sync::<CostModel>();
        assert_send_sync::<CostModelVariant>();
        assert_send_sync::<SemanticsVariant>();
        assert_send_sync::<CostModelError>();
    }

    #[test]
    fn semantics_variant_follows_language_and_protocol_major() {
        use crate::uplc::{Language, ProtocolVersion};
        use SemanticsVariant::{A, B, C, D, E, F, G};

        let table = [
            (8, A, A, C),
            (9, B, B, C),
            (10, B, B, C),
            (11, D, D, E),
            (12, F, F, G),
            (13, F, F, G),
        ];
        for (major, v1, v2, v3) in table {
            for minor in [0, 1] {
                let protocol = ProtocolVersion::new(major, minor);
                let select =
                    |language| SemanticsVariant::for_language_and_protocol(language, protocol);
                assert_eq!(select(Language::V1), v1, "V1 at {protocol}");
                assert_eq!(select(Language::V2), v2, "V2 at {protocol}");
                assert_eq!(select(Language::V3), v3, "V3 at {protocol}");
            }
        }
        assert_eq!(
            SemanticsVariant::for_language_and_protocol(Language::V2, ProtocolVersion::new(2, 0)),
            A
        );
        assert_eq!(SemanticsVariant::default(), G);

        for (semantics, costing) in [
            (A, CostModelVariant::A),
            (B, CostModelVariant::B),
            (C, CostModelVariant::C),
            (D, CostModelVariant::D),
            (E, CostModelVariant::E),
            (F, CostModelVariant::D),
            (G, CostModelVariant::E),
        ] {
            assert_eq!(semantics.cost_model_variant(), costing);
        }
    }

    #[test]
    fn ex_budget_saturating_arithmetic() {
        let a = ExBudget::new(100, 20);
        let b = ExBudget::new(50, 30);
        assert_eq!(a.saturating_add(b), ExBudget::new(150, 50));
        assert_eq!(a.saturating_sub(b), ExBudget::new(50, -10));
        assert_eq!(a.saturating_mul(3), ExBudget::new(300, 60));

        assert_eq!(
            ExBudget::MAX.saturating_add(ExBudget::new(1, 1)),
            ExBudget::MAX
        );
        assert_eq!(
            ExBudget::new(i64::MIN, i64::MIN).saturating_sub(ExBudget::new(1, 1)),
            ExBudget::new(i64::MIN, i64::MIN)
        );
        assert_eq!(ExBudget::MAX.saturating_mul(2), ExBudget::MAX);
    }

    #[test]
    fn machine_costs_from_named_params_defaults_missing_and_rejects_unknown() {
        assert_eq!(MachineCosts::param_names().len(), 20);

        let unit = MachineCosts::unit();
        assert_eq!(unit.startup, ExBudget::ZERO);
        assert_eq!(unit.var, ExBudget::new(1, 0));
        assert_eq!(unit.case, ExBudget::new(1, 0));

        // Omitting cekConstrCost and cekCaseCost (as in Plutus V1/V2 pre-PV11) leaves them MAX.
        let partial = [
            ("cekStartupCost-exBudgetCPU", 100),
            ("cekStartupCost-exBudgetMemory", 100),
            ("cekVarCost-exBudgetCPU", 16_000),
            ("cekVarCost-exBudgetMemory", 100),
        ];
        let mc = MachineCosts::from_named_params(partial).unwrap();
        assert_eq!(mc.startup, ExBudget::new(100, 100));
        assert_eq!(mc.var, ExBudget::new(16_000, 100));
        assert_eq!(mc.constr, ExBudget::MAX);
        assert_eq!(mc.case, ExBudget::MAX);

        assert_eq!(
            MachineCosts::from_named_params([("cekUnknownCost-exBudgetCPU", 1)]),
            Err(CostModelError::UnknownParameter(
                "cekUnknownCost-exBudgetCPU".into()
            ))
        );
    }

    #[test]
    fn builtin_param_counts_and_uniqueness_match_reference_variants() {
        for (variant, expected_count) in [
            (CostModelVariant::A, 331),
            (CostModelVariant::B, 331),
            (CostModelVariant::C, 349),
            (CostModelVariant::D, 331),
            (CostModelVariant::E, 349),
        ] {
            let names = BuiltinCosts::param_names(variant);
            assert_eq!(names.len(), expected_count, "variant {variant:?}");
            let unique: BTreeSet<&str> = names.iter().map(String::as_str).collect();
            assert_eq!(
                unique.len(),
                expected_count,
                "duplicate param in {variant:?}"
            );

            // Building a complete CostModel with every machine + builtin parameter succeeds.
            let mut all_params: Vec<(String, i64)> = MachineCosts::param_names()
                .iter()
                .enumerate()
                .map(|(i, &k)| (k.to_owned(), (i + 1) as i64))
                .collect();
            all_params.extend(
                names
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (k.clone(), (i + 100) as i64)),
            );
            let model = CostModel::from_named_params(
                variant,
                all_params.iter().map(|(k, v)| (k.as_str(), *v)),
            )
            .unwrap();
            assert!(model.builtins.is_complete(), "variant {variant:?}");
            for &fun in DefaultFunction::ALL {
                let entry = model.builtins.get(fun).expect("complete entry");
                assert_eq!(entry.arity(), fun.arity(), "{fun} arity in {variant:?}");
            }
        }
    }

    #[test]
    fn variant_dependent_builtin_shapes_evaluate_differently_across_a_through_e() {
        // 1. multiplyInteger: Variant A uses AddedSizes; B..E use MultipliedSizes.
        let mul_params = [
            ("multiplyInteger-cpu-arguments-intercept", 10),
            ("multiplyInteger-cpu-arguments-slope", 3),
            ("multiplyInteger-memory-arguments-intercept", 0),
            ("multiplyInteger-memory-arguments-slope", 1),
        ];
        let bc_a = BuiltinCosts::from_named_params(CostModelVariant::A, mul_params).unwrap();
        let bc_b = BuiltinCosts::from_named_params(CostModelVariant::B, mul_params).unwrap();
        // (4, 5): A -> 10 + 3*(4+5) = 37; B -> 10 + 3*(4*5) = 70.
        assert_eq!(
            bc_a.eval_two(DefaultFunction::MultiplyInteger, 4, 5),
            Some(ExBudget::new(37, 9))
        );
        assert_eq!(
            bc_b.eval_two(DefaultFunction::MultiplyInteger, 4, 5),
            Some(ExBudget::new(70, 9))
        );

        // 2. verifyEd25519Signature: Variant A uses LinearInZ; B..E use LinearInY.
        let ed_params = [
            ("verifyEd25519Signature-cpu-arguments-intercept", 100),
            ("verifyEd25519Signature-cpu-arguments-slope", 10),
            ("verifyEd25519Signature-memory-arguments", 10),
        ];
        let ed_a = BuiltinCosts::from_named_params(CostModelVariant::A, ed_params).unwrap();
        let ed_b = BuiltinCosts::from_named_params(CostModelVariant::B, ed_params).unwrap();
        assert_eq!(
            ed_a.eval_three(DefaultFunction::VerifyEd25519Signature, 2, 5, 9),
            Some(ExBudget::new(190, 10))
        );
        assert_eq!(
            ed_b.eval_three(DefaultFunction::VerifyEd25519Signature, 2, 5, 9),
            Some(ExBudget::new(150, 10))
        );

        // 3. modInteger across B, C, D, E:
        // B: cpu ConstAboveDiagonal(MultipliedSizes), mem SubtractedSizes
        // D: cpu AboveAndBelowDiagonal(MultipliedSizes), mem LinearInY2 (ignores minimum)
        let mod_bd = [
            ("modInteger-cpu-arguments-constant", 999),
            ("modInteger-cpu-arguments-model-arguments-intercept", 10),
            ("modInteger-cpu-arguments-model-arguments-slope", 2),
            ("modInteger-memory-arguments-intercept", 5),
            ("modInteger-memory-arguments-slope", 3),
            ("modInteger-memory-arguments-minimum", 100),
        ];
        let bc_mod_b = BuiltinCosts::from_named_params(CostModelVariant::B, mod_bd).unwrap();
        let bc_mod_d = BuiltinCosts::from_named_params(CostModelVariant::D, mod_bd).unwrap();
        // (2, 5): x < y
        // B: cpu = constant 999; mem = 5 + 3 * max(100, 2 - 5) = 305.
        assert_eq!(
            bc_mod_b.eval_two(DefaultFunction::ModInteger, 2, 5),
            Some(ExBudget::new(999, 305))
        );
        // D: cpu = 10 + 2 * (5 * 2) = 30 (AboveAndBelowDiagonal); mem = 5 + 3 * 5 = 20 (LinearInY2).
        assert_eq!(
            bc_mod_d.eval_two(DefaultFunction::ModInteger, 2, 5),
            Some(ExBudget::new(30, 20))
        );

        // C: cpu ConstAboveDiagonal(QuadraticInXAndY), mem LinearInY
        // E: cpu AboveAndBelowDiagonal(QuadraticInXAndY), mem LinearInY
        let mod_ce = [
            ("modInteger-cpu-arguments-constant", 999),
            ("modInteger-cpu-arguments-model-arguments-minimum", 1),
            ("modInteger-cpu-arguments-model-arguments-c00", 10),
            ("modInteger-cpu-arguments-model-arguments-c10", 100),
            ("modInteger-cpu-arguments-model-arguments-c01", 1),
            ("modInteger-cpu-arguments-model-arguments-c20", 0),
            ("modInteger-cpu-arguments-model-arguments-c11", 0),
            ("modInteger-cpu-arguments-model-arguments-c02", 0),
            ("modInteger-memory-arguments-intercept", 0),
            ("modInteger-memory-arguments-slope", 1),
        ];
        let bc_mod_c = BuiltinCosts::from_named_params(CostModelVariant::C, mod_ce).unwrap();
        let bc_mod_e = BuiltinCosts::from_named_params(CostModelVariant::E, mod_ce).unwrap();
        // (2, 5): C returns constant 999; E swaps to (5, 2) -> 10 + 100*5 + 1*2 = 512.
        assert_eq!(
            bc_mod_c.eval_two(DefaultFunction::ModInteger, 2, 5),
            Some(ExBudget::new(999, 5))
        );
        assert_eq!(
            bc_mod_e.eval_two(DefaultFunction::ModInteger, 2, 5),
            Some(ExBudget::new(512, 5))
        );
    }

    #[test]
    fn missing_partial_unknown_and_arity_mismatch_handling() {
        // Partially supplied builtin leaves it None without triggering UnknownParameter.
        let partial = [
            ("addInteger-cpu-arguments-intercept", 10),
            ("addInteger-cpu-arguments-slope", 2),
            ("addInteger-memory-arguments-intercept", 1),
        ];
        let bc = BuiltinCosts::from_named_params(CostModelVariant::E, partial).unwrap();
        assert!(!bc.is_complete());
        assert_eq!(bc.get(DefaultFunction::AddInteger), None);

        // Unknown parameter fails deterministically.
        let bad = [
            ("addInteger-cpu-arguments-intercept", 10),
            ("notABuiltin-cpu-arguments", 1),
        ];
        assert_eq!(
            BuiltinCosts::from_named_params(CostModelVariant::E, bad),
            Err(CostModelError::UnknownParameter(
                "notABuiltin-cpu-arguments".into()
            ))
        );

        // set validates arity.
        let mut table = BuiltinCosts::empty();
        assert_eq!(
            table.set(
                DefaultFunction::AddInteger,
                Some(BuiltinCostingFun::One(CostingFun::new(
                    ModelOneArgument::ConstantCost(1),
                    ModelOneArgument::ConstantCost(1),
                )))
            ),
            Err(CostModelError::ArityMismatch {
                fun: DefaultFunction::AddInteger,
                expected: 2,
                actual: 1,
            })
        );
        table
            .set(
                DefaultFunction::AddInteger,
                Some(BuiltinCostingFun::Two(CostingFun::new(
                    ModelTwoArguments::ConstantCost(42),
                    ModelTwoArguments::ConstantCost(7),
                ))),
            )
            .unwrap();
        assert_eq!(
            table.eval_two(DefaultFunction::AddInteger, 1, 2),
            Some(ExBudget::new(42, 7))
        );

        // CostModel::unit covers every builtin.
        let unit = CostModel::unit();
        assert!(unit.builtins.is_complete());
        assert_eq!(
            unit.builtins
                .eval_six(DefaultFunction::ChooseData, 1, 1, 1, 1, 1, 1),
            Some(ExBudget::new(1, 0))
        );
    }

    #[test]
    fn reference_builtin_cost_model_e_spot_checks() {
        // Real coefficients from builtinCostModelE.json at IntersectMBO/plutus tag 1.73.0.0.
        let params = [
            // divideInteger (AboveAndBelowDiagonal(QuadraticInXAndY), SubtractedSizes)
            ("divideInteger-cpu-arguments-constant", 85_848),
            ("divideInteger-cpu-arguments-model-arguments-c00", 123_203),
            ("divideInteger-cpu-arguments-model-arguments-c01", 7_305),
            ("divideInteger-cpu-arguments-model-arguments-c02", -900),
            ("divideInteger-cpu-arguments-model-arguments-c10", 1_716),
            ("divideInteger-cpu-arguments-model-arguments-c11", 960),
            ("divideInteger-cpu-arguments-model-arguments-c20", 57),
            (
                "divideInteger-cpu-arguments-model-arguments-minimum",
                85_848,
            ),
            ("divideInteger-memory-arguments-intercept", 0),
            ("divideInteger-memory-arguments-minimum", 1),
            ("divideInteger-memory-arguments-slope", 1),
            // expModInteger (ExpModCost, LinearInZ)
            ("expModInteger-cpu-arguments-coefficient00", 607_153),
            ("expModInteger-cpu-arguments-coefficient11", 231_697),
            ("expModInteger-cpu-arguments-coefficient12", 53_144),
            ("expModInteger-memory-arguments-intercept", 0),
            ("expModInteger-memory-arguments-slope", 1),
            // integerToByteString (QuadraticInZ, LiteralInYOrLinearInZ)
            ("integerToByteString-cpu-arguments-c0", 1_293_828),
            ("integerToByteString-cpu-arguments-c1", 28_716),
            ("integerToByteString-cpu-arguments-c2", 63),
            ("integerToByteString-memory-arguments-intercept", 0),
            ("integerToByteString-memory-arguments-slope", 1),
            // unionValue (WithInteractionInXAndY, AddedSizes)
            ("unionValue-cpu-arguments-c00", 1_000),
            ("unionValue-cpu-arguments-c01", 228_052),
            ("unionValue-cpu-arguments-c10", 228_052),
            ("unionValue-cpu-arguments-c11", 3),
            ("unionValue-memory-arguments-intercept", 26),
            ("unionValue-memory-arguments-slope", 29),
            // valueContains (ConstAboveDiagonal(LinearInXAndY), ConstantCost)
            ("valueContains-cpu-arguments-constant", 213_283),
            (
                "valueContains-cpu-arguments-model-arguments-intercept",
                618_401,
            ),
            ("valueContains-cpu-arguments-model-arguments-slope1", 1_998),
            ("valueContains-cpu-arguments-model-arguments-slope2", 28_258),
            ("valueContains-memory-arguments", 1),
            // insertCoin (LinearInU, LinearInU)
            ("insertCoin-cpu-arguments-intercept", 390_841),
            ("insertCoin-cpu-arguments-slope", 30_257),
            ("insertCoin-memory-arguments-intercept", 47),
            ("insertCoin-memory-arguments-slope", 27),
        ];
        let bc = BuiltinCosts::from_named_params(CostModelVariant::E, params).unwrap();

        // divideInteger(2, 5): swaps to (5, 2) for CPU ->
        // 123203 + 1716*5 + 7305*2 + 57*25 + 960*10 - 900*4 = 153818
        // mem = 0 + 1 * max(1, 2 - 5) = 1.
        assert_eq!(
            bc.eval_two(DefaultFunction::DivideInteger, 2, 5),
            Some(ExBudget::new(153_818, 1))
        );
        // divideInteger(5, 2): same CPU, mem = max(1, 5 - 2) = 3.
        assert_eq!(
            bc.eval_two(DefaultFunction::DivideInteger, 5, 2),
            Some(ExBudget::new(153_818, 3))
        );

        // expModInteger(aa=2, ee=3, mm=4): aa <= mm
        // cost0 = 607153 + 231697*3*4 + 53144*3*16 = 5938429; mem = 4.
        assert_eq!(
            bc.eval_three(DefaultFunction::ExpModInteger, 2, 3, 4),
            Some(ExBudget::new(5_938_429, 4))
        );
        // expModInteger(aa=5, ee=3, mm=4): aa > mm -> 5938429 + 5938429 / 2 = 8907643.
        assert_eq!(
            bc.eval_three(DefaultFunction::ExpModInteger, 5, 3, 4),
            Some(ExBudget::new(8_907_643, 4))
        );

        // integerToByteString(1, 0, 4): y==0 -> mem = 0 + 1*4 = 4
        // cpu = 1293828 + 28716*4 + 63*16 = 1409700
        assert_eq!(
            bc.eval_three(DefaultFunction::IntegerToByteString, 1, 0, 4),
            Some(ExBudget::new(1_409_700, 4))
        );
        // integerToByteString(1, 8, 4): y!=0 -> mem = 8
        assert_eq!(
            bc.eval_three(DefaultFunction::IntegerToByteString, 1, 8, 4),
            Some(ExBudget::new(1_409_700, 8))
        );

        // unionValue(3, 4): cpu = 228052*3 + 228052*4 + 3*12 + 1000 = 1597400; mem = 26 + 29*7 = 229.
        assert_eq!(
            bc.eval_two(DefaultFunction::UnionValue, 3, 4),
            Some(ExBudget::new(1_597_400, 229))
        );

        // valueContains(2, 5): x < y -> constant 213283; valueContains(5, 2) -> 618401 + 1998*5 + 28258*2 = 684907.
        assert_eq!(
            bc.eval_two(DefaultFunction::ValueContains, 2, 5),
            Some(ExBudget::new(213_283, 1))
        );
        assert_eq!(
            bc.eval_two(DefaultFunction::ValueContains, 5, 2),
            Some(ExBudget::new(684_907, 1))
        );

        // insertCoin(1, 1, 1, 5): cpu = 390841 + 30257*5 = 542126; mem = 47 + 27*5 = 182.
        assert_eq!(
            bc.eval_four(DefaultFunction::InsertCoin, 1, 1, 1, 5),
            Some(ExBudget::new(542_126, 182))
        );
    }

    #[test]
    fn builtin_costs_eval_lazy_matches_eager_and_bounds_work() {
        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::size::{LazySize, data_nodes_visited, reset_visit_counters, str_chunks_visited};

        let names = BuiltinCosts::param_names(CostModelVariant::E);
        let params: Vec<(String, i64)> = names
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), (i + 10) as i64))
            .collect();
        let bc = BuiltinCosts::from_named_params(
            CostModelVariant::E,
            params.iter().map(|(k, v)| (k.as_str(), *v)),
        )
        .unwrap();

        // Every builtin's lazy helper matches its eager helper, whichever argument is larger.
        for [x, y, z, u, v, w] in [
            [2, 3, 5, 7, 11, 13],
            [13, 11, 7, 5, 3, 2],
            [4, 4, 4, 4, 4, 4],
            [0, 9, 1, 8, 2, 7],
        ] {
            let lazy_size = |size: i64| LazySize(move || size);
            let (lx, ly, lz) = (lazy_size(x), lazy_size(y), lazy_size(z));
            let (lu, lv, lw) = (lazy_size(u), lazy_size(v), lazy_size(w));
            for &fun in DefaultFunction::ALL {
                let (eager, lazy) = match fun.arity() {
                    1 => (bc.eval_one(fun, x), bc.eval_one_lazy(fun, lx)),
                    2 => (bc.eval_two(fun, x, y), bc.eval_two_lazy(fun, lx, ly)),
                    3 => (
                        bc.eval_three(fun, x, y, z),
                        bc.eval_three_lazy(fun, lx, ly, lz),
                    ),
                    4 => (
                        bc.eval_four(fun, x, y, z, u),
                        bc.eval_four_lazy(fun, lx, ly, lz, lu),
                    ),
                    6 => (
                        bc.eval_six(fun, x, y, z, u, v, w),
                        bc.eval_six_lazy(fun, lx, ly, lz, lu, lv, lw),
                    ),
                    other => panic!("unexpected arity {other}"),
                };
                assert!(eager.is_some(), "{fun}");
                assert_eq!(lazy, eager, "{fun}");
            }
        }

        // Absent / arity-mismatched lookup never measures its arguments.
        let empty = BuiltinCosts::empty();
        let calls = std::cell::Cell::new(0usize);
        let spy = LazySize(|| {
            calls.set(calls.get() + 1);
            1
        });
        assert_eq!(
            empty.eval_one_lazy(DefaultFunction::SerialiseData, spy),
            None
        );
        assert_eq!(bc.eval_one_lazy(DefaultFunction::AddInteger, spy), None);
        assert_eq!(calls.get(), 0);

        // Constant-cost Data builtins (unConstrData, chooseData) never walk Data.
        let small = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        let big = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 50_000]));

        reset_visit_counters();
        assert_eq!(
            bc.eval_one_lazy(DefaultFunction::UnConstrData, &big),
            bc.eval_one(DefaultFunction::UnConstrData, 0)
        );
        assert_eq!(data_nodes_visited(), 0);

        reset_visit_counters();
        assert_eq!(
            bc.eval_six_lazy(DefaultFunction::ChooseData, &big, (), (), (), (), ()),
            bc.eval_six(DefaultFunction::ChooseData, 0, 1, 1, 1, 1, 1)
        );
        assert_eq!(data_nodes_visited(), 0);

        // equalsData (MinSize) visits a bounded number of nodes whichever side is large.
        let expected_eq_data = bc.eval_two(DefaultFunction::EqualsData, 5, 5);
        reset_visit_counters();
        assert_eq!(
            bc.eval_two_lazy(DefaultFunction::EqualsData, &big, &small),
            expected_eq_data
        );
        assert!(data_nodes_visited() <= 4);

        reset_visit_counters();
        assert_eq!(
            bc.eval_two_lazy(DefaultFunction::EqualsData, &small, &big),
            expected_eq_data
        );
        assert!(data_nodes_visited() <= 4);

        // equalsString (LinearOnDiagonal) bounds scanning on mismatched lengths.
        let long_str = "a".repeat(50_000);
        let expected_eq_str = bc.eval_two(DefaultFunction::EqualsString, 50_000, 1);
        reset_visit_counters();
        assert_eq!(
            bc.eval_two_lazy(DefaultFunction::EqualsString, long_str.as_str(), "a"),
            expected_eq_str
        );
        assert!(str_chunks_visited() <= 2);

        reset_visit_counters();
        assert_eq!(
            bc.eval_two_lazy(DefaultFunction::EqualsString, "a", long_str.as_str()),
            expected_eq_str
        );
        assert!(str_chunks_visited() <= 2);
    }
}
