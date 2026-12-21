use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use dashu_int::{IBig, UBig};
use pallas_plutus::uplc::{
    Constant, CostModel, DefaultFunction, EvalOutcome, ExBudget, MachineError, Program,
    SemanticsVariant, Term,
};

struct CountingAlloc;

static RECORDING: AtomicBool = AtomicBool::new(false);
static TOTAL_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static MAX_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if RECORDING.load(Ordering::Acquire) {
            let size = layout.size();
            TOTAL_ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
            MAX_ALLOC_BYTES.fetch_max(size, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if RECORDING.load(Ordering::Acquire) {
            if new_size > layout.size() {
                TOTAL_ALLOC_BYTES.fetch_add(new_size - layout.size(), Ordering::Relaxed);
            }
            MAX_ALLOC_BYTES.fetch_max(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn measure_eval(program: &Program, model: &CostModel) -> (EvalOutcome, usize, usize) {
    TOTAL_ALLOC_BYTES.store(0, Ordering::Relaxed);
    MAX_ALLOC_BYTES.store(0, Ordering::Relaxed);
    RECORDING.store(true, Ordering::Release);
    let outcome = program.eval(model, ExBudget::MAX);
    RECORDING.store(false, Ordering::Release);
    (
        outcome,
        TOTAL_ALLOC_BYTES.load(Ordering::Relaxed),
        MAX_ALLOC_BYTES.load(Ordering::Relaxed),
    )
}

fn make_program(fun: DefaultFunction, args: Vec<Constant>) -> Program {
    let mut term = Arc::new(Term::Builtin(fun));
    for arg in args {
        term = Arc::new(Term::Apply {
            function: term,
            argument: Arc::new(Term::Constant(Arc::new(arg))),
        });
    }
    Program {
        version: (1, 1, 0),
        term: Arc::unwrap_or_clone(term),
    }
}

fn assert_failure(outcome: &EvalOutcome, expected_fun: DefaultFunction, expected_logs: &[&str]) {
    assert!(
        matches!(
            &outcome.result,
            Err(MachineError::BuiltinFailure { builtin, .. }) if *builtin == expected_fun
        ),
        "expected BuiltinFailure({expected_fun}), got {:?}",
        outcome.result
    );
    assert_eq!(outcome.logs, expected_logs);
}

#[test]
fn pre_allocation_limit_checks_avoid_large_allocations() {
    let model = CostModel::unit().with_semantics(SemanticsVariant::G);
    let two_pow_65536 = IBig::from(UBig::ONE << 65_536usize);
    let two_pow_131072 = IBig::from(UBig::ONE << 131_072usize);
    let two_pow_1024 = IBig::from(UBig::ONE << 1024usize);

    // 1. integerToByteString(false, 0, 2^65536)
    let p_65536 = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(false),
            Constant::Integer(IBig::ZERO),
            Constant::Integer(two_pow_65536.clone()),
        ],
    );
    let (out_65536, total_65536, max_65536) = measure_eval(&p_65536, &model);
    assert_failure(
        &out_65536,
        DefaultFunction::IntegerToByteString,
        &[
            "integerToByteString: input too long (maximum is 2^65536-1)",
            "Length required: 8193",
        ],
    );
    assert!(
        max_65536 < 2048,
        "max_alloc for 2^65536 was {max_65536} bytes"
    );
    assert!(
        total_65536 < 4096,
        "total_alloc for 2^65536 was {total_65536} bytes"
    );

    // 2. integerToByteString(false, 0, 2^131072) — allocation must not scale with input size.
    let p_131072 = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(false),
            Constant::Integer(IBig::ZERO),
            Constant::Integer(two_pow_131072),
        ],
    );
    let (out_131072, total_131072, max_131072) = measure_eval(&p_131072, &model);
    assert_failure(
        &out_131072,
        DefaultFunction::IntegerToByteString,
        &[
            "integerToByteString: input too long (maximum is 2^65536-1)",
            "Length required: 16385",
        ],
    );
    assert!(
        max_131072 < 2048,
        "max_alloc for 2^131072 was {max_131072} bytes"
    );
    assert!(
        total_131072 < 4096,
        "total_alloc for 2^131072 was {total_131072} bytes"
    );
    assert_eq!(max_131072, max_65536);

    // 3. integerToByteString(true, 8193, 0)
    let p_width_over = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(true),
            Constant::Integer(IBig::from(8193)),
            Constant::Integer(IBig::ZERO),
        ],
    );
    let (out_width_over, total_width_over, max_width_over) = measure_eval(&p_width_over, &model);
    assert_failure(
        &out_width_over,
        DefaultFunction::IntegerToByteString,
        &[
            "integerToByteString: requested length is too long (maximum is 8192 bytes)",
            "Length requested: 8193",
        ],
    );
    assert!(max_width_over < 2048);
    assert!(total_width_over < 4096);

    // 4. integerToByteString(false, -1, 2^65536)
    let p_width_neg = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(false),
            Constant::Integer(IBig::from(-1)),
            Constant::Integer(two_pow_65536.clone()),
        ],
    );
    let (out_width_neg, total_width_neg, max_width_neg) = measure_eval(&p_width_neg, &model);
    assert_failure(
        &out_width_neg,
        DefaultFunction::IntegerToByteString,
        &[
            "integerToByteString: negative length argument",
            "Length requested: -1",
        ],
    );
    assert!(max_width_neg < 2048);
    assert!(total_width_neg < 4096);

    // 5. replicateByte(8193, 0xaa)
    let p_rep_over = make_program(
        DefaultFunction::ReplicateByte,
        vec![
            Constant::Integer(IBig::from(8193)),
            Constant::Integer(IBig::from(0xaa)),
        ],
    );
    let (out_rep_over, total_rep_over, max_rep_over) = measure_eval(&p_rep_over, &model);
    assert_failure(
        &out_rep_over,
        DefaultFunction::ReplicateByte,
        &[
            "replicateByte: requested length is too long (maximum is 8192 bytes)",
            "Length requested: 8193",
        ],
    );
    assert!(max_rep_over < 2048);
    assert!(total_rep_over < 4096);

    // 6. replicateByte(-1, 0xaa)
    let p_rep_neg = make_program(
        DefaultFunction::ReplicateByte,
        vec![
            Constant::Integer(IBig::from(-1)),
            Constant::Integer(IBig::from(0xaa)),
        ],
    );
    let (out_rep_neg, total_rep_neg, max_rep_neg) = measure_eval(&p_rep_neg, &model);
    assert_failure(
        &out_rep_neg,
        DefaultFunction::ReplicateByte,
        &["replicateByte: negative length requested"],
    );
    assert!(max_rep_neg < 2048);
    assert!(total_rep_neg < 4096);

    // 7. Explicit-width rejection on a multi-limb integer.
    let expected_input_log = format!("Input: {two_pow_1024}");
    let p_explicit_fit = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(true),
            Constant::Integer(IBig::from(2)),
            Constant::Integer(two_pow_1024),
        ],
    );
    let (out_explicit_fit, _total_explicit_fit, max_explicit_fit) =
        measure_eval(&p_explicit_fit, &model);
    assert_failure(
        &out_explicit_fit,
        DefaultFunction::IntegerToByteString,
        &[
            "integerToByteString: cannot represent Integer in given number of bytes",
            &expected_input_log,
            "Bytes requested: 2",
        ],
    );
    assert!(
        max_explicit_fit < 2048,
        "max_alloc for explicit width rejection was {max_explicit_fit} bytes"
    );

    // 8. Boundary success: 2^65536 - 1 converts to 8,192 bytes of 0xff with no logs.
    let p_ok = make_program(
        DefaultFunction::IntegerToByteString,
        vec![
            Constant::Bool(false),
            Constant::Integer(IBig::ZERO),
            Constant::Integer(&two_pow_65536 - IBig::ONE),
        ],
    );
    let out_ok = p_ok.eval(&model, ExBudget::MAX);
    assert!(out_ok.logs.is_empty());
    match out_ok.result.unwrap().discharge() {
        Term::Constant(ref c) => match c.as_ref() {
            Constant::ByteString(bytes) => assert_eq!(bytes.as_slice(), &[0xffu8; 8192]),
            other => panic!("expected ByteString, got {other:?}"),
        },
        other => panic!("expected Constant, got {other:?}"),
    }
}
