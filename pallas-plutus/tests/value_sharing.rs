mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use common::default_cost_model_for_testing;
use dashu_int::IBig;
use pallas_codec::utils::KeyValuePairs;
use pallas_plutus::uplc::{
    Constant, ConstantList, CostModel, DefaultFunction, ExBudget, Program, Term, Type, Value,
};
use pallas_primitives::{BigInt, BoundedBytes, Int, PlutusData};

struct CountingAlloc;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[derive(Debug, Clone, Copy)]
struct AllocStats {
    count: usize,
    bytes: usize,
}

fn measure<R>(f: impl FnOnce() -> R) -> (R, AllocStats) {
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    ALLOC_BYTES.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let result = f();
    COUNTING.store(false, Ordering::SeqCst);
    let stats = AllocStats {
        count: ALLOC_COUNT.load(Ordering::SeqCst),
        bytes: ALLOC_BYTES.load(Ordering::SeqCst),
    };
    (result, stats)
}

fn build_value(costs: &CostModel, policies: usize, tokens_per_policy: usize) -> Arc<Constant> {
    let mut outer = BTreeMap::new();
    for p in 0..policies {
        let mut inner = BTreeMap::new();
        for t in 0..tokens_per_policy {
            inner.insert((t as u16).to_be_bytes().to_vec(), 10i128);
        }
        outer.insert((p as u16).to_be_bytes().to_vec(), inner);
    }
    let data = PlutusData::Map(KeyValuePairs::Def(
        outer
            .into_iter()
            .map(|(c, ts)| {
                let inner = ts
                    .into_iter()
                    .map(|(t, q)| {
                        (
                            PlutusData::BoundedBytes(BoundedBytes::from(t)),
                            PlutusData::BigInt(BigInt::Int(Int::from(q as i64))),
                        )
                    })
                    .collect();
                (
                    PlutusData::BoundedBytes(BoundedBytes::from(c)),
                    PlutusData::Map(KeyValuePairs::Def(inner)),
                )
            })
            .collect(),
    ));
    let prog = Program {
        version: (1, 1, 0),
        term: Term::Apply {
            function: Arc::new(Term::Builtin(DefaultFunction::UnValueData)),
            argument: Arc::new(Term::Constant(Arc::new(Constant::Data(data)))),
        },
    };
    let outcome = prog.eval(costs, ExBudget::MAX);
    let c = outcome
        .result
        .expect("unValueData build")
        .as_constant()
        .cloned()
        .expect("constant value");
    match &c {
        Constant::Value(v) => assert_eq!(v.total_size(), policies * tokens_per_policy),
        other => panic!("expected Value, got {other:?}"),
    }
    Arc::new(c)
}

fn apply_program(fun: DefaultFunction, args: Vec<Arc<Constant>>) -> Program {
    let mut term = Arc::new(Term::Builtin(fun));
    for arg in args {
        term = Arc::new(Term::Apply {
            function: term,
            argument: Arc::new(Term::Constant(arg)),
        });
    }
    Program {
        version: (1, 1, 0),
        term: (*term).clone(),
    }
}

fn bytes_list(items: &[u16]) -> Arc<Constant> {
    let list: ConstantList = items
        .iter()
        .map(|id| Constant::ByteString(id.to_be_bytes().to_vec()))
        .collect();
    Arc::new(Constant::List(Arc::new(Type::ByteString), list))
}

fn eval_measured(costs: &CostModel, prog: &Program) -> AllocStats {
    let (outcome, stats) = measure(|| prog.eval(costs, ExBudget::MAX));
    assert!(
        outcome.result.is_ok(),
        "evaluation failed: {:?}",
        outcome.result
    );
    drop(outcome);
    stats
}

fn assert_insert_coin_bounded(costs: &CostModel) {
    let wide_small = build_value(costs, 256, 1);
    let wide_large = build_value(costs, 4_096, 1);
    let deep_small = build_value(costs, 1, 256);
    let deep_large = build_value(costs, 1, 4_096);

    for (label, small, large, existing_p, existing_t, new_p, new_t, miss_p, miss_t) in [
        (
            "wide",
            &wide_small,
            &wide_large,
            100u16,
            0u16,
            5_000u16,
            0u16,
            6_000u16,
            0u16,
        ),
        (
            "deep",
            &deep_small,
            &deep_large,
            0u16,
            100u16,
            0u16,
            5_000u16,
            0u16,
            6_000u16,
        ),
    ] {
        // Insert new entry: O(log N).
        let p_new_small = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(new_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(new_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(7))),
                Arc::clone(small),
            ],
        );
        let p_new_large = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(new_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(new_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(7))),
                Arc::clone(large),
            ],
        );
        let s_new = eval_measured(costs, &p_new_small);
        let l_new = eval_measured(costs, &p_new_large);
        assert!(
            l_new.bytes < 16 * 1024 && l_new.bytes < 2 * s_new.bytes + 2048,
            "{label} insert new not logarithmic: small={s_new:?}, large={l_new:?}"
        );

        // Update existing entry: O(log N).
        let p_upd_small = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(99))),
                Arc::clone(small),
            ],
        );
        let p_upd_large = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(99))),
                Arc::clone(large),
            ],
        );
        let s_upd = eval_measured(costs, &p_upd_small);
        let l_upd = eval_measured(costs, &p_upd_large);
        assert!(
            l_upd.bytes < 16 * 1024 && l_upd.bytes < 2 * s_upd.bytes + 2048,
            "{label} update not logarithmic: small={s_upd:?}, large={l_upd:?}"
        );

        // Delete existing entry (amount 0): O(log N).
        let p_del_small = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(0))),
                Arc::clone(small),
            ],
        );
        let p_del_large = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(0))),
                Arc::clone(large),
            ],
        );
        let s_del = eval_measured(costs, &p_del_small);
        let l_del = eval_measured(costs, &p_del_large);
        assert!(
            l_del.bytes < 16 * 1024 && l_del.bytes < 2 * s_del.bytes + 2048,
            "{label} delete not logarithmic: small={s_del:?}, large={l_del:?}"
        );

        // No-op update (same quantity): size-invariant O(1) allocation.
        let p_noop_small = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(10))),
                Arc::clone(small),
            ],
        );
        let p_noop_large = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(existing_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(existing_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(10))),
                Arc::clone(large),
            ],
        );
        let s_noop = eval_measured(costs, &p_noop_small);
        let l_noop = eval_measured(costs, &p_noop_large);
        assert_eq!(
            l_noop.bytes, s_noop.bytes,
            "{label} noop update allocated differently: small={s_noop:?}, large={l_noop:?}"
        );

        // Missing-key/missing-policy delete (amount 0): size-invariant O(1) allocation.
        let p_miss_small = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(miss_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(miss_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(0))),
                Arc::clone(small),
            ],
        );
        let p_miss_large = apply_program(
            DefaultFunction::InsertCoin,
            vec![
                Arc::new(Constant::ByteString(miss_p.to_be_bytes().to_vec())),
                Arc::new(Constant::ByteString(miss_t.to_be_bytes().to_vec())),
                Arc::new(Constant::Integer(IBig::from(0))),
                Arc::clone(large),
            ],
        );
        let s_miss = eval_measured(costs, &p_miss_small);
        let l_miss = eval_measured(costs, &p_miss_large);
        assert_eq!(
            l_miss.bytes, s_miss.bytes,
            "{label} missing delete allocated differently: small={s_miss:?}, large={l_miss:?}"
        );
    }

    // Keep inputs alive through measurement so Arc<Constant> stays shared.
    assert!(matches!(wide_small.as_ref(), Constant::Value(v) if v.total_size() == 256));
    assert!(matches!(wide_large.as_ref(), Constant::Value(v) if v.total_size() == 4_096));
    assert!(matches!(deep_small.as_ref(), Constant::Value(v) if v.total_size() == 256));
    assert!(matches!(deep_large.as_ref(), Constant::Value(v) if v.total_size() == 4_096));
    let _ = Value::empty();
}

fn assert_policy_filters_bounded(costs: &CostModel) {
    // Varying inner token count must not change keepPolicies or dropPolicies allocations.
    let inner_small = build_value(costs, 16, 16);
    let inner_large = build_value(costs, 16, 256);

    let keep8 = bytes_list(&[0, 2, 4, 6, 8, 10, 12, 14]);
    let ks = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::KeepPolicies,
            vec![Arc::clone(&keep8), Arc::clone(&inner_small)],
        ),
    );
    let kl = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::KeepPolicies,
            vec![Arc::clone(&keep8), Arc::clone(&inner_large)],
        ),
    );
    assert_eq!(ks.bytes, kl.bytes, "keepPolicies copied inner tokens");
    assert_eq!(ks.count, kl.count, "keepPolicies allocated per inner token");

    let drop4 = bytes_list(&[1, 5, 9, 13]);
    let ds = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&drop4), Arc::clone(&inner_small)],
        ),
    );
    let dl = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&drop4), Arc::clone(&inner_large)],
        ),
    );
    assert_eq!(ds.bytes, dl.bytes, "dropPolicies copied inner tokens");
    assert_eq!(ds.count, dl.count, "dropPolicies allocated per inner token");

    // Varying outer policy count: keepPolicies is O(K), dropPolicies is O(K log P),
    // and dropping missing policies is size-invariant.
    let outer_small = build_value(costs, 256, 4);
    let outer_large = build_value(costs, 4_096, 4);
    let pick4 = bytes_list(&[10, 50, 100, 200]);

    let oks = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::KeepPolicies,
            vec![Arc::clone(&pick4), Arc::clone(&outer_small)],
        ),
    );
    let okl = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::KeepPolicies,
            vec![Arc::clone(&pick4), Arc::clone(&outer_large)],
        ),
    );
    assert_eq!(
        oks.bytes, okl.bytes,
        "keepPolicies allocation depended on outer policy count: small={oks:?}, large={okl:?}"
    );

    let ods = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&pick4), Arc::clone(&outer_small)],
        ),
    );
    let odl = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&pick4), Arc::clone(&outer_large)],
        ),
    );
    assert!(
        odl.bytes < 24 * 1024 && odl.bytes < 2 * ods.bytes + 4096,
        "dropPolicies not logarithmic in outer policy count: small={ods:?}, large={odl:?}"
    );

    let miss4 = bytes_list(&[5_000, 5_001, 5_002, 5_003]);
    let oms = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&miss4), Arc::clone(&outer_small)],
        ),
    );
    let oml = eval_measured(
        costs,
        &apply_program(
            DefaultFunction::DropPolicies,
            vec![Arc::clone(&miss4), Arc::clone(&outer_large)],
        ),
    );
    assert_eq!(
        oms.bytes, oml.bytes,
        "dropPolicies on missing ids allocated differently: small={oms:?}, large={oml:?}"
    );
}

#[test]
fn value_updates_and_policy_filters_have_bounded_allocation() {
    let costs = default_cost_model_for_testing();
    assert_insert_coin_bounded(&costs);
    assert_policy_filters_bounded(&costs);
}
