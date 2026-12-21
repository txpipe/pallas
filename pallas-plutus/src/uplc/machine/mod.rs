//! Untyped Plutus Core CEK evaluation machine.
//!
//! Implements the abstract machine of `untyped-cek-machine.tex` and
//! `UntypedPlutusCore.Evaluation.Machine.Cek.Internal` (Plutus tag `1.73.0.0`):
//! iterative compute/return transitions, persistent environments, values shared
//! by reference count, restricting budget tracking with slippage batching,
//! `constr`/`case` including casing on built-in constants, iterative discharging,
//! and the built-in function seam.

mod bitwise;
mod bls;
mod builtins;
mod collections;
mod discharge;
mod env;

pub use builtins::{BUILTIN_TABLE, BuiltinContext, BuiltinFn, BuiltinTable, lookup_builtin};
pub use env::Env;

use std::fmt;
use std::sync::Arc;

use crate::uplc::cost::{CostModel, ExBudget, MachineCosts, SemanticsVariant};
use crate::uplc::{Constant, Data, DataView, DefaultFunction, Program, Term};

/// Default step slippage batch size (`defaultSlippage` in `Cek.Internal`).
pub const DEFAULT_SLIPPAGE: u8 = 200;

/// Result of evaluating a UPLC [`Program`] on the CEK machine.
#[derive(Debug, Clone)]
pub struct EvalOutcome {
    /// Final machine value on success, or the machine error on failure.
    ///
    /// Evaluation builds no result term: [`CekValue::discharge`] does, when one is needed.
    pub result: Result<CekValue, MachineError>,
    /// Execution budget charged during evaluation.
    ///
    /// Steps are charged in batches of [`DEFAULT_SLIPPAGE`]. After a run that stops on an
    /// error, this leaves out the steps of the batch the run was in, unless charging that
    /// batch is what ran out of budget.
    pub spent: ExBudget,
    /// Messages emitted by `trace` during evaluation.
    pub logs: Vec<String>,
}

/// Errors returned by the Untyped Plutus Core CEK machine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MachineError {
    /// Execution exhausted the supplied CPU or memory budget (`CekOutOfExError`).
    #[error("execution budget exhausted")]
    OutOfBudget,

    /// An explicit `error` term was evaluated (`CekEvaluationFailure`).
    #[error("evaluation failure")]
    EvaluationFailure,

    /// A free de Bruijn variable was encountered during evaluation (`OpenTermEvaluatedMachineError`).
    #[error("open term evaluated: unbound de Bruijn index {index}")]
    OpenTermEvaluated {
        /// The 1-based de Bruijn index with no binding in the environment.
        index: usize,
    },

    /// `force` was applied to a value that is neither a `delay` nor a polymorphic builtin.
    #[error("attempted to force a non-delayed, non-polymorphic value")]
    NonPolymorphicInstantiation,

    /// A value that is neither a lambda nor a builtin was applied to an argument.
    #[error("attempted to apply a non-function value")]
    NonFunctionalApplication,

    /// `force` was applied to a builtin expecting a value argument.
    #[error("built-in function `{0}` expected a value argument, received force")]
    BuiltinTermArgumentExpected(DefaultFunction),

    /// A value argument was applied to a builtin expecting `force`.
    #[error("built-in function `{0}` expected force, received a value argument")]
    UnexpectedBuiltinTermArgument(DefaultFunction),

    /// `case` scrutinized a value that is neither a `constr` nor a constant.
    #[error("non-constructor value scrutinized in case expression")]
    NonConstrScrutinized,

    /// `case` on a `constr` selected a tag with no corresponding branch.
    #[error("case expression missing branch for constructor tag {tag} ({branch_count} branch(es))")]
    MissingCaseBranch {
        /// Constructor tag.
        tag: u64,
        /// Number of branches in the `case` expression.
        branch_count: usize,
    },

    /// `case` on a built-in constant failed (`CekCaseBuiltinError`).
    #[error("case on built-in constant failed: {0}")]
    CaseBuiltinError(String),

    /// A built-in function failed while unlifting its arguments (`UnliftingMachineError`).
    #[error("built-in argument unlifting error: {0}")]
    UnliftingError(String),

    /// A built-in function failed operationally (e.g. division by zero, out-of-bounds index).
    #[error("built-in function `{builtin}` failed: {message}")]
    BuiltinFailure {
        /// Built-in function that failed.
        builtin: DefaultFunction,
        /// Diagnostic message.
        message: String,
    },

    /// A built-in function has no cost model entry in the active [`CostModel`].
    #[error("missing cost model entry for built-in function `{0}`")]
    MissingBuiltinCost(DefaultFunction),

    /// A built-in function has not yet been implemented in the runtime table.
    #[error("built-in function `{0}` is not implemented")]
    BuiltinNotImplemented(DefaultFunction),
}

/// Immutable sequence of machine values: the fields of a constructor value or the
/// arguments a builtin has received.
///
/// Cloning shares the sequence, so a machine value is copied in constant time however
/// deeply it nests.
#[derive(Clone, Default)]
pub struct CekValues(Option<Arc<Vec<CekValue>>>);

impl CekValues {
    /// Creates an empty sequence.
    pub const fn new() -> Self {
        Self(None)
    }

    /// Empties this sequence, returning its values if no other clone shares them.
    ///
    /// The reference is given up and tested in one step, so of all the clones of one
    /// storage exactly one gets the values, on whichever threads they are dropped.
    fn take_unshared(&mut self) -> Option<Vec<CekValue>> {
        self.0.take().and_then(Arc::into_inner)
    }

    /// Identifies the shared storage, or `0` for an empty sequence.
    fn storage_id(&self) -> usize {
        self.0.as_ref().map_or(0, |arc| Arc::as_ptr(arc) as usize)
    }
}

impl std::ops::Deref for CekValues {
    type Target = [CekValue];

    fn deref(&self) -> &[CekValue] {
        match &self.0 {
            Some(values) => values,
            None => &[],
        }
    }
}

impl From<Vec<CekValue>> for CekValues {
    fn from(values: Vec<CekValue>) -> Self {
        if values.is_empty() {
            Self(None)
        } else {
            Self(Some(Arc::new(values)))
        }
    }
}

impl FromIterator<CekValue> for CekValues {
    fn from_iter<I: IntoIterator<Item = CekValue>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}

/// Writes the values in full up to `DEBUG_LIMIT` bytes, and `..` for the rest.
impl fmt::Debug for CekValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let steps = vec![
            DebugStep::Text("]"),
            DebugStep::Values {
                values: self,
                first: true,
            },
            DebugStep::Text("["),
        ];
        DebugOutput::new(f).write(steps)
    }
}

/// Runtime value manipulated by the CEK machine (`CekValue`).
///
/// Cloning is constant-time: every variant shares what it holds.
#[derive(Clone)]
pub enum CekValue {
    /// Built-in constant (`VCon`).
    Constant(Arc<Constant>),
    /// Delayed term closure (`VDelay`).
    Delay {
        /// Body of the `delay` term.
        body: Arc<Term>,
        /// Captured environment.
        env: Env,
    },
    /// Lambda closure (`VLamAbs`).
    Lambda {
        /// Body of the `lam` term.
        body: Arc<Term>,
        /// Captured environment.
        env: Env,
    },
    /// Evaluated constructor value (`VConstr`).
    Constr {
        /// 0-based constructor tag.
        tag: u64,
        /// Evaluated field values in declaration order.
        fields: CekValues,
    },
    /// Well-formed partial built-in function application (`VBuiltin`).
    Builtin {
        /// Built-in function.
        fun: DefaultFunction,
        /// Number of `force` operations applied so far.
        forces: u8,
        /// Value arguments applied so far in application order.
        args: CekValues,
    },
}

impl CekValue {
    /// Wraps a [`Constant`] in a [`CekValue::Constant`].
    pub fn constant(constant: Constant) -> Self {
        Self::Constant(Arc::new(constant))
    }

    /// Returns a shared [`CekValue::Constant`] for a boolean.
    pub(crate) fn bool(value: bool) -> Self {
        Self::Constant(Constant::bool_arc(value))
    }

    /// Borrows the inner [`Constant`] if this value is [`CekValue::Constant`].
    pub fn as_constant(&self) -> Option<&Constant> {
        match self {
            Self::Constant(c) => Some(c),
            _ => None,
        }
    }

    /// Extracts the inner [`Arc<Constant>`], returning `Err(self)` otherwise.
    pub fn into_constant(self) -> Result<Arc<Constant>, Self> {
        match &self {
            Self::Constant(c) => Ok(Arc::clone(c)),
            _ => Err(self),
        }
    }
}

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            f.write_str("Env([])")
        } else {
            f.write_str("Env(..)")
        }
    }
}

/// Longest `Debug` text of a machine value, in bytes.
const DEBUG_LIMIT: usize = 64 * 1024;

enum DebugStep<'a> {
    /// The values of a sequence still to write, with a comma before each but the first.
    Values {
        values: &'a [CekValue],
        first: bool,
    },
    Text(&'static str),
}

/// `Debug` text of machine values, which ends in `..` if it would pass [`DEBUG_LIMIT`].
struct DebugOutput<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
    /// Bytes that may still be written.
    left: usize,
    /// Whether text was left out.
    cut: bool,
}

impl<'a, 'b> DebugOutput<'a, 'b> {
    fn new(f: &'a mut fmt::Formatter<'b>) -> Self {
        Self {
            f,
            left: DEBUG_LIMIT,
            cut: false,
        }
    }

    /// Writes `steps` from the last to the first, stopping where the text is cut.
    fn write(mut self, steps: Vec<DebugStep<'_>>) -> fmt::Result {
        match self.write_steps(steps) {
            Err(fmt::Error) if self.cut => self.f.write_str(".."),
            result => result,
        }
    }

    fn write_steps(&mut self, mut stack: Vec<DebugStep<'_>>) -> fmt::Result {
        use fmt::Write;

        while let Some(step) = stack.pop() {
            let (values, first) = match step {
                DebugStep::Text(text) => {
                    self.write_str(text)?;
                    continue;
                }
                DebugStep::Values { values, first } => (values, first),
            };
            let Some((value, rest)) = values.split_first() else {
                continue;
            };
            if !first {
                self.write_str(", ")?;
            }
            stack.push(DebugStep::Values {
                values: rest,
                first: false,
            });
            match value {
                CekValue::Constant(c) => write!(self, "Constant({c:?})")?,
                CekValue::Delay { body, env } => {
                    write!(self, "Delay {{ body: {body:?}, env: {env:?} }}")?
                }
                CekValue::Lambda { body, env } => {
                    write!(self, "Lambda {{ body: {body:?}, env: {env:?} }}")?
                }
                CekValue::Constr { tag, fields } => {
                    write!(self, "Constr {{ tag: {tag}, fields: [")?;
                    stack.push(DebugStep::Text("] }"));
                    stack.push(DebugStep::Values {
                        values: fields,
                        first: true,
                    });
                }
                CekValue::Builtin { fun, forces, args } => {
                    write!(self, "Builtin {{ fun: {fun:?}, forces: {forces}, args: [")?;
                    stack.push(DebugStep::Text("] }"));
                    stack.push(DebugStep::Values {
                        values: args,
                        first: true,
                    });
                }
            }
        }
        Ok(())
    }
}

impl fmt::Write for DebugOutput<'_, '_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() <= self.left {
            self.left -= text.len();
            return self.f.write_str(text);
        }
        // The error stops whatever is formatting; `write` tells it from a real one.
        let mut end = std::mem::take(&mut self.left);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.cut = true;
        self.f.write_str(&text[..end])?;
        Err(fmt::Error)
    }
}

/// Writes the value in full up to `DEBUG_LIMIT` bytes, and `..` for the rest: as text, a
/// value that holds another more than once is far larger than it is in memory.
impl fmt::Debug for CekValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let steps = vec![DebugStep::Values {
            values: std::slice::from_ref(self),
            first: true,
        }];
        DebugOutput::new(f).write(steps)
    }
}

#[repr(usize)]
#[derive(Clone, Copy)]
enum StepKind {
    Var = 0,
    Constant = 1,
    Lambda = 2,
    Delay = 3,
    Force = 4,
    Apply = 5,
    Builtin = 6,
    Constr = 7,
    Case = 8,
}

const STEP_KIND_COUNT: usize = 9;

/// Restricting-mode budget tracker with slippage batching (`ExBudgetMode.restricting`
/// and `StepCounter`).
pub(super) struct BudgetTracker {
    restricting: bool,
    initial_cpu: i128,
    initial_mem: i128,
    remaining_cpu: i128,
    remaining_mem: i128,
    step_costs: [ExBudget; STEP_KIND_COUNT],
    counts: [u8; STEP_KIND_COUNT],
    pending_steps: u8,
    slippage: u8,
}

impl BudgetTracker {
    fn new(costs: &MachineCosts, budget: ExBudget, slippage: u8) -> Self {
        let initial_cpu = i128::from(budget.cpu);
        let initial_mem = i128::from(budget.mem);
        Self {
            restricting: true,
            initial_cpu,
            initial_mem,
            remaining_cpu: initial_cpu,
            remaining_mem: initial_mem,
            step_costs: [
                costs.var,
                costs.constant,
                costs.lam,
                costs.delay,
                costs.force,
                costs.apply,
                costs.builtin,
                costs.constr,
                costs.case,
            ],
            counts: [0; STEP_KIND_COUNT],
            pending_steps: 0,
            slippage: slippage.max(1),
        }
    }

    fn counting(costs: &MachineCosts, slippage: u8) -> Self {
        let mut tracker = Self::new(costs, ExBudget::ZERO, slippage);
        tracker.restricting = false;
        tracker
    }

    #[inline]
    pub(super) fn spend(&mut self, cost: ExBudget) -> Result<(), MachineError> {
        self.remaining_cpu -= i128::from(cost.cpu);
        self.remaining_mem -= i128::from(cost.mem);
        if self.restricting && (self.remaining_cpu < 0 || self.remaining_mem < 0) {
            return Err(MachineError::OutOfBudget);
        }
        Ok(())
    }

    #[inline]
    pub(super) fn restricting_remaining(&self) -> Option<(i128, i128)> {
        self.restricting
            .then_some((self.remaining_cpu, self.remaining_mem))
    }

    #[inline]
    fn step(&mut self, kind: StepKind) -> Result<(), MachineError> {
        self.counts[kind as usize] += 1;
        self.pending_steps += 1;
        if self.pending_steps >= self.slippage {
            self.flush()?;
        }
        Ok(())
    }

    #[inline(never)]
    fn flush(&mut self) -> Result<(), MachineError> {
        if self.pending_steps == 0 {
            return Ok(());
        }
        for (idx, count) in self.counts.iter_mut().enumerate() {
            if *count != 0 {
                let n = i128::from(*count);
                let cost = self.step_costs[idx];
                self.remaining_cpu -= n * i128::from(cost.cpu);
                self.remaining_mem -= n * i128::from(cost.mem);
                *count = 0;
            }
        }
        self.pending_steps = 0;
        if self.restricting && (self.remaining_cpu < 0 || self.remaining_mem < 0) {
            return Err(MachineError::OutOfBudget);
        }
        Ok(())
    }

    fn spent(&self) -> ExBudget {
        let cpu = (self.initial_cpu - self.remaining_cpu)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let mem = (self.initial_mem - self.remaining_mem)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        ExBudget::new(cpu, mem)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseConstantMode {
    Unavailable,
    NoData,
    All,
}

fn case_constant_mode(semantics: SemanticsVariant, version: (u32, u32, u32)) -> CaseConstantMode {
    match semantics {
        SemanticsVariant::A | SemanticsVariant::B | SemanticsVariant::C => {
            CaseConstantMode::Unavailable
        }
        SemanticsVariant::D | SemanticsVariant::E => CaseConstantMode::NoData,
        SemanticsVariant::F | SemanticsVariant::G => {
            if version >= (1, 2, 0) {
                CaseConstantMode::All
            } else {
                CaseConstantMode::NoData
            }
        }
    }
}

enum CaseArgs {
    None,
    One(CekValue),
    Two(CekValue, CekValue),
}

/// Selects the branch and its arguments for `case` on a built-in constant.
///
/// Every extracted component (a list's tail, a pair's parts, or a `Data`
/// constructor's field list) is shared with the constant in constant time.
fn case_constant<'a>(
    mode: CaseConstantMode,
    constant: &Constant,
    branches: &'a [Arc<Term>],
) -> Result<(&'a Term, CaseArgs), MachineError> {
    if mode == CaseConstantMode::Unavailable {
        return Err(MachineError::CaseBuiltinError(
            "case on built-in constants is not supported in this protocol version".into(),
        ));
    }

    let len = branches.len();
    match constant {
        Constant::Unit => {
            if len == 1 {
                Ok((&branches[0], CaseArgs::None))
            } else {
                Err(MachineError::CaseBuiltinError(format!(
                    "casing on unit requires 1 branch, got {len}"
                )))
            }
        }
        Constant::Bool(b) => match (*b, len) {
            (false, 1 | 2) => Ok((&branches[0], CaseArgs::None)),
            (true, 2) => Ok((&branches[1], CaseArgs::None)),
            _ => Err(MachineError::CaseBuiltinError(format!(
                "case on bool {b} is out of bounds for {len} branch(es)"
            ))),
        },
        Constant::Integer(n) => {
            let Some(idx) = usize::try_from(n).ok().filter(|&i| i < len) else {
                return Err(MachineError::CaseBuiltinError(format!(
                    "case on integer {n} is out of bounds for {len} branch(es)"
                )));
            };
            Ok((&branches[idx], CaseArgs::None))
        }
        Constant::List(elem_ty, items) if len == 1 || len == 2 => match items.split_first() {
            Some((head, tail)) => Ok((
                &branches[0],
                CaseArgs::Two(
                    CekValue::Constant(Arc::clone(head)),
                    CekValue::constant(Constant::List(Arc::clone(elem_ty), tail.clone())),
                ),
            )),
            None if len == 2 => Ok((&branches[1], CaseArgs::None)),
            None => Err(MachineError::CaseBuiltinError(
                "expected non-empty list for single-branch case".into(),
            )),
        },
        Constant::List(_, _) => Err(MachineError::CaseBuiltinError(format!(
            "casing on list requires 1 or 2 branches, got {len}"
        ))),
        Constant::Pair(fst, snd) => {
            if len == 1 {
                Ok((
                    &branches[0],
                    CaseArgs::Two(
                        CekValue::Constant(Arc::clone(fst)),
                        CekValue::Constant(Arc::clone(snd)),
                    ),
                ))
            } else {
                Err(MachineError::CaseBuiltinError(format!(
                    "casing on pair requires 1 branch, got {len}"
                )))
            }
        }
        Constant::Data(data) => {
            if mode != CaseConstantMode::All {
                return Err(MachineError::CaseBuiltinError(
                    "casing on data is not supported".into(),
                ));
            }
            let DataView::Constr(tag, fields) = data.view() else {
                return Err(MachineError::CaseBuiltinError(
                    "casing on data only supports Constr values".into(),
                ));
            };
            let Some(idx) = usize::try_from(tag).ok().filter(|&i| i < len) else {
                return Err(MachineError::CaseBuiltinError(format!(
                    "case on Data.Constr {tag} is out of bounds for {len} branch(es)"
                )));
            };
            let list = CekValue::constant(Constant::List(
                crate::uplc::Type::data_arc(),
                fields.as_constant_list().clone(),
            ));
            Ok((&branches[idx], CaseArgs::One(list)))
        }
        other => Err(MachineError::CaseBuiltinError(format!(
            "constant type {:?} is not supported in case",
            other.ty()
        ))),
    }
}

#[derive(Clone)]
enum TermRef<'a> {
    Borrowed(&'a Term),
    Owned(Arc<Term>),
}

impl<'a> TermRef<'a> {
    #[inline]
    fn as_ref_term(&self) -> &Term {
        match self {
            Self::Borrowed(t) => t,
            Self::Owned(arc) => arc,
        }
    }

    #[inline]
    fn sub_arc(&self, f: impl FnOnce(&Term) -> &Arc<Term>) -> TermRef<'a> {
        match self {
            Self::Borrowed(t) => TermRef::Borrowed(f(t)),
            Self::Owned(arc) => TermRef::Owned(Arc::clone(f(arc))),
        }
    }

    #[inline]
    fn sub_opt_arc(&self, f: impl FnOnce(&Term) -> Option<&Arc<Term>>) -> Option<TermRef<'a>> {
        match self {
            Self::Borrowed(t) => f(t).map(|c| TermRef::Borrowed(c.as_ref())),
            Self::Owned(arc) => f(arc).map(|c| TermRef::Owned(Arc::clone(c))),
        }
    }
}

enum Frame<'a> {
    AwaitFunTerm {
        arg: TermRef<'a>,
        env: Env,
    },
    AwaitArg(CekValue),
    AwaitFunValue(CekValue),
    /// The fields of a constructor value from `next` on, still to be passed to a `case`
    /// branch. They are shared with the value, so the frame is the same size for any count.
    AwaitFunFields {
        fields: CekValues,
        next: usize,
    },
    Force,
    Constr {
        term: TermRef<'a>,
        env: Env,
        next: usize,
        evaluated: Vec<CekValue>,
    },
    Cases {
        term: TermRef<'a>,
        env: Env,
    },
}

enum State<'a> {
    Compute { term: TermRef<'a>, env: Env },
    Return(CekValue),
}

fn eval_with_tracker(
    program: &Program,
    costs: &CostModel,
    mut tracker: BudgetTracker,
    table: &BuiltinTable,
) -> EvalOutcome {
    let mut logs = Vec::new();
    let case_mode = case_constant_mode(costs.semantics, program.version);

    // Only a run that returns a value is charged for the steps of its last, partial batch.
    let result = tracker
        .spend(costs.machine.startup)
        .and_then(|()| {
            run_cek(
                &program.term,
                case_mode,
                costs,
                &mut tracker,
                &mut logs,
                table,
            )
        })
        .and_then(|value| tracker.flush().map(|()| value));

    EvalOutcome {
        result,
        spent: tracker.spent(),
        logs,
    }
}

fn eval_with_config(
    program: &Program,
    costs: &CostModel,
    budget: ExBudget,
    slippage: u8,
    table: &BuiltinTable,
) -> EvalOutcome {
    eval_with_tracker(
        program,
        costs,
        BudgetTracker::new(&costs.machine, budget, slippage),
        table,
    )
}

#[cfg(test)]
thread_local! {
    /// Most frames the stack has held between two transitions on this thread.
    static PEAK_FRAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn run_cek<'a>(
    root: &'a Term,
    case_mode: CaseConstantMode,
    costs: &CostModel,
    budget: &mut BudgetTracker,
    logs: &mut Vec<String>,
    table: &BuiltinTable,
) -> Result<CekValue, MachineError> {
    let mut stack: Vec<Frame<'a>> = Vec::with_capacity(16);
    let mut state = State::Compute {
        term: TermRef::Borrowed(root),
        env: Env::empty(),
    };

    loop {
        #[cfg(test)]
        PEAK_FRAMES.set(PEAK_FRAMES.get().max(stack.len()));

        state = match state {
            State::Compute { term, env } => match term.as_ref_term() {
                Term::Var(index) => {
                    let index = *index;
                    budget.step(StepKind::Var)?;
                    let value = env
                        .get(index)
                        .ok_or(MachineError::OpenTermEvaluated { index })?;
                    State::Return(value.clone())
                }
                Term::Constant(constant) => {
                    let constant = Arc::clone(constant);
                    budget.step(StepKind::Constant)?;
                    State::Return(CekValue::Constant(constant))
                }
                Term::Lambda(body) => {
                    let body = Arc::clone(body);
                    budget.step(StepKind::Lambda)?;
                    State::Return(CekValue::Lambda { body, env })
                }
                Term::Delay(body) => {
                    let body = Arc::clone(body);
                    budget.step(StepKind::Delay)?;
                    State::Return(CekValue::Delay { body, env })
                }
                Term::Force(_) => {
                    budget.step(StepKind::Force)?;
                    let next = term.sub_arc(|t| match t {
                        Term::Force(b) => b,
                        _ => unreachable!(),
                    });
                    stack.push(Frame::Force);
                    State::Compute { term: next, env }
                }
                Term::Apply { .. } => {
                    budget.step(StepKind::Apply)?;
                    let (fun_ref, arg_ref) = match &term {
                        TermRef::Borrowed(Term::Apply { function, argument }) => {
                            (TermRef::Borrowed(function), TermRef::Borrowed(argument))
                        }
                        TermRef::Owned(arc) => match arc.as_ref() {
                            Term::Apply { function, argument } => (
                                TermRef::Owned(Arc::clone(function)),
                                TermRef::Owned(Arc::clone(argument)),
                            ),
                            _ => unreachable!(),
                        },
                        _ => unreachable!(),
                    };
                    stack.push(Frame::AwaitFunTerm {
                        arg: arg_ref,
                        env: env.clone(),
                    });
                    State::Compute { term: fun_ref, env }
                }
                Term::Builtin(fun) => {
                    let fun = *fun;
                    budget.step(StepKind::Builtin)?;
                    State::Return(CekValue::Builtin {
                        fun,
                        forces: 0,
                        args: CekValues::new(),
                    })
                }
                Term::Constr { tag, fields } => {
                    let tag = *tag;
                    let len = fields.len();
                    budget.step(StepKind::Constr)?;
                    if len > 0 {
                        let first_ref = term.sub_arc(|t| match t {
                            Term::Constr { fields, .. } => &fields[0],
                            _ => unreachable!(),
                        });
                        let evaluated = Vec::with_capacity(len.min(64));
                        stack.push(Frame::Constr {
                            term,
                            env: env.clone(),
                            next: 1,
                            evaluated,
                        });
                        State::Compute {
                            term: first_ref,
                            env,
                        }
                    } else {
                        State::Return(CekValue::Constr {
                            tag,
                            fields: CekValues::new(),
                        })
                    }
                }
                Term::Case { .. } => {
                    budget.step(StepKind::Case)?;
                    let scrut_ref = term.sub_arc(|t| match t {
                        Term::Case { scrutinee, .. } => scrutinee,
                        _ => unreachable!(),
                    });
                    stack.push(Frame::Cases {
                        term,
                        env: env.clone(),
                    });
                    State::Compute {
                        term: scrut_ref,
                        env,
                    }
                }
                Term::Error => return Err(MachineError::EvaluationFailure),
            },
            State::Return(value) => match stack.pop() {
                None => return Ok(value),
                Some(Frame::Force) => force_value(value, costs, budget, logs, table)?,
                Some(Frame::AwaitFunTerm { arg, env }) => {
                    stack.push(Frame::AwaitArg(value));
                    State::Compute { term: arg, env }
                }
                Some(Frame::AwaitArg(fun)) => apply_value(fun, value, costs, budget, logs, table)?,
                Some(Frame::AwaitFunValue(arg)) => {
                    apply_value(value, arg, costs, budget, logs, table)?
                }
                Some(Frame::AwaitFunFields { fields, next }) => {
                    let arg = fields[next].clone();
                    if next + 1 < fields.len() {
                        stack.push(Frame::AwaitFunFields {
                            fields,
                            next: next + 1,
                        });
                    }
                    apply_value(value, arg, costs, budget, logs, table)?
                }
                Some(Frame::Constr {
                    term,
                    env,
                    next,
                    mut evaluated,
                }) => {
                    evaluated.push(value);
                    let tag = match term.as_ref_term() {
                        Term::Constr { tag, .. } => *tag,
                        _ => unreachable!("Frame::Constr always holds Term::Constr"),
                    };
                    if let Some(next_term) = term.sub_opt_arc(|t| match t {
                        Term::Constr { fields, .. } => fields.get(next),
                        _ => unreachable!(),
                    }) {
                        let next_env = env.clone();
                        stack.push(Frame::Constr {
                            term,
                            env,
                            next: next + 1,
                            evaluated,
                        });
                        State::Compute {
                            term: next_term,
                            env: next_env,
                        }
                    } else {
                        State::Return(CekValue::Constr {
                            tag,
                            fields: evaluated.into(),
                        })
                    }
                }
                Some(Frame::Cases { term, env }) => match &value {
                    CekValue::Constr { tag, fields } => {
                        let tag = *tag;
                        let branch_count = match term.as_ref_term() {
                            Term::Case { branches, .. } => branches.len(),
                            _ => unreachable!("Frame::Cases always holds Term::Case"),
                        };
                        let Some(branch_ref) = term.sub_opt_arc(|t| match t {
                            Term::Case { branches, .. } => {
                                usize::try_from(tag).ok().and_then(|i| branches.get(i))
                            }
                            _ => unreachable!(),
                        }) else {
                            return Err(MachineError::MissingCaseBranch { tag, branch_count });
                        };
                        if !fields.is_empty() {
                            stack.push(Frame::AwaitFunFields {
                                fields: fields.clone(),
                                next: 0,
                            });
                        }
                        State::Compute {
                            term: branch_ref,
                            env,
                        }
                    }
                    CekValue::Constant(constant) => {
                        let (branch_ref, args) = match &term {
                            TermRef::Borrowed(Term::Case { branches, .. }) => {
                                let (branch, args) = case_constant(case_mode, constant, branches)?;
                                (TermRef::Borrowed(branch), args)
                            }
                            TermRef::Owned(arc) => match arc.as_ref() {
                                Term::Case { branches, .. } => {
                                    let (branch, args) =
                                        case_constant(case_mode, constant, branches)?;
                                    let branch_arc = branches
                                        .iter()
                                        .find(|b| std::ptr::eq(b.as_ref(), branch))
                                        .expect("selected branch");
                                    (TermRef::Owned(Arc::clone(branch_arc)), args)
                                }
                                _ => unreachable!("Frame::Cases always holds Term::Case"),
                            },
                            _ => unreachable!("Frame::Cases always holds Term::Case"),
                        };
                        match args {
                            CaseArgs::None => {}
                            CaseArgs::One(a) => stack.push(Frame::AwaitFunValue(a)),
                            CaseArgs::Two(a, b) => {
                                stack.push(Frame::AwaitFunValue(b));
                                stack.push(Frame::AwaitFunValue(a));
                            }
                        }
                        State::Compute {
                            term: branch_ref,
                            env,
                        }
                    }
                    _ => return Err(MachineError::NonConstrScrutinized),
                },
            },
        };
    }
}

fn force_value<'a>(
    mut value: CekValue,
    costs: &CostModel,
    budget: &mut BudgetTracker,
    logs: &mut Vec<String>,
    table: &BuiltinTable,
) -> Result<State<'a>, MachineError> {
    match &mut value {
        CekValue::Delay { body, env } => Ok(State::Compute {
            term: TermRef::Owned(Arc::clone(body)),
            env: std::mem::take(env),
        }),
        CekValue::Builtin { fun, forces, args } => {
            let fun = *fun;
            if usize::from(*forces) < fun.force_count() {
                *forces += 1;
                if usize::from(*forces) == fun.force_count() && args.len() == fun.arity() {
                    let owned = match args.0.take() {
                        None => Vec::new(),
                        Some(arc) => {
                            Arc::try_unwrap(arc).unwrap_or_else(|shared| shared.as_ref().clone())
                        }
                    };
                    invoke_builtin(fun, owned, costs, budget, logs, table)
                } else {
                    Ok(State::Return(value))
                }
            } else {
                Err(MachineError::BuiltinTermArgumentExpected(fun))
            }
        }
        _ => Err(MachineError::NonPolymorphicInstantiation),
    }
}

fn apply_value<'a>(
    mut fun: CekValue,
    arg: CekValue,
    costs: &CostModel,
    budget: &mut BudgetTracker,
    logs: &mut Vec<String>,
    table: &BuiltinTable,
) -> Result<State<'a>, MachineError> {
    match &mut fun {
        CekValue::Lambda { body, env } => Ok(State::Compute {
            term: TermRef::Owned(Arc::clone(body)),
            env: std::mem::take(env).into_cons(arg),
        }),
        CekValue::Builtin {
            fun: builtin,
            forces,
            args,
        } => {
            let builtin = *builtin;
            if usize::from(*forces) < builtin.force_count() {
                return Err(MachineError::UnexpectedBuiltinTermArgument(builtin));
            }
            let arity = builtin.arity();
            if args.len() + 1 == arity {
                let mut vec = match args.0.take() {
                    None => Vec::with_capacity(1),
                    Some(arc) => Arc::try_unwrap(arc).unwrap_or_else(|shared| {
                        let mut v = Vec::with_capacity(arity);
                        v.extend(shared.iter().cloned());
                        v
                    }),
                };
                vec.push(arg);
                invoke_builtin(builtin, vec, costs, budget, logs, table)
            } else {
                if let Some(arc) = args.0.as_mut() {
                    if let Some(v) = Arc::get_mut(arc) {
                        v.push(arg);
                    } else {
                        let mut v = Vec::with_capacity(arity);
                        v.extend(arc.iter().cloned());
                        v.push(arg);
                        *arc = Arc::new(v);
                    }
                } else {
                    let mut v = Vec::with_capacity(arity);
                    v.push(arg);
                    args.0 = Some(Arc::new(v));
                }
                Ok(State::Return(fun))
            }
        }
        _ => Err(MachineError::NonFunctionalApplication),
    }
}

fn invoke_builtin<'a>(
    fun: DefaultFunction,
    args: Vec<CekValue>,
    costs: &CostModel,
    budget: &mut BudgetTracker,
    logs: &mut Vec<String>,
    table: &BuiltinTable,
) -> Result<State<'a>, MachineError> {
    if costs.builtins.get(fun).is_none() {
        return Err(MachineError::MissingBuiltinCost(fun));
    }
    let mut ctx = BuiltinContext::new(costs, budget, logs);
    let res = table[fun.tag() as usize](&mut ctx, args)?;
    Ok(State::Return(res))
}

impl Program {
    /// Evaluates this program on the CEK machine under `costs` and a restricting `budget`.
    ///
    /// A successful outcome holds the final machine value, not a term.
    pub fn eval(&self, costs: &CostModel, budget: ExBudget) -> EvalOutcome {
        eval_with_config(self, costs, budget, DEFAULT_SLIPPAGE, &BUILTIN_TABLE)
    }

    /// Evaluates this program on the CEK machine in counting mode (`ExBudgetMode.counting`).
    ///
    /// Accumulates execution costs with saturating `i64` arithmetic without failing on budget
    /// exhaustion.
    pub fn eval_counting(&self, costs: &CostModel) -> EvalOutcome {
        eval_with_tracker(
            self,
            costs,
            BudgetTracker::counting(&costs.machine, DEFAULT_SLIPPAGE),
            &BUILTIN_TABLE,
        )
    }

    /// Applies a [`Data`] argument to this program's root term.
    pub fn apply_data(self, data: Data) -> Self {
        Self {
            version: self.version,
            term: Term::Apply {
                function: Arc::new(self.term),
                argument: Arc::new(Term::Constant(Arc::new(Constant::Data(data)))),
            },
        }
    }
}

#[cfg(test)]
mod tests;
