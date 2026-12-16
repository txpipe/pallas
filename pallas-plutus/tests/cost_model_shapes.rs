//! Pins every builtin's costing shape and parameter names to the reference cost models.

use std::collections::BTreeSet;

use pallas_plutus::uplc::DefaultFunction;
use pallas_plutus::uplc::cost::function::*;
use pallas_plutus::uplc::cost::{
    BuiltinCostingFun, BuiltinCosts, CostModel, CostModelVariant, ExBudget, MachineCosts,
};

/// `(builtin, variants, cpu type, memory type)`: the `type` tags of `builtinCostModel{A..E}.json`
/// (Plutus tag `1.73.0.0`). A second word is the `type` of the nested `model`.
#[rustfmt::skip]
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("addInteger", "ABCDE", "max_size", "max_size"),
    ("appendByteString", "ABCDE", "added_sizes", "added_sizes"),
    ("appendString", "ABCDE", "added_sizes", "added_sizes"),
    ("bData", "ABCDE", "constant_cost", "constant_cost"),
    ("blake2b_224", "ABCDE", "linear_in_x", "constant_cost"),
    ("blake2b_256", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G1_add", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G1_compress", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G1_equal", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G1_hashToGroup", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G1_neg", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G1_scalarMul", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G1_multiScalarMul", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G1_uncompress", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G2_add", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G2_compress", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G2_equal", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G2_hashToGroup", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G2_neg", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_G2_scalarMul", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G2_multiScalarMul", "ABCDE", "linear_in_x", "constant_cost"),
    ("bls12_381_G2_uncompress", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_finalVerify", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_millerLoop", "ABCDE", "constant_cost", "constant_cost"),
    ("bls12_381_mulMlResult", "ABCDE", "constant_cost", "constant_cost"),
    ("byteStringToInteger", "ABCDE", "quadratic_in_y", "linear_in_y"),
    ("chooseData", "ABCDE", "constant_cost", "constant_cost"),
    ("chooseList", "ABCDE", "constant_cost", "constant_cost"),
    ("chooseUnit", "ABCDE", "constant_cost", "constant_cost"),
    ("consByteString", "ABCDE", "linear_in_y", "added_sizes"),
    ("constrData", "ABCDE", "constant_cost", "constant_cost"),
    ("decodeUtf8", "ABCDE", "linear_in_x", "linear_in_x"),
    ("divideInteger", "AB", "const_above_diagonal multiplied_sizes", "subtracted_sizes"),
    ("divideInteger", "C", "const_above_diagonal quadratic_in_x_and_y", "subtracted_sizes"),
    ("divideInteger", "D", "above_and_below_diagonal multiplied_sizes", "subtracted_sizes"),
    ("divideInteger", "E", "above_and_below_diagonal quadratic_in_x_and_y", "subtracted_sizes"),
    ("encodeUtf8", "ABCDE", "linear_in_x", "linear_in_x"),
    ("equalsByteString", "ABCDE", "linear_on_diagonal", "constant_cost"),
    ("equalsData", "ABCDE", "min_size", "constant_cost"),
    ("equalsInteger", "ABCDE", "min_size", "constant_cost"),
    ("equalsString", "ABCDE", "linear_on_diagonal", "constant_cost"),
    ("fstPair", "ABCDE", "constant_cost", "constant_cost"),
    ("headList", "ABCDE", "constant_cost", "constant_cost"),
    ("iData", "ABCDE", "constant_cost", "constant_cost"),
    ("ifThenElse", "ABCDE", "constant_cost", "constant_cost"),
    ("indexByteString", "ABCDE", "constant_cost", "constant_cost"),
    ("integerToByteString", "ABCDE", "quadratic_in_z", "literal_in_y_or_linear_in_z"),
    ("keccak_256", "ABCDE", "linear_in_x", "constant_cost"),
    ("lengthOfByteString", "ABCDE", "constant_cost", "constant_cost"),
    ("lessThanByteString", "ABCDE", "min_size", "constant_cost"),
    ("lessThanEqualsByteString", "ABCDE", "min_size", "constant_cost"),
    ("lessThanEqualsInteger", "ABCDE", "min_size", "constant_cost"),
    ("lessThanInteger", "ABCDE", "min_size", "constant_cost"),
    ("listData", "ABCDE", "constant_cost", "constant_cost"),
    ("mapData", "ABCDE", "constant_cost", "constant_cost"),
    ("mkCons", "ABCDE", "constant_cost", "constant_cost"),
    ("mkNilData", "ABCDE", "constant_cost", "constant_cost"),
    ("mkNilPairData", "ABCDE", "constant_cost", "constant_cost"),
    ("mkPairData", "ABCDE", "constant_cost", "constant_cost"),
    ("modInteger", "AB", "const_above_diagonal multiplied_sizes", "subtracted_sizes"),
    ("modInteger", "C", "const_above_diagonal quadratic_in_x_and_y", "linear_in_y"),
    ("modInteger", "D", "above_and_below_diagonal multiplied_sizes", "linear_in_y2"),
    ("modInteger", "E", "above_and_below_diagonal quadratic_in_x_and_y", "linear_in_y"),
    ("multiplyInteger", "A", "added_sizes", "added_sizes"),
    ("multiplyInteger", "BCDE", "multiplied_sizes", "added_sizes"),
    ("nullList", "ABCDE", "constant_cost", "constant_cost"),
    ("indexArray", "ABCDE", "constant_cost", "constant_cost"),
    ("lengthOfArray", "ABCDE", "constant_cost", "constant_cost"),
    ("listToArray", "ABCDE", "linear_in_x", "linear_in_x"),
    ("quotientInteger", "ABD", "const_above_diagonal multiplied_sizes", "subtracted_sizes"),
    ("quotientInteger", "CE", "const_above_diagonal quadratic_in_x_and_y", "subtracted_sizes"),
    ("remainderInteger", "AB", "const_above_diagonal multiplied_sizes", "subtracted_sizes"),
    ("remainderInteger", "CE", "const_above_diagonal quadratic_in_x_and_y", "linear_in_y"),
    ("remainderInteger", "D", "const_above_diagonal multiplied_sizes", "linear_in_y2"),
    ("serialiseData", "ABCDE", "linear_in_x", "linear_in_x"),
    ("sha2_256", "ABCDE", "linear_in_x", "constant_cost"),
    ("sha3_256", "ABCDE", "linear_in_x", "constant_cost"),
    ("sliceByteString", "ABCDE", "linear_in_z", "linear_in_z"),
    ("sndPair", "ABCDE", "constant_cost", "constant_cost"),
    ("subtractInteger", "ABCDE", "max_size", "max_size"),
    ("tailList", "ABCDE", "constant_cost", "constant_cost"),
    ("trace", "ABCDE", "constant_cost", "constant_cost"),
    ("unBData", "ABCDE", "constant_cost", "constant_cost"),
    ("unConstrData", "ABCDE", "constant_cost", "constant_cost"),
    ("unIData", "ABCDE", "constant_cost", "constant_cost"),
    ("unListData", "ABCDE", "constant_cost", "constant_cost"),
    ("unMapData", "ABCDE", "constant_cost", "constant_cost"),
    ("verifyEcdsaSecp256k1Signature", "ABCDE", "constant_cost", "constant_cost"),
    ("verifyEd25519Signature", "A", "linear_in_z", "constant_cost"),
    ("verifyEd25519Signature", "BCDE", "linear_in_y", "constant_cost"),
    ("verifySchnorrSecp256k1Signature", "ABCDE", "linear_in_y", "constant_cost"),
    ("andByteString", "ABCDE", "linear_in_y_and_z", "linear_in_max_yz"),
    ("orByteString", "ABCDE", "linear_in_y_and_z", "linear_in_max_yz"),
    ("xorByteString", "ABCDE", "linear_in_y_and_z", "linear_in_max_yz"),
    ("complementByteString", "ABCDE", "linear_in_x", "linear_in_x"),
    ("readBit", "ABCDE", "constant_cost", "constant_cost"),
    ("writeBits", "ABCDE", "linear_in_y", "linear_in_x"),
    ("replicateByte", "ABCDE", "linear_in_x", "linear_in_x"),
    ("shiftByteString", "ABCDE", "linear_in_x", "linear_in_x"),
    ("rotateByteString", "ABCDE", "linear_in_x", "linear_in_x"),
    ("countSetBits", "ABCDE", "linear_in_x", "constant_cost"),
    ("findFirstSetBit", "ABCDE", "linear_in_x", "constant_cost"),
    ("ripemd_160", "ABCDE", "linear_in_x", "constant_cost"),
    ("expModInteger", "ABCDE", "exp_mod_cost", "linear_in_z"),
    ("dropList", "ABCDE", "linear_in_x", "constant_cost"),
    ("lookupCoin", "ABCDE", "linear_in_z", "constant_cost"),
    ("valueContains", "ABCDE", "const_above_diagonal linear_in_x_and_y", "constant_cost"),
    ("valueData", "ABCDE", "linear_in_x", "linear_in_x"),
    ("unValueData", "ABCDE", "quadratic_in_x", "linear_in_x"),
    ("insertCoin", "ABCDE", "linear_in_u", "linear_in_u"),
    ("unionValue", "ABCDE", "with_interaction_in_x_and_y", "added_sizes"),
    ("scaleValue", "ABCDE", "linear_in_y", "linear_in_y"),
    ("multiIndexArray", "ABCDE", "quadratic_in_y", "linear_in_y"),
    ("assetCount", "ABCDE", "constant_cost", "constant_cost"),
    ("policies", "ABCDE", "linear_in_x", "linear_in_x"),
    ("keepPolicies", "ABCDE", "multiplied_sizes", "multiplied_sizes"),
    ("dropPolicies", "ABCDE", "multiplied_sizes", "multiplied_sizes"),
];

const VARIANTS: [(CostModelVariant, char); 5] = [
    (CostModelVariant::A, 'A'),
    (CostModelVariant::B, 'B'),
    (CostModelVariant::C, 'C'),
    (CostModelVariant::D, 'D'),
    (CostModelVariant::E, 'E'),
];

/// Hands out a distinct value per parameter and records its reference name.
#[derive(Default)]
struct Params(Vec<(String, i64)>);

impl Params {
    fn add(&mut self, name: String) -> i64 {
        let value = 1_000 + self.0.len() as i64;
        self.0.push((name, value));
        value
    }

    fn get(&mut self, prefix: &str, field: &str) -> i64 {
        self.add(format!("{prefix}-{field}"))
    }

    fn linear(&mut self, p: &str) -> OneVariableLinear {
        OneVariableLinear {
            intercept: self.get(p, "intercept"),
            slope: self.get(p, "slope"),
        }
    }

    fn linear2(&mut self, p: &str) -> TwoVariableLinear {
        TwoVariableLinear {
            intercept: self.get(p, "intercept"),
            slope1: self.get(p, "slope1"),
            slope2: self.get(p, "slope2"),
        }
    }

    fn quadratic(&mut self, p: &str) -> OneVariableQuadratic {
        OneVariableQuadratic {
            c0: self.get(p, "c0"),
            c1: self.get(p, "c1"),
            c2: self.get(p, "c2"),
        }
    }

    fn subtracted(&mut self, p: &str) -> SubtractedSizes {
        SubtractedSizes {
            intercept: self.get(p, "intercept"),
            slope: self.get(p, "slope"),
            minimum: self.get(p, "minimum"),
        }
    }

    fn nested(&mut self, p: &str, inner: &str) -> ConstantOrTwoArguments {
        ConstantOrTwoArguments {
            constant: self.get(p, "constant"),
            model: Box::new(self.two(&format!("{p}-model-arguments"), inner)),
        }
    }

    fn one(&mut self, p: &str, shape: &str) -> ModelOneArgument {
        match shape {
            "constant_cost" => ModelOneArgument::ConstantCost(self.add(p.to_owned())),
            "linear_in_x" => ModelOneArgument::LinearInX(self.linear(p)),
            "quadratic_in_x" => ModelOneArgument::QuadraticInX(self.quadratic(p)),
            other => panic!("unexpected one-argument shape {other}"),
        }
    }

    fn two(&mut self, p: &str, shape: &str) -> ModelTwoArguments {
        use ModelTwoArguments as M;
        if let Some((outer, inner)) = shape.split_once(' ') {
            return match outer {
                "const_above_diagonal" => M::ConstAboveDiagonal(self.nested(p, inner)),
                "above_and_below_diagonal" => M::AboveAndBelowDiagonal(self.nested(p, inner)),
                other => panic!("unexpected nesting shape {other}"),
            };
        }
        match shape {
            "constant_cost" => M::ConstantCost(self.add(p.to_owned())),
            "linear_in_x" => M::LinearInX(self.linear(p)),
            "linear_in_y" => M::LinearInY(self.linear(p)),
            "linear_in_y2" => M::LinearInY2(self.subtracted(p)),
            "linear_in_x_and_y" => M::LinearInXAndY(self.linear2(p)),
            "added_sizes" => M::AddedSizes(self.linear(p)),
            "subtracted_sizes" => M::SubtractedSizes(self.subtracted(p)),
            "multiplied_sizes" => M::MultipliedSizes(self.linear(p)),
            "min_size" => M::MinSize(self.linear(p)),
            "max_size" => M::MaxSize(self.linear(p)),
            "linear_on_diagonal" => M::LinearOnDiagonal(ConstantOrLinear {
                constant: self.get(p, "constant"),
                intercept: self.get(p, "intercept"),
                slope: self.get(p, "slope"),
            }),
            "quadratic_in_y" => M::QuadraticInY(self.quadratic(p)),
            "quadratic_in_x_and_y" => M::QuadraticInXAndY(TwoVariableQuadratic {
                minimum: self.get(p, "minimum"),
                c00: self.get(p, "c00"),
                c10: self.get(p, "c10"),
                c01: self.get(p, "c01"),
                c20: self.get(p, "c20"),
                c11: self.get(p, "c11"),
                c02: self.get(p, "c02"),
            }),
            "with_interaction_in_x_and_y" => {
                M::WithInteractionInXAndY(TwoVariableWithInteraction {
                    c00: self.get(p, "c00"),
                    c10: self.get(p, "c10"),
                    c01: self.get(p, "c01"),
                    c11: self.get(p, "c11"),
                })
            }
            other => panic!("unexpected two-argument shape {other}"),
        }
    }

    fn three(&mut self, p: &str, shape: &str) -> ModelThreeArguments {
        use ModelThreeArguments as M;
        match shape {
            "constant_cost" => M::ConstantCost(self.add(p.to_owned())),
            "linear_in_x" => M::LinearInX(self.linear(p)),
            "linear_in_y" => M::LinearInY(self.linear(p)),
            "linear_in_z" => M::LinearInZ(self.linear(p)),
            "quadratic_in_z" => M::QuadraticInZ(self.quadratic(p)),
            "literal_in_y_or_linear_in_z" => M::LiteralInYOrLinearInZ(self.linear(p)),
            "linear_in_max_yz" => M::LinearInMaxYZ(self.linear(p)),
            "linear_in_y_and_z" => M::LinearInYAndZ(self.linear2(p)),
            "exp_mod_cost" => M::ExpModCost(ExpModCosting {
                coefficient00: self.get(p, "coefficient00"),
                coefficient11: self.get(p, "coefficient11"),
                coefficient12: self.get(p, "coefficient12"),
            }),
            other => panic!("unexpected three-argument shape {other}"),
        }
    }

    fn four(&mut self, p: &str, shape: &str) -> ModelFourArguments {
        match shape {
            "linear_in_u" => ModelFourArguments::LinearInU(self.linear(p)),
            other => panic!("unexpected four-argument shape {other}"),
        }
    }

    fn six(&mut self, p: &str, shape: &str) -> ModelSixArguments {
        match shape {
            "constant_cost" => ModelSixArguments::ConstantCost(self.add(p.to_owned())),
            other => panic!("unexpected six-argument shape {other}"),
        }
    }

    fn builtin(&mut self, name: &str, arity: usize, cpu: &str, mem: &str) -> BuiltinCostingFun {
        use BuiltinCostingFun as B;
        let c = &format!("{name}-cpu-arguments");
        let m = &format!("{name}-memory-arguments");
        match arity {
            1 => B::One(CostingFun::new(self.one(c, cpu), self.one(m, mem))),
            2 => B::Two(CostingFun::new(self.two(c, cpu), self.two(m, mem))),
            3 => B::Three(CostingFun::new(self.three(c, cpu), self.three(m, mem))),
            4 => B::Four(CostingFun::new(self.four(c, cpu), self.four(m, mem))),
            6 => B::Six(CostingFun::new(self.six(c, cpu), self.six(m, mem))),
            other => panic!("unexpected arity {other}"),
        }
    }

    fn pairs(&self) -> impl Iterator<Item = (&str, i64)> {
        self.0.iter().map(|(name, value)| (name.as_str(), *value))
    }
}

#[test]
fn every_builtin_shape_and_parameter_name_matches_the_reference() {
    for (variant, letter) in VARIANTS {
        let mut params = Params::default();
        let mut expected = Vec::new();
        for &(name, variants, cpu, mem) in SHAPES {
            if variants.contains(letter) {
                let fun: DefaultFunction = name.parse().expect("reference builtin name");
                expected.push((fun, params.builtin(name, fun.arity(), cpu, mem)));
            }
        }
        assert_eq!(expected.len(), DefaultFunction::ALL.len(), "{variant:?}");

        let costs = BuiltinCosts::from_named_params(variant, params.pairs()).unwrap();
        for (fun, entry) in &expected {
            assert_eq!(costs.get(*fun), Some(entry), "{fun} in {variant:?}");
        }

        let names: BTreeSet<String> = BuiltinCosts::param_names(variant).into_iter().collect();
        let reference: BTreeSet<String> = params.0.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(names, reference, "{variant:?}");
    }
}

#[test]
fn eval_helpers_pass_sizes_in_order_for_every_builtin() {
    let mut params = Params::default();
    for &(name, variants, cpu, mem) in SHAPES {
        if variants.contains('E') {
            let fun: DefaultFunction = name.parse().expect("reference builtin name");
            params.builtin(name, fun.arity(), cpu, mem);
        }
    }
    let costs = BuiltinCosts::from_named_params(CostModelVariant::E, params.pairs()).unwrap();
    for &fun in DefaultFunction::ALL {
        let (expected, actual) = match costs.get(fun).expect("complete table") {
            BuiltinCostingFun::One(f) => (f.eval(2), costs.eval_one(fun, 2)),
            BuiltinCostingFun::Two(f) => (f.eval(2, 3), costs.eval_two(fun, 2, 3)),
            BuiltinCostingFun::Three(f) => (f.eval(2, 3, 5), costs.eval_three(fun, 2, 3, 5)),
            BuiltinCostingFun::Four(f) => (f.eval(2, 3, 5, 7), costs.eval_four(fun, 2, 3, 5, 7)),
            BuiltinCostingFun::Five(_) => panic!("{fun}: no builtin takes five arguments"),
            BuiltinCostingFun::Six(f) => (
                f.eval(2, 3, 5, 7, 11, 13),
                costs.eval_six(fun, 2, 3, 5, 7, 11, 13),
            ),
        };
        assert_eq!(actual, Some(expected), "{fun}");
    }
}

#[test]
fn every_machine_cost_parameter_sets_its_own_field() {
    // The keys of `cekMachineCosts{A..E}.json`, each with a distinct value.
    let params = [
        ("cekStartupCost-exBudgetCPU", 1),
        ("cekStartupCost-exBudgetMemory", 2),
        ("cekVarCost-exBudgetCPU", 3),
        ("cekVarCost-exBudgetMemory", 4),
        ("cekConstCost-exBudgetCPU", 5),
        ("cekConstCost-exBudgetMemory", 6),
        ("cekLamCost-exBudgetCPU", 7),
        ("cekLamCost-exBudgetMemory", 8),
        ("cekDelayCost-exBudgetCPU", 9),
        ("cekDelayCost-exBudgetMemory", 10),
        ("cekForceCost-exBudgetCPU", 11),
        ("cekForceCost-exBudgetMemory", 12),
        ("cekApplyCost-exBudgetCPU", 13),
        ("cekApplyCost-exBudgetMemory", 14),
        ("cekBuiltinCost-exBudgetCPU", 15),
        ("cekBuiltinCost-exBudgetMemory", 16),
        ("cekConstrCost-exBudgetCPU", 17),
        ("cekConstrCost-exBudgetMemory", 18),
        ("cekCaseCost-exBudgetCPU", 19),
        ("cekCaseCost-exBudgetMemory", 20),
    ];
    let expected = MachineCosts {
        startup: ExBudget::new(1, 2),
        var: ExBudget::new(3, 4),
        constant: ExBudget::new(5, 6),
        lam: ExBudget::new(7, 8),
        delay: ExBudget::new(9, 10),
        force: ExBudget::new(11, 12),
        apply: ExBudget::new(13, 14),
        builtin: ExBudget::new(15, 16),
        constr: ExBudget::new(17, 18),
        case: ExBudget::new(19, 20),
    };
    assert_eq!(MachineCosts::from_named_params(params), Ok(expected));
    assert_eq!(params.map(|(name, _)| name), MachineCosts::param_names());

    let model = CostModel::from_named_params(CostModelVariant::E, params).unwrap();
    assert_eq!(model.machine, expected);
    assert_eq!(model.builtins, BuiltinCosts::empty());
}
