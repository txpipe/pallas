//! Costing function shapes and saturating `i64` arithmetic.
//!
//! Mirrors `PlutusCore.Evaluation.Machine.CostingFun.Core` and `Data.SatInt`
//! (Plutus tag `1.73.0.0`). Every arithmetic operation saturates at
//! `[i64::MIN, i64::MAX]` in the same left-to-right evaluation order as the
//! Haskell reference.

use super::ExBudget;
use super::size::{ExMemoryUsage, SizeStream};

#[cfg(test)]
thread_local! {
    static CHUNKS_CACHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_chunk_cache_counter() {
    CHUNKS_CACHED.with(|c| c.set(0));
}

#[cfg(test)]
pub(crate) fn chunks_cached() -> usize {
    CHUNKS_CACHED.with(std::cell::Cell::get)
}

enum LazyArgState<'a> {
    Uninit,
    Single(i64),
    Streamed {
        chunks: Vec<i64>,
        sum: i64,
        tail: Option<SizeStream<'a>>,
    },
}

/// Lazily evaluates an argument's size stream, preserving chunk boundaries across CPU and memory
/// models so streamed costing matches the reference's saturating arithmetic order.
struct LazyArg<'a, T: ?Sized> {
    value: &'a T,
    cache_chunks: bool,
    state: LazyArgState<'a>,
}

impl<'a, T: ExMemoryUsage + ?Sized> LazyArg<'a, T> {
    #[inline]
    fn new(value: &'a T, cache_chunks: bool) -> Self {
        Self {
            value,
            cache_chunks,
            state: LazyArgState::Uninit,
        }
    }

    #[inline]
    fn stop_caching_new_chunks(&mut self) {
        self.cache_chunks = false;
    }

    #[inline]
    fn ensure_init(&mut self) {
        if matches!(self.state, LazyArgState::Uninit) {
            match self.value.memory_usage_stream().into_single() {
                Ok(v) => self.state = LazyArgState::Single(v),
                Err(stream) => {
                    self.state = LazyArgState::Streamed {
                        chunks: Vec::new(),
                        sum: 0,
                        tail: Some(stream),
                    };
                }
            }
        }
    }

    #[inline]
    fn pull_next(&mut self) -> Option<i64> {
        let LazyArgState::Streamed { chunks, sum, tail } = &mut self.state else {
            return None;
        };
        let stream = tail.as_mut()?;
        match stream.next() {
            Some(chunk) => {
                debug_assert!(chunk >= 0);
                *sum = sum.saturating_add(chunk);
                if self.cache_chunks {
                    #[cfg(test)]
                    CHUNKS_CACHED.with(|c| c.set(c.get() + 1));
                    chunks.push(chunk);
                }
                Some(chunk)
            }
            None => {
                *tail = None;
                None
            }
        }
    }

    #[inline]
    fn chunk_at(&mut self, index: usize) -> Option<i64> {
        self.ensure_init();
        match &self.state {
            LazyArgState::Uninit => unreachable!(),
            LazyArgState::Single(v) => (index == 0).then_some(*v),
            LazyArgState::Streamed { chunks, .. } => {
                if let Some(&chunk) = chunks.get(index) {
                    return Some(chunk);
                }
                self.pull_next()
            }
        }
    }

    #[inline]
    fn cursor(&mut self) -> ArgCursor<'_, 'a, T> {
        ArgCursor {
            arg: self,
            index: 0,
            peeked: None,
        }
    }

    #[inline]
    fn known_total(&self) -> Option<i64> {
        match &self.state {
            LazyArgState::Uninit => self.value.known_memory_usage(),
            LazyArgState::Single(v) => Some(*v),
            LazyArgState::Streamed { sum, tail, .. } if tail.is_none() || *sum == i64::MAX => {
                Some(*sum)
            }
            LazyArgState::Streamed { .. } => self.value.known_memory_usage(),
        }
    }

    #[inline]
    fn get(&mut self) -> i64 {
        if let Some(total) = self.known_total() {
            return total;
        }
        self.ensure_init();
        match &self.state {
            LazyArgState::Uninit => unreachable!(),
            LazyArgState::Single(v) => *v,
            LazyArgState::Streamed { .. } => {
                while self.pull_next().is_some() {}
                match &self.state {
                    LazyArgState::Streamed { sum, .. } => *sum,
                    _ => unreachable!(),
                }
            }
        }
    }

    #[inline]
    fn total_state(&mut self) -> (i64, bool) {
        if let Some(total) = self.known_total() {
            return (total, true);
        }
        self.ensure_init();
        match &self.state {
            LazyArgState::Uninit => unreachable!(),
            LazyArgState::Single(v) => (*v, true),
            LazyArgState::Streamed { sum, tail, .. } => (*sum, tail.is_none() || *sum == i64::MAX),
        }
    }

    #[inline]
    fn step_total(&mut self) {
        let (_, done) = self.total_state();
        if !done {
            let _ = self.pull_next();
        }
    }

    #[inline]
    fn advance_total_to(&mut self, target: i64) {
        loop {
            let (total, done) = self.total_state();
            if done || total >= target {
                break;
            }
            let _ = self.pull_next();
        }
    }

    #[inline]
    fn advance_total_past(&mut self, target: i64) {
        loop {
            let (total, done) = self.total_state();
            if done || total > target {
                break;
            }
            let _ = self.pull_next();
        }
    }
}

struct ArgCursor<'b, 'a, T: ?Sized> {
    arg: &'b mut LazyArg<'a, T>,
    index: usize,
    peeked: Option<Option<i64>>,
}

impl<T: ExMemoryUsage + ?Sized> ArgCursor<'_, '_, T> {
    #[inline]
    fn next(&mut self) -> Option<i64> {
        if let Some(chunk) = self.peeked.take() {
            return chunk;
        }
        let chunk = self.arg.chunk_at(self.index);
        if chunk.is_some() {
            self.index += 1;
        }
        chunk
    }

    #[inline]
    fn has_more(&mut self) -> bool {
        if self.peeked.is_none() {
            let next = self.arg.chunk_at(self.index);
            if next.is_some() {
                self.index += 1;
            }
            self.peeked = Some(next);
        }
        matches!(self.peeked, Some(Some(_)))
    }

    #[inline]
    fn uncons(&mut self) -> Option<(i64, bool)> {
        let head = self.next()?;
        let more = self.has_more();
        Some((head, more))
    }
}

enum LazyCmp {
    Less,
    Equal(i64),
    Greater,
}

fn compare_lazy_args<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
) -> LazyCmp {
    loop {
        let (tx, dx) = x.total_state();
        let (ty, dy) = y.total_state();
        if dx {
            y.advance_total_past(tx);
            let (ty, _) = y.total_state();
            return match tx.cmp(&ty) {
                std::cmp::Ordering::Less => LazyCmp::Less,
                std::cmp::Ordering::Equal => LazyCmp::Equal(tx),
                std::cmp::Ordering::Greater => LazyCmp::Greater,
            };
        }
        if dy {
            x.advance_total_past(ty);
            let (tx, _) = x.total_state();
            return match tx.cmp(&ty) {
                std::cmp::Ordering::Less => LazyCmp::Less,
                std::cmp::Ordering::Equal => LazyCmp::Equal(tx),
                std::cmp::Ordering::Greater => LazyCmp::Greater,
            };
        }
        if tx <= ty {
            x.step_total();
        } else {
            y.step_total();
        }
    }
}

fn compare_lazy_arg_to_scalar<X: ExMemoryUsage + ?Sized>(
    x: &mut LazyArg<'_, X>,
    target: i64,
) -> std::cmp::Ordering {
    x.advance_total_past(target);
    let (tx, _) = x.total_state();
    tx.cmp(&target)
}

fn min_lazy_args_scalar<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
) -> i64 {
    loop {
        let (tx, dx) = x.total_state();
        let (ty, dy) = y.total_state();
        if dx {
            y.advance_total_to(tx);
            let (ty, _) = y.total_state();
            return tx.min(ty);
        }
        if dy {
            x.advance_total_to(ty);
            let (tx, _) = x.total_state();
            return tx.min(ty);
        }
        if tx <= ty {
            x.step_total();
        } else {
            y.step_total();
        }
    }
}

/// Evaluates `sumCostStream (scaleLinearly intercept slope costs)`.
fn eval_linear_stream_bounded<X: ExMemoryUsage + ?Sized>(
    f: OneVariableLinear,
    x: &mut LazyArg<'_, X>,
    rem_limit: Option<i128>,
) -> i64 {
    if f.slope == 0 {
        return f.intercept;
    }
    if f.is_non_negative()
        && let Some(total) = x.known_total()
    {
        return f.eval(total);
    }
    let monotone = f.slope >= 0;
    let mut acc = f.intercept;
    if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
        return acc;
    }
    let mut cur = x.cursor();
    while let Some(chunk) = cur.next() {
        acc = acc.saturating_add(f.slope.saturating_mul(chunk));
        if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
            return acc;
        }
    }
    acc
}

/// Evaluates `sumCostStream (scaleQuadratically f costs)`.
fn eval_quadratic_stream_bounded<X: ExMemoryUsage + ?Sized>(
    f: OneVariableQuadratic,
    x: &mut LazyArg<'_, X>,
    rem_limit: Option<i128>,
) -> i64 {
    if f.c1 == 0 && f.c2 == 0 {
        return f.c0;
    }
    if f.is_non_negative()
        && let Some(total) = x.known_total()
    {
        return f.eval(total);
    }
    let monotone = f.is_monotone_non_decreasing();
    let mut acc = f.c0;
    if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
        return acc;
    }
    let mut running = 0i64;
    let mut cur = x.cursor();
    while let Some(chunk) = cur.next() {
        let cross = 2i64
            .saturating_mul(f.c2)
            .saturating_mul(chunk)
            .saturating_mul(running);
        let quad = f.c2.saturating_mul(chunk).saturating_mul(chunk);
        let lin = f.c1.saturating_mul(chunk);
        let delta = cross.saturating_add(quad).saturating_add(lin);
        acc = acc.saturating_add(delta);
        running = running.saturating_add(chunk);
        if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
            return acc;
        }
    }
    acc
}

/// Evaluates `sumCostStream (scaleLinearly intercept slope (addCostStream costs1 costs2))`.
fn eval_added_sizes_stream_bounded<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    f: OneVariableLinear,
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
    rem_limit: Option<i128>,
) -> i64 {
    if f.slope == 0 {
        return f.intercept;
    }
    if f.is_non_negative()
        && let (Some(tx), Some(ty)) = (x.known_total(), y.known_total())
    {
        return f.eval(tx.saturating_add(ty));
    }
    let monotone = f.slope >= 0;
    if monotone && rem_limit.is_some_and(|rem| i128::from(f.intercept) > rem) {
        return f.intercept;
    }
    let mut cx = x.cursor();
    let mut cy = y.cursor();
    let (mut lx, mut lx_more) = cx.uncons().unwrap_or((0, false));
    let (mut ry, mut ry_more) = cy.uncons().unwrap_or((0, false));
    if !lx_more && !ry_more {
        return f.eval(lx.saturating_add(ry));
    }
    let mut acc = f.intercept;
    let mut take_left = true;
    loop {
        if take_left {
            acc = acc.saturating_add(f.slope.saturating_mul(lx));
            if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
                return acc;
            }
            if !lx_more {
                acc = acc.saturating_add(f.slope.saturating_mul(ry));
                if monotone
                    && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                {
                    return acc;
                }
                while let Some(chunk) = cy.next() {
                    acc = acc.saturating_add(f.slope.saturating_mul(chunk));
                    if monotone
                        && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                    {
                        return acc;
                    }
                }
                return acc;
            }
            (lx, lx_more) = cx.uncons().expect("has_more guaranteed next chunk");
            take_left = false;
        } else {
            acc = acc.saturating_add(f.slope.saturating_mul(ry));
            if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
                return acc;
            }
            if !ry_more {
                acc = acc.saturating_add(f.slope.saturating_mul(lx));
                if monotone
                    && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                {
                    return acc;
                }
                while let Some(chunk) = cx.next() {
                    acc = acc.saturating_add(f.slope.saturating_mul(chunk));
                    if monotone
                        && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                    {
                        return acc;
                    }
                }
                return acc;
            }
            (ry, ry_more) = cy.uncons().expect("has_more guaranteed next chunk");
            take_left = true;
        }
    }
}

/// Evaluates `sumCostStream (scaleLinearlyTwoVariables intercept slope1 costs1 slope2 costs2)`.
fn eval_linear2_stream_bounded<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    f: TwoVariableLinear,
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
    rem_limit: Option<i128>,
) -> i64 {
    if f.slope1 == 0 && f.slope2 == 0 {
        return f.intercept;
    }
    if f.is_non_negative()
        && let (Some(tx), Some(ty)) = (x.known_total(), y.known_total())
    {
        return f.eval(tx, ty);
    }
    let monotone = f.slope1 >= 0 && f.slope2 >= 0;
    if monotone && rem_limit.is_some_and(|rem| i128::from(f.intercept) > rem) {
        return f.intercept;
    }
    let mut cx = x.cursor();
    let mut cy = y.cursor();
    let (mut lx, mut lx_more) = cx.uncons().unwrap_or((0, false));
    let (mut ry, mut ry_more) = cy.uncons().unwrap_or((0, false));
    if !lx_more && !ry_more {
        return f.eval(lx, ry);
    }
    let mut acc = f.intercept;
    let mut take_left = true;
    loop {
        if take_left {
            acc = acc.saturating_add(f.slope1.saturating_mul(lx));
            if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
                return acc;
            }
            if !lx_more {
                acc = acc.saturating_add(f.slope2.saturating_mul(ry));
                if monotone
                    && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                {
                    return acc;
                }
                while let Some(chunk) = cy.next() {
                    acc = acc.saturating_add(f.slope2.saturating_mul(chunk));
                    if monotone
                        && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                    {
                        return acc;
                    }
                }
                return acc;
            }
            (lx, lx_more) = cx.uncons().expect("has_more guaranteed next chunk");
            take_left = false;
        } else {
            acc = acc.saturating_add(f.slope2.saturating_mul(ry));
            if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
                return acc;
            }
            if !ry_more {
                acc = acc.saturating_add(f.slope1.saturating_mul(lx));
                if monotone
                    && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                {
                    return acc;
                }
                while let Some(chunk) = cx.next() {
                    acc = acc.saturating_add(f.slope1.saturating_mul(chunk));
                    if monotone
                        && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem))
                    {
                        return acc;
                    }
                }
                return acc;
            }
            (ry, ry_more) = cy.uncons().expect("has_more guaranteed next chunk");
            take_left = true;
        }
    }
}

/// Evaluates `sumCostStream (scaleLinearly intercept slope (minCostStream costs1 costs2))`.
fn eval_min_size_stream_bounded<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    f: OneVariableLinear,
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
    rem_limit: Option<i128>,
) -> i64 {
    if f.slope == 0 {
        return f.intercept;
    }
    if f.is_non_negative()
        && let (Some(tx), Some(ty)) = (x.known_total(), y.known_total())
    {
        return f.eval(tx.min(ty));
    }
    let monotone = f.slope >= 0;
    let mut acc = f.intercept;
    if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
        return acc;
    }
    let mut cx = x.cursor();
    let mut cy = y.cursor();
    let mut rem_l: Option<i64> = None;
    let mut rem_r: Option<i64> = None;

    loop {
        let cost_l = match rem_l.take() {
            Some(v) => v,
            None => match cx.next() {
                Some(v) => v,
                None => break,
            },
        };
        let cost_r = match rem_r.take() {
            Some(v) => v,
            None => match cy.next() {
                Some(v) => v,
                None => break,
            },
        };
        let emitted = match cost_l.cmp(&cost_r) {
            std::cmp::Ordering::Less => {
                rem_r = Some(cost_r.saturating_sub(cost_l));
                cost_l
            }
            std::cmp::Ordering::Equal => cost_l,
            std::cmp::Ordering::Greater => {
                rem_l = Some(cost_l.saturating_sub(cost_r));
                cost_r
            }
        };
        acc = acc.saturating_add(f.slope.saturating_mul(emitted));
        if monotone && (acc == i64::MAX || rem_limit.is_some_and(|rem| i128::from(acc) > rem)) {
            return acc;
        }
    }

    acc
}

fn eval_linear_stream<X: ExMemoryUsage + ?Sized>(
    f: OneVariableLinear,
    x: &mut LazyArg<'_, X>,
) -> i64 {
    eval_linear_stream_bounded(f, x, None)
}

fn eval_quadratic_stream<X: ExMemoryUsage + ?Sized>(
    f: OneVariableQuadratic,
    x: &mut LazyArg<'_, X>,
) -> i64 {
    eval_quadratic_stream_bounded(f, x, None)
}

fn eval_linear2_stream<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    f: TwoVariableLinear,
    x: &mut LazyArg<'_, X>,
    y: &mut LazyArg<'_, Y>,
) -> i64 {
    eval_linear2_stream_bounded(f, x, y, None)
}

enum OneArgAcc {
    Constant(i64),
    Linear {
        f: OneVariableLinear,
        acc: i64,
    },
    Quadratic {
        f: OneVariableQuadratic,
        acc: i64,
        running: i64,
    },
}

impl OneArgAcc {
    #[inline]
    fn from_model(model: &ModelOneArgument, known_total: Option<i64>) -> Self {
        match *model {
            ModelOneArgument::ConstantCost(c) => Self::Constant(c),
            ModelOneArgument::LinearInX(f) => Self::from_linear(f, known_total),
            ModelOneArgument::QuadraticInX(f) => {
                if f.c1 == 0 && f.c2 == 0 {
                    Self::Constant(f.c0)
                } else if f.is_non_negative()
                    && let Some(total) = known_total
                {
                    Self::Constant(f.eval(total))
                } else {
                    Self::Quadratic {
                        f,
                        acc: f.c0,
                        running: 0,
                    }
                }
            }
        }
    }

    #[inline]
    fn from_linear(f: OneVariableLinear, known_total: Option<i64>) -> Self {
        if f.slope == 0 {
            Self::Constant(f.intercept)
        } else if f.is_non_negative()
            && let Some(total) = known_total
        {
            Self::Constant(f.eval(total))
        } else {
            Self::Linear {
                f,
                acc: f.intercept,
            }
        }
    }

    #[inline]
    fn value(&self) -> i64 {
        match *self {
            Self::Constant(c) => c,
            Self::Linear { acc, .. } | Self::Quadratic { acc, .. } => acc,
        }
    }

    #[inline]
    fn is_monotone_non_decreasing(&self) -> bool {
        match *self {
            Self::Constant(_) => true,
            Self::Linear { f, .. } => f.slope >= 0,
            Self::Quadratic { f, .. } => f.is_monotone_non_decreasing(),
        }
    }

    #[inline]
    fn is_done(&self) -> bool {
        match *self {
            Self::Constant(_) => true,
            Self::Linear { f, acc } => f.slope >= 0 && acc == i64::MAX,
            Self::Quadratic { f, acc, .. } => f.is_monotone_non_decreasing() && acc == i64::MAX,
        }
    }

    #[inline]
    fn exceeds(&self, remaining: i128) -> bool {
        self.is_monotone_non_decreasing() && i128::from(self.value()) > remaining
    }

    #[inline]
    fn push(&mut self, chunk: i64) {
        match self {
            Self::Constant(_) => {}
            Self::Linear { f, acc } => {
                *acc = acc.saturating_add(f.slope.saturating_mul(chunk));
            }
            Self::Quadratic { f, acc, running } => {
                let cross = 2i64
                    .saturating_mul(f.c2)
                    .saturating_mul(chunk)
                    .saturating_mul(*running);
                let quad = f.c2.saturating_mul(chunk).saturating_mul(chunk);
                let lin = f.c1.saturating_mul(chunk);
                let delta = cross.saturating_add(quad).saturating_add(lin);
                *acc = acc.saturating_add(delta);
                *running = running.saturating_add(chunk);
            }
        }
    }
}

fn eval_one_arg_pair_bounded<X: ExMemoryUsage + ?Sized>(
    cpu_model: &ModelOneArgument,
    mem_model: &ModelOneArgument,
    x: &X,
    limit: Option<(i128, i128)>,
) -> ExBudget {
    let known = x.known_memory_usage();
    let mut cpu = OneArgAcc::from_model(cpu_model, known);
    let mut mem = OneArgAcc::from_model(mem_model, known);
    if let Some((rem_cpu, rem_mem)) = limit
        && (cpu.exceeds(rem_cpu) || mem.exceeds(rem_mem))
    {
        return ExBudget::new(cpu.value(), mem.value());
    }
    if cpu.is_done() && mem.is_done() {
        return ExBudget::new(cpu.value(), mem.value());
    }
    for chunk in x.memory_usage_stream() {
        debug_assert!(chunk >= 0);
        cpu.push(chunk);
        mem.push(chunk);
        if let Some((rem_cpu, rem_mem)) = limit
            && (cpu.exceeds(rem_cpu) || mem.exceeds(rem_mem))
        {
            return ExBudget::new(cpu.value(), mem.value());
        }
        if cpu.is_done() && mem.is_done() {
            return ExBudget::new(cpu.value(), mem.value());
        }
    }
    ExBudget::new(cpu.value(), mem.value())
}

fn eval_min_size_pair_bounded<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
    f_cpu: OneVariableLinear,
    f_mem: OneVariableLinear,
    x: &X,
    y: &Y,
    limit: Option<(i128, i128)>,
) -> ExBudget {
    let known_min = match (x.known_memory_usage(), y.known_memory_usage()) {
        (Some(tx), Some(ty)) => Some(tx.min(ty)),
        _ => None,
    };
    let mut cpu = OneArgAcc::from_linear(f_cpu, known_min);
    let mut mem = OneArgAcc::from_linear(f_mem, known_min);
    if let Some((rem_cpu, rem_mem)) = limit
        && (cpu.exceeds(rem_cpu) || mem.exceeds(rem_mem))
    {
        return ExBudget::new(cpu.value(), mem.value());
    }
    if cpu.is_done() && mem.is_done() {
        return ExBudget::new(cpu.value(), mem.value());
    }
    let mut sx = x.memory_usage_stream();
    let mut sy = y.memory_usage_stream();
    let mut rem_l: Option<i64> = None;
    let mut rem_r: Option<i64> = None;
    loop {
        let cost_l = match rem_l.take() {
            Some(v) => v,
            None => match sx.next() {
                Some(v) => v,
                None => break,
            },
        };
        let cost_r = match rem_r.take() {
            Some(v) => v,
            None => match sy.next() {
                Some(v) => v,
                None => break,
            },
        };
        debug_assert!(cost_l >= 0 && cost_r >= 0);
        let emitted = match cost_l.cmp(&cost_r) {
            std::cmp::Ordering::Less => {
                rem_r = Some(cost_r.saturating_sub(cost_l));
                cost_l
            }
            std::cmp::Ordering::Equal => cost_l,
            std::cmp::Ordering::Greater => {
                rem_l = Some(cost_l.saturating_sub(cost_r));
                cost_r
            }
        };
        cpu.push(emitted);
        mem.push(emitted);
        if let Some((rem_cpu, rem_mem)) = limit
            && (cpu.exceeds(rem_cpu) || mem.exceeds(rem_mem))
        {
            return ExBudget::new(cpu.value(), mem.value());
        }
        if cpu.is_done() && mem.is_done() {
            return ExBudget::new(cpu.value(), mem.value());
        }
    }
    ExBudget::new(cpu.value(), mem.value())
}

/// Saturating floor division by an unsigned divisor (`Data.SatInt.dividedBy`).
///
/// Division by zero returns `i64::MAX`. Inputs already saturated at `i64::MAX`
/// or `i64::MIN` are returned unchanged, matching `Data.SatInt.dividedBy`.
#[inline]
pub fn sat_divided_by(n: i64, d: u64) -> i64 {
    if d == 0 {
        return i64::MAX;
    }
    if n == i64::MAX || n == i64::MIN {
        return n;
    }
    match i64::try_from(d) {
        Ok(divisor) => n.div_euclid(divisor),
        // `d > i64::MAX` while `|n| < i64::MAX`, so floor(n / d) is 0 or -1.
        Err(_) => {
            if n >= 0 {
                0
            } else {
                -1
            }
        }
    }
}

/// Pair of CPU and memory costing models for a built-in function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostingFun<M> {
    /// CPU cost model (picoseconds).
    pub cpu: M,
    /// Memory cost model (64-bit words).
    pub memory: M,
}

impl<M> CostingFun<M> {
    /// Creates a new CPU and memory costing pair.
    pub const fn new(cpu: M, memory: M) -> Self {
        Self { cpu, memory }
    }
}

impl<M: Default> Default for CostingFun<M> {
    fn default() -> Self {
        Self {
            cpu: M::default(),
            memory: M::default(),
        }
    }
}

/// One-variable linear function `intercept + slope * x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneVariableLinear {
    /// Constant intercept.
    pub intercept: i64,
    /// Slope multiplying the argument size.
    pub slope: i64,
}

impl OneVariableLinear {
    /// Evaluates `intercept + slope * x` with saturating arithmetic.
    #[inline]
    pub const fn eval(self, x: i64) -> i64 {
        self.intercept.saturating_add(self.slope.saturating_mul(x))
    }

    #[inline]
    const fn is_non_negative(self) -> bool {
        self.intercept >= 0 && self.slope >= 0
    }
}

/// Two-variable linear function `intercept + slope1 * x + slope2 * y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwoVariableLinear {
    /// Constant intercept.
    pub intercept: i64,
    /// Slope multiplying the first variable.
    pub slope1: i64,
    /// Slope multiplying the second variable.
    pub slope2: i64,
}

impl TwoVariableLinear {
    /// Evaluates `intercept + (slope1 * x + slope2 * y)` with saturating arithmetic.
    #[inline]
    pub const fn eval(self, x: i64, y: i64) -> i64 {
        self.intercept.saturating_add(
            self.slope1
                .saturating_mul(x)
                .saturating_add(self.slope2.saturating_mul(y)),
        )
    }

    #[inline]
    const fn is_non_negative(self) -> bool {
        self.intercept >= 0 && self.slope1 >= 0 && self.slope2 >= 0
    }
}

/// One-variable quadratic function `c0 + c1 * x + c2 * x^2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneVariableQuadratic {
    /// Degree-0 coefficient.
    pub c0: i64,
    /// Degree-1 coefficient.
    pub c1: i64,
    /// Degree-2 coefficient.
    pub c2: i64,
}

impl OneVariableQuadratic {
    /// Evaluates `c0 + ((c2 * x) * x + c1 * x)` with saturating arithmetic.
    #[inline]
    pub const fn eval(self, x: i64) -> i64 {
        let quad = self.c2.saturating_mul(x).saturating_mul(x);
        let lin = self.c1.saturating_mul(x);
        self.c0.saturating_add(quad.saturating_add(lin))
    }

    #[inline]
    const fn is_non_negative(self) -> bool {
        self.c0 >= 0 && self.c1 >= 0 && self.c2 >= 0
    }

    #[inline]
    const fn is_monotone_non_decreasing(self) -> bool {
        self.c1 >= 0 && self.c2 >= 0
    }
}

/// Two-variable quadratic function clamped below by `minimum`.
///
/// Computes `max(minimum, c00 + c10*x + c01*y + c20*x^2 + c11*x*y + c02*y^2)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwoVariableQuadratic {
    /// Lower bound on the returned cost.
    pub minimum: i64,
    /// Degree `(0, 0)` coefficient.
    pub c00: i64,
    /// Degree `(1, 0)` coefficient.
    pub c10: i64,
    /// Degree `(0, 1)` coefficient.
    pub c01: i64,
    /// Degree `(2, 0)` coefficient.
    pub c20: i64,
    /// Degree `(1, 1)` coefficient.
    pub c11: i64,
    /// Degree `(0, 2)` coefficient.
    pub c02: i64,
}

impl TwoVariableQuadratic {
    /// Evaluates the polynomial left-to-right and clamps to `minimum`.
    #[inline]
    pub fn eval(self, x: i64, y: i64) -> i64 {
        let val = self
            .c00
            .saturating_add(self.c10.saturating_mul(x))
            .saturating_add(self.c01.saturating_mul(y))
            .saturating_add(self.c20.saturating_mul(x).saturating_mul(x))
            .saturating_add(self.c11.saturating_mul(x).saturating_mul(y))
            .saturating_add(self.c02.saturating_mul(y).saturating_mul(y));
        val.max(self.minimum)
    }
}

/// Two-variable linear function with an `x * y` interaction term.
///
/// Computes `c10 * x + c01 * y + c11 * (x * y) + c00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwoVariableWithInteraction {
    /// Constant term.
    pub c00: i64,
    /// Linear coefficient for `x`.
    pub c10: i64,
    /// Linear coefficient for `y`.
    pub c01: i64,
    /// Interaction coefficient for `x * y`.
    pub c11: i64,
}

impl TwoVariableWithInteraction {
    /// Evaluates `((c10 * x + c01 * y) + c11 * (x * y)) + c00` with saturating arithmetic.
    #[inline]
    pub const fn eval(self, x: i64, y: i64) -> i64 {
        self.c10
            .saturating_mul(x)
            .saturating_add(self.c01.saturating_mul(y))
            .saturating_add(self.c11.saturating_mul(x.saturating_mul(y)))
            .saturating_add(self.c00)
    }
}

/// Costing function for `expModInteger a e m`.
///
/// Computes `cost0 = c00 + c11 * ee * mm + c12 * ee * mm^2`, increasing it by
/// 50% (`cost0 + dividedBy(cost0, 2)`) when `aa > mm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpModCosting {
    /// Degree `(0, 0)` coefficient.
    pub coefficient00: i64,
    /// Degree `(1, 1)` coefficient multiplying `ee * mm`.
    pub coefficient11: i64,
    /// Degree `(1, 2)` coefficient multiplying `ee * mm * mm`.
    pub coefficient12: i64,
}

impl ExpModCosting {
    #[inline]
    fn eval_with_penalty(self, ee: i64, mm: i64, apply_penalty: bool) -> i64 {
        let cost0 = self
            .coefficient00
            .saturating_add(self.coefficient11.saturating_mul(ee).saturating_mul(mm))
            .saturating_add(
                self.coefficient12
                    .saturating_mul(ee)
                    .saturating_mul(mm)
                    .saturating_mul(mm),
            );
        if apply_penalty {
            cost0.saturating_add(sat_divided_by(cost0, 2))
        } else {
            cost0
        }
    }

    /// Evaluates the `expModInteger` cost for sizes `(aa, ee, mm)`.
    #[inline]
    pub fn eval(self, aa: i64, ee: i64, mm: i64) -> i64 {
        self.eval_with_penalty(ee, mm, aa > mm)
    }
}

/// Linear function of `max(minimum, x - y)` (`ModelSubtractedSizes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtractedSizes {
    /// Constant intercept.
    pub intercept: i64,
    /// Slope multiplying `max(minimum, x - y)`.
    pub slope: i64,
    /// Lower bound applied to `x - y` before scaling.
    pub minimum: i64,
}

impl SubtractedSizes {
    /// Evaluates `intercept + slope * max(minimum, x - y)`.
    #[inline]
    pub fn eval(self, x: i64, y: i64) -> i64 {
        let diff = x.saturating_sub(y).max(self.minimum);
        self.intercept
            .saturating_add(self.slope.saturating_mul(diff))
    }
}

/// Constant off-diagonal / linear on-diagonal parameters (`ModelConstantOrLinear`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstantOrLinear {
    /// Cost returned when `x != y`.
    pub constant: i64,
    /// Linear intercept used when `x == y`.
    pub intercept: i64,
    /// Linear slope used when `x == y`.
    pub slope: i64,
}

/// Constant or one-argument model (`ModelConstantOrOneArgument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstantOrOneArgument {
    /// Constant cost returned on the constant branch.
    pub constant: i64,
    /// Nested one-argument model evaluated on the other branch.
    pub model: ModelOneArgument,
}

/// Constant or two-argument model (`ModelConstantOrTwoArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstantOrTwoArguments {
    /// Constant cost returned on the constant branch (ignored by `AboveAndBelowDiagonal`).
    pub constant: i64,
    /// Nested two-argument model evaluated on the other branch.
    pub model: Box<ModelTwoArguments>,
}

/// One-argument costing shapes (`ModelOneArgument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelOneArgument {
    /// Constant cost independent of argument size.
    ConstantCost(i64),
    /// Linear in `x`.
    LinearInX(OneVariableLinear),
    /// Quadratic in `x`.
    QuadraticInX(OneVariableQuadratic),
}

impl Default for ModelOneArgument {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelOneArgument {
    /// Evaluates this one-argument costing model for a precomputed argument size `x`.
    ///
    /// The caller has already paid to measure `x`. For values whose size requires a traversal,
    /// prefer [`Self::eval_lazy`], which skips measurement on constant shapes.
    #[inline]
    pub const fn eval(&self, x: i64) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => f.eval(x),
            Self::QuadraticInX(f) => f.eval(x),
        }
    }

    fn eval_arg<X: ExMemoryUsage>(&self, x: &mut LazyArg<'_, X>) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => eval_linear_stream(f, x),
            Self::QuadraticInX(f) => eval_quadratic_stream(f, x),
        }
    }

    /// Evaluates this one-argument costing model lazily, measuring `x` only if the shape depends
    /// on it and preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage) -> i64 {
        let mut x = LazyArg::new(&x, false);
        self.eval_arg(&mut x)
    }
}

impl CostingFun<ModelOneArgument> {
    /// Evaluates CPU and memory costs for a precomputed argument size `x`.
    ///
    /// The caller has already paid to measure `x`. Prefer [`Self::eval_lazy`] when `x` may
    /// require a traversal so constant-cost shapes skip measurement.
    #[inline]
    pub const fn eval(&self, x: i64) -> ExBudget {
        ExBudget::new(self.cpu.eval(x), self.memory.eval(x))
    }

    /// Evaluates CPU and memory costs lazily, measuring `x` at most once, skipping it if both
    /// shapes are constant, and preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage) -> ExBudget {
        self.eval_lazy_bounded(x, None)
    }

    #[inline]
    pub(crate) fn eval_lazy_bounded(
        &self,
        x: impl ExMemoryUsage,
        limit: Option<(i128, i128)>,
    ) -> ExBudget {
        eval_one_arg_pair_bounded(&self.cpu, &self.memory, &x, limit)
    }
}

/// Two-argument costing shapes (`ModelTwoArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelTwoArguments {
    /// Constant cost independent of argument sizes.
    ConstantCost(i64),
    /// Linear in `x`.
    LinearInX(OneVariableLinear),
    /// Linear in `y`.
    LinearInY(OneVariableLinear),
    /// Linear in `y` carrying a `SubtractedSizes` parameter record whose `minimum` is ignored.
    LinearInY2(SubtractedSizes),
    /// Linear in `x` and `y`.
    LinearInXAndY(TwoVariableLinear),
    /// Linear in `x + y`.
    AddedSizes(OneVariableLinear),
    /// Linear in `max(minimum, x - y)`.
    SubtractedSizes(SubtractedSizes),
    /// Linear in `x * y`.
    MultipliedSizes(OneVariableLinear),
    /// Linear in `min(x, y)`.
    MinSize(OneVariableLinear),
    /// Linear in `max(x, y)`.
    MaxSize(OneVariableLinear),
    /// Linear in `x` when `x == y`, constant otherwise.
    LinearOnDiagonal(ConstantOrLinear),
    /// Nested one-argument model in `x` when `x == y`, constant otherwise.
    ConstOffDiagonal(ConstantOrOneArgument),
    /// Constant when `x < y`, nested two-argument model otherwise.
    ConstAboveDiagonal(ConstantOrTwoArguments),
    /// Constant when `x > y`, nested two-argument model otherwise.
    ConstBelowDiagonal(ConstantOrTwoArguments),
    /// Quadratic in `y`.
    QuadraticInY(OneVariableQuadratic),
    /// Quadratic in `x` and `y` with a lower bound.
    QuadraticInXAndY(TwoVariableQuadratic),
    /// Linear in `x`, `y`, and `x * y`.
    WithInteractionInXAndY(TwoVariableWithInteraction),
    /// Evaluates the nested model on `(max(x, y), min(x, y))` (ignores `constant`).
    AboveAndBelowDiagonal(ConstantOrTwoArguments),
}

impl Default for ModelTwoArguments {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelTwoArguments {
    /// Evaluates this two-argument costing model for precomputed sizes `(x, y)`.
    ///
    /// The caller has already paid to measure both arguments. Prefer [`Self::eval_lazy`] for
    /// values whose size requires a traversal so unused arguments are skipped and `MinSize` or
    /// diagonal shapes stop once the smaller argument finishes.
    pub fn eval(&self, mut x: i64, mut y: i64) -> i64 {
        let mut current = self;
        loop {
            match current {
                Self::ConstantCost(c) => return *c,
                Self::LinearInX(f) => return f.eval(x),
                Self::LinearInY(f) => return f.eval(y),
                Self::LinearInY2(s) => {
                    return OneVariableLinear {
                        intercept: s.intercept,
                        slope: s.slope,
                    }
                    .eval(y);
                }
                Self::LinearInXAndY(f) => return f.eval(x, y),
                Self::AddedSizes(f) => return f.eval(x.saturating_add(y)),
                Self::SubtractedSizes(s) => return s.eval(x, y),
                Self::MultipliedSizes(f) => return f.eval(x.saturating_mul(y)),
                Self::MinSize(f) => return f.eval(x.min(y)),
                Self::MaxSize(f) => return f.eval(x.max(y)),
                Self::LinearOnDiagonal(c) => {
                    return if x == y {
                        OneVariableLinear {
                            intercept: c.intercept,
                            slope: c.slope,
                        }
                        .eval(x)
                    } else {
                        c.constant
                    };
                }
                Self::ConstOffDiagonal(c) => {
                    return if x != y { c.constant } else { c.model.eval(x) };
                }
                Self::ConstAboveDiagonal(c) => {
                    if x < y {
                        return c.constant;
                    }
                    current = &c.model;
                }
                Self::ConstBelowDiagonal(c) => {
                    if x > y {
                        return c.constant;
                    }
                    current = &c.model;
                }
                Self::QuadraticInY(f) => return f.eval(y),
                Self::QuadraticInXAndY(f) => return f.eval(x, y),
                Self::WithInteractionInXAndY(f) => return f.eval(x, y),
                Self::AboveAndBelowDiagonal(c) => {
                    let (hi, lo) = if x >= y { (x, y) } else { (y, x) };
                    x = hi;
                    y = lo;
                    current = &c.model;
                }
            }
        }
    }

    fn as_one_arg_x(&self) -> Option<ModelOneArgument> {
        match *self {
            Self::ConstantCost(c) => Some(ModelOneArgument::ConstantCost(c)),
            Self::LinearInX(f) => Some(ModelOneArgument::LinearInX(f)),
            _ => None,
        }
    }

    fn as_one_arg_y(&self) -> Option<ModelOneArgument> {
        match *self {
            Self::ConstantCost(c) => Some(ModelOneArgument::ConstantCost(c)),
            Self::LinearInY(f) => Some(ModelOneArgument::LinearInX(f)),
            Self::LinearInY2(s) => Some(ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: s.intercept,
                slope: s.slope,
            })),
            Self::QuadraticInY(f) => Some(ModelOneArgument::QuadraticInX(f)),
            _ => None,
        }
    }

    fn eval_known_fast<X: ExMemoryUsage + ?Sized, Y: ExMemoryUsage + ?Sized>(
        &self,
        x: &X,
        y: &Y,
    ) -> Option<i64> {
        match *self {
            Self::ConstantCost(c) => Some(c),
            Self::LinearInX(f) => {
                if f.slope == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    x.known_memory_usage().map(|tx| f.eval(tx))
                } else {
                    None
                }
            }
            Self::LinearInY(f) => {
                if f.slope == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    y.known_memory_usage().map(|ty| f.eval(ty))
                } else {
                    None
                }
            }
            Self::LinearInY2(s) => {
                let f = OneVariableLinear {
                    intercept: s.intercept,
                    slope: s.slope,
                };
                if f.slope == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    y.known_memory_usage().map(|ty| f.eval(ty))
                } else {
                    None
                }
            }
            Self::QuadraticInY(f) => {
                if f.c1 == 0 && f.c2 == 0 {
                    Some(f.c0)
                } else if f.is_non_negative() {
                    y.known_memory_usage().map(|ty| f.eval(ty))
                } else {
                    None
                }
            }
            Self::MinSize(f) => {
                if f.slope == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    x.known_memory_usage()
                        .zip(y.known_memory_usage())
                        .map(|(tx, ty)| f.eval(tx.min(ty)))
                } else {
                    None
                }
            }
            Self::AddedSizes(f) => {
                if f.slope == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    x.known_memory_usage()
                        .zip(y.known_memory_usage())
                        .map(|(tx, ty)| f.eval(tx.saturating_add(ty)))
                } else {
                    None
                }
            }
            Self::LinearInXAndY(f) => {
                if f.slope1 == 0 && f.slope2 == 0 {
                    Some(f.intercept)
                } else if f.is_non_negative() {
                    x.known_memory_usage()
                        .zip(y.known_memory_usage())
                        .map(|(tx, ty)| f.eval(tx, ty))
                } else {
                    None
                }
            }
            Self::SubtractedSizes(_)
            | Self::MultipliedSizes(_)
            | Self::MaxSize(_)
            | Self::LinearOnDiagonal(_)
            | Self::ConstOffDiagonal(_)
            | Self::ConstAboveDiagonal(_)
            | Self::ConstBelowDiagonal(_)
            | Self::QuadraticInXAndY(_)
            | Self::WithInteractionInXAndY(_)
            | Self::AboveAndBelowDiagonal(_) => x
                .known_memory_usage()
                .zip(y.known_memory_usage())
                .map(|(tx, ty)| self.eval(tx, ty)),
        }
    }

    fn initial_stream_cost(&self) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) | Self::LinearInY(f) | Self::AddedSizes(f) | Self::MinSize(f) => {
                f.intercept
            }
            Self::LinearInY2(s) => s.intercept,
            Self::LinearInXAndY(f) => f.intercept,
            Self::QuadraticInY(f) => f.c0,
            Self::SubtractedSizes(_)
            | Self::MultipliedSizes(_)
            | Self::MaxSize(_)
            | Self::LinearOnDiagonal(_)
            | Self::ConstOffDiagonal(_)
            | Self::ConstAboveDiagonal(_)
            | Self::ConstBelowDiagonal(_)
            | Self::QuadraticInXAndY(_)
            | Self::WithInteractionInXAndY(_)
            | Self::AboveAndBelowDiagonal(_) => 0,
        }
    }

    fn eval_args_bounded<X: ExMemoryUsage, Y: ExMemoryUsage>(
        &self,
        x: &mut LazyArg<'_, X>,
        y: &mut LazyArg<'_, Y>,
        mut collapsed: bool,
        rem_limit: Option<i128>,
    ) -> i64 {
        let mut current = self;
        loop {
            match current {
                Self::ConstantCost(c) => return *c,
                Self::LinearInX(f) => {
                    return if collapsed {
                        f.eval(x.get())
                    } else {
                        eval_linear_stream_bounded(*f, x, rem_limit)
                    };
                }
                Self::LinearInY(f) => {
                    return if collapsed {
                        f.eval(y.get())
                    } else {
                        eval_linear_stream_bounded(*f, y, rem_limit)
                    };
                }
                Self::LinearInY2(s) => {
                    let f = OneVariableLinear {
                        intercept: s.intercept,
                        slope: s.slope,
                    };
                    return if collapsed {
                        f.eval(y.get())
                    } else {
                        eval_linear_stream_bounded(f, y, rem_limit)
                    };
                }
                Self::LinearInXAndY(f) => {
                    return if collapsed {
                        f.eval(x.get(), y.get())
                    } else {
                        eval_linear2_stream_bounded(*f, x, y, rem_limit)
                    };
                }
                Self::AddedSizes(f) => {
                    return if collapsed {
                        f.eval(x.get().saturating_add(y.get()))
                    } else {
                        eval_added_sizes_stream_bounded(*f, x, y, rem_limit)
                    };
                }
                Self::SubtractedSizes(s) => return s.eval(x.get(), y.get()),
                Self::MultipliedSizes(f) => return f.eval(x.get().saturating_mul(y.get())),
                Self::MinSize(f) => {
                    return if collapsed {
                        f.eval(min_lazy_args_scalar(x, y))
                    } else {
                        eval_min_size_stream_bounded(*f, x, y, rem_limit)
                    };
                }
                Self::MaxSize(f) => return f.eval(x.get().max(y.get())),
                Self::LinearOnDiagonal(c) => match compare_lazy_args(x, y) {
                    LazyCmp::Equal(v) => {
                        return OneVariableLinear {
                            intercept: c.intercept,
                            slope: c.slope,
                        }
                        .eval(v);
                    }
                    LazyCmp::Less | LazyCmp::Greater => return c.constant,
                },
                Self::ConstOffDiagonal(c) => match compare_lazy_args(x, y) {
                    LazyCmp::Equal(v) => return c.model.eval(v),
                    LazyCmp::Less | LazyCmp::Greater => return c.constant,
                },
                Self::ConstAboveDiagonal(c) => match compare_lazy_args(x, y) {
                    LazyCmp::Less => return c.constant,
                    LazyCmp::Equal(v) => return c.model.eval(v, v),
                    LazyCmp::Greater => {
                        // Reference passes `(CostLast size1) (CostLast size2)` into the nested model.
                        collapsed = true;
                        current = &c.model;
                    }
                },
                Self::ConstBelowDiagonal(c) => match compare_lazy_args(x, y) {
                    LazyCmp::Greater => return c.constant,
                    LazyCmp::Equal(v) => return c.model.eval(v, v),
                    LazyCmp::Less => {
                        collapsed = true;
                        current = &c.model;
                    }
                },
                Self::QuadraticInY(f) => {
                    return if collapsed {
                        f.eval(y.get())
                    } else {
                        eval_quadratic_stream_bounded(*f, y, rem_limit)
                    };
                }
                Self::QuadraticInXAndY(f) => return f.eval(x.get(), y.get()),
                Self::WithInteractionInXAndY(f) => return f.eval(x.get(), y.get()),
                Self::AboveAndBelowDiagonal(c) => {
                    let xv = x.get();
                    let yv = y.get();
                    let (hi, lo) = if xv >= yv { (xv, yv) } else { (yv, xv) };
                    return c.model.eval(hi, lo);
                }
            }
        }
    }

    fn eval_args<X: ExMemoryUsage, Y: ExMemoryUsage>(
        &self,
        x: &mut LazyArg<'_, X>,
        y: &mut LazyArg<'_, Y>,
        collapsed: bool,
    ) -> i64 {
        self.eval_args_bounded(x, y, collapsed, None)
    }

    /// Evaluates this two-argument costing model lazily, measuring only the arguments used by
    /// the shape, bounding `MinSize` and diagonal comparisons to the smaller argument, and
    /// preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage, y: impl ExMemoryUsage) -> i64 {
        let mut x = LazyArg::new(&x, false);
        let mut y = LazyArg::new(&y, false);
        self.eval_args(&mut x, &mut y, false)
    }
}

impl CostingFun<ModelTwoArguments> {
    /// Evaluates CPU and memory costs for precomputed argument sizes `(x, y)`.
    ///
    /// The caller has already paid to measure both arguments. Prefer [`Self::eval_lazy`] when
    /// either argument may require a traversal.
    #[inline]
    pub fn eval(&self, x: i64, y: i64) -> ExBudget {
        ExBudget::new(self.cpu.eval(x, y), self.memory.eval(x, y))
    }

    /// Evaluates CPU and memory costs lazily, measuring each argument only when needed, bounding
    /// `MinSize` and diagonal comparisons to the smaller argument, and preserving reference
    /// chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage, y: impl ExMemoryUsage) -> ExBudget {
        self.eval_lazy_bounded(x, y, None)
    }

    #[inline]
    pub(crate) fn eval_lazy_bounded(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        limit: Option<(i128, i128)>,
    ) -> ExBudget {
        if let ModelTwoArguments::ConstantCost(m) = self.memory {
            if let Some((_, rem_mem)) = limit
                && i128::from(m) > rem_mem
            {
                let cpu = self
                    .cpu
                    .eval_known_fast(&x, &y)
                    .unwrap_or_else(|| self.cpu.initial_stream_cost());
                return ExBudget::new(cpu, m);
            }
            let mut x = LazyArg::new(&x, false);
            let mut y = LazyArg::new(&y, false);
            let cpu = self
                .cpu
                .eval_args_bounded(&mut x, &mut y, false, limit.map(|(c, _)| c));
            return ExBudget::new(cpu, m);
        }
        if let (ModelTwoArguments::MinSize(f_cpu), ModelTwoArguments::MinSize(f_mem)) =
            (&self.cpu, &self.memory)
        {
            return eval_min_size_pair_bounded(*f_cpu, *f_mem, &x, &y, limit);
        }
        if let (Some(cpu_one), Some(mem_one)) =
            (self.cpu.as_one_arg_x(), self.memory.as_one_arg_x())
        {
            return eval_one_arg_pair_bounded(&cpu_one, &mem_one, &x, limit);
        }
        if let (Some(cpu_one), Some(mem_one)) =
            (self.cpu.as_one_arg_y(), self.memory.as_one_arg_y())
        {
            return eval_one_arg_pair_bounded(&cpu_one, &mem_one, &y, limit);
        }
        let mut x = LazyArg::new(&x, true);
        let mut y = LazyArg::new(&y, true);
        let cpu = self
            .cpu
            .eval_args_bounded(&mut x, &mut y, false, limit.map(|(c, _)| c));
        if let Some((rem_cpu, _)) = limit
            && i128::from(cpu) > rem_cpu
        {
            let memory = self
                .memory
                .eval_known_fast(x.value, y.value)
                .unwrap_or_else(|| self.memory.initial_stream_cost());
            return ExBudget::new(cpu, memory);
        }
        x.stop_caching_new_chunks();
        y.stop_caching_new_chunks();
        let memory = self
            .memory
            .eval_args_bounded(&mut x, &mut y, false, limit.map(|(_, m)| m));
        ExBudget::new(cpu, memory)
    }
}

/// Three-argument costing shapes (`ModelThreeArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelThreeArguments {
    /// Constant cost independent of argument sizes.
    ConstantCost(i64),
    /// Linear in `x`.
    LinearInX(OneVariableLinear),
    /// Linear in `y`.
    LinearInY(OneVariableLinear),
    /// Linear in `z`.
    LinearInZ(OneVariableLinear),
    /// Quadratic in `z`.
    QuadraticInZ(OneVariableQuadratic),
    /// Returns `y` literally when `y != 0`, otherwise linear in `z`.
    LiteralInYOrLinearInZ(OneVariableLinear),
    /// Linear in `max(y, z)`.
    LinearInMaxYZ(OneVariableLinear),
    /// Linear in `y` and `z`.
    LinearInYAndZ(TwoVariableLinear),
    /// Quadratic in `y` and `z` with a lower bound.
    QuadraticInYAndZ(TwoVariableQuadratic),
    /// Modular exponentiation costing (`expModInteger`).
    ExpModCost(ExpModCosting),
}

impl Default for ModelThreeArguments {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelThreeArguments {
    /// Evaluates this three-argument costing model for precomputed sizes `(x, y, z)`.
    ///
    /// The caller has already paid to measure all three arguments. Prefer [`Self::eval_lazy`]
    /// when any argument may require a traversal.
    #[inline]
    pub fn eval(&self, x: i64, y: i64, z: i64) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => f.eval(x),
            Self::LinearInY(f) => f.eval(y),
            Self::LinearInZ(f) => f.eval(z),
            Self::QuadraticInZ(f) => f.eval(z),
            Self::LiteralInYOrLinearInZ(f) => {
                if y == 0 {
                    f.eval(z)
                } else {
                    y
                }
            }
            Self::LinearInMaxYZ(f) => f.eval(y.max(z)),
            Self::LinearInYAndZ(f) => f.eval(y, z),
            Self::QuadraticInYAndZ(f) => f.eval(y, z),
            Self::ExpModCost(f) => f.eval(x, y, z),
        }
    }

    fn eval_args<X: ExMemoryUsage, Y: ExMemoryUsage, Z: ExMemoryUsage>(
        &self,
        x: &mut LazyArg<'_, X>,
        y: &mut LazyArg<'_, Y>,
        z: &mut LazyArg<'_, Z>,
    ) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => eval_linear_stream(f, x),
            Self::LinearInY(f) => eval_linear_stream(f, y),
            Self::LinearInZ(f) => eval_linear_stream(f, z),
            Self::QuadraticInZ(f) => eval_quadratic_stream(f, z),
            Self::LiteralInYOrLinearInZ(f) => {
                let yv = y.get();
                if yv == 0 {
                    eval_linear_stream(f, z)
                } else {
                    yv
                }
            }
            Self::LinearInMaxYZ(f) => f.eval(y.get().max(z.get())),
            Self::LinearInYAndZ(f) => eval_linear2_stream(f, y, z),
            Self::QuadraticInYAndZ(f) => f.eval(y.get(), z.get()),
            Self::ExpModCost(f) => {
                let ee = y.get();
                let mm = z.get();
                let apply_penalty =
                    compare_lazy_arg_to_scalar(x, mm) == std::cmp::Ordering::Greater;
                f.eval_with_penalty(ee, mm, apply_penalty)
            }
        }
    }

    /// Evaluates this three-argument costing model lazily, measuring only the arguments used by
    /// the shape and preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
    ) -> i64 {
        let mut x = LazyArg::new(&x, false);
        let mut y = LazyArg::new(&y, false);
        let mut z = LazyArg::new(&z, false);
        self.eval_args(&mut x, &mut y, &mut z)
    }
}

impl CostingFun<ModelThreeArguments> {
    /// Evaluates CPU and memory costs for precomputed argument sizes `(x, y, z)`.
    ///
    /// The caller has already paid to measure all three arguments. Prefer [`Self::eval_lazy`]
    /// when any argument may require a traversal.
    #[inline]
    pub fn eval(&self, x: i64, y: i64, z: i64) -> ExBudget {
        ExBudget::new(self.cpu.eval(x, y, z), self.memory.eval(x, y, z))
    }

    /// Evaluates CPU and memory costs lazily, measuring only the arguments used by either shape
    /// and preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
    ) -> ExBudget {
        let cache = !matches!(self.memory, ModelThreeArguments::ConstantCost(_));
        let mut x = LazyArg::new(&x, cache);
        let mut y = LazyArg::new(&y, cache);
        let mut z = LazyArg::new(&z, cache);
        let cpu = self.cpu.eval_args(&mut x, &mut y, &mut z);
        x.stop_caching_new_chunks();
        y.stop_caching_new_chunks();
        z.stop_caching_new_chunks();
        let memory = self.memory.eval_args(&mut x, &mut y, &mut z);
        ExBudget::new(cpu, memory)
    }
}

/// Four-argument costing shapes (`ModelFourArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelFourArguments {
    /// Constant cost independent of argument sizes.
    ConstantCost(i64),
    /// Linear in the fourth argument `u`.
    LinearInU(OneVariableLinear),
}

impl Default for ModelFourArguments {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelFourArguments {
    /// Evaluates this four-argument costing model for precomputed sizes `(x, y, z, u)`.
    ///
    /// The caller has already paid to measure all four arguments. Prefer [`Self::eval_lazy`]
    /// when any argument may require a traversal.
    #[inline]
    pub const fn eval(&self, _x: i64, _y: i64, _z: i64, u: i64) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInU(f) => f.eval(u),
        }
    }

    fn eval_args<U: ExMemoryUsage>(&self, u: &mut LazyArg<'_, U>) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInU(f) => eval_linear_stream(f, u),
        }
    }

    /// Evaluates this four-argument costing model lazily, measuring only `u` when linear and
    /// preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
    ) -> i64 {
        let mut u = LazyArg::new(&u, false);
        self.eval_args(&mut u)
    }
}

impl CostingFun<ModelFourArguments> {
    /// Evaluates CPU and memory costs for precomputed argument sizes `(x, y, z, u)`.
    ///
    /// The caller has already paid to measure all four arguments. Prefer [`Self::eval_lazy`]
    /// when any argument may require a traversal.
    #[inline]
    pub const fn eval(&self, x: i64, y: i64, z: i64, u: i64) -> ExBudget {
        ExBudget::new(self.cpu.eval(x, y, z, u), self.memory.eval(x, y, z, u))
    }

    /// Evaluates CPU and memory costs lazily, measuring only `u` if either shape depends on it
    /// and preserving reference chunkwise stream arithmetic.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
    ) -> ExBudget {
        let to_one = |m: &ModelFourArguments| match *m {
            ModelFourArguments::ConstantCost(c) => ModelOneArgument::ConstantCost(c),
            ModelFourArguments::LinearInU(f) => ModelOneArgument::LinearInX(f),
        };
        eval_one_arg_pair_bounded(&to_one(&self.cpu), &to_one(&self.memory), &u, None)
    }
}

/// Five-argument costing shapes (`ModelFiveArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelFiveArguments {
    /// Constant cost independent of argument sizes.
    ConstantCost(i64),
}

impl Default for ModelFiveArguments {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelFiveArguments {
    /// Evaluates this five-argument costing model for precomputed sizes.
    ///
    /// The caller has already paid to measure all five arguments. Prefer [`Self::eval_lazy`] to
    /// skip measurement altogether.
    #[inline]
    pub const fn eval(&self, _x: i64, _y: i64, _z: i64, _u: i64, _v: i64) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
        }
    }

    /// Evaluates this five-argument costing model lazily without measuring any argument.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        _u: impl ExMemoryUsage,
        _v: impl ExMemoryUsage,
    ) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
        }
    }
}

impl CostingFun<ModelFiveArguments> {
    /// Evaluates CPU and memory costs for five precomputed argument sizes.
    ///
    /// The caller has already paid to measure all five arguments. Prefer [`Self::eval_lazy`] to
    /// skip measurement altogether.
    #[inline]
    pub const fn eval(&self, x: i64, y: i64, z: i64, u: i64, v: i64) -> ExBudget {
        ExBudget::new(
            self.cpu.eval(x, y, z, u, v),
            self.memory.eval(x, y, z, u, v),
        )
    }

    /// Evaluates CPU and memory costs lazily without measuring any argument.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
        v: impl ExMemoryUsage,
    ) -> ExBudget {
        ExBudget::new(
            self.cpu.eval_lazy(&x, &y, &z, &u, &v),
            self.memory.eval_lazy(&x, &y, &z, &u, &v),
        )
    }
}

/// Six-argument costing shapes (`ModelSixArguments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSixArguments {
    /// Constant cost independent of argument sizes.
    ConstantCost(i64),
}

impl Default for ModelSixArguments {
    fn default() -> Self {
        Self::ConstantCost(i64::MAX)
    }
}

impl ModelSixArguments {
    /// Evaluates this six-argument costing model for precomputed sizes.
    ///
    /// The caller has already paid to measure all six arguments. Prefer [`Self::eval_lazy`] to
    /// skip measurement altogether.
    #[inline]
    pub const fn eval(&self, _x: i64, _y: i64, _z: i64, _u: i64, _v: i64, _w: i64) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
        }
    }

    /// Evaluates this six-argument costing model lazily without measuring any argument.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        _u: impl ExMemoryUsage,
        _v: impl ExMemoryUsage,
        _w: impl ExMemoryUsage,
    ) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
        }
    }
}

impl CostingFun<ModelSixArguments> {
    /// Evaluates CPU and memory costs for six precomputed argument sizes.
    ///
    /// The caller has already paid to measure all six arguments. Prefer [`Self::eval_lazy`] to
    /// skip measurement altogether.
    #[inline]
    pub const fn eval(&self, x: i64, y: i64, z: i64, u: i64, v: i64, w: i64) -> ExBudget {
        ExBudget::new(
            self.cpu.eval(x, y, z, u, v, w),
            self.memory.eval(x, y, z, u, v, w),
        )
    }

    /// Evaluates CPU and memory costs lazily without measuring any argument.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
        v: impl ExMemoryUsage,
        w: impl ExMemoryUsage,
    ) -> ExBudget {
        ExBudget::new(
            self.cpu.eval_lazy(&x, &y, &z, &u, &v, &w),
            self.memory.eval_lazy(&x, &y, &z, &u, &v, &w),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sat_divided_by_matches_reference_semantics() {
        assert_eq!(sat_divided_by(0, 2), 0);
        assert_eq!(sat_divided_by(5, 2), 2);
        assert_eq!(sat_divided_by(6, 2), 3);
        // Floor division for negative dividends (Haskell `div`, not `quot`).
        assert_eq!(sat_divided_by(-1, 2), -1);
        assert_eq!(sat_divided_by(-2, 2), -1);
        assert_eq!(sat_divided_by(-3, 2), -2);
        // Division by zero saturates to i64::MAX.
        assert_eq!(sat_divided_by(0, 0), i64::MAX);
        assert_eq!(sat_divided_by(42, 0), i64::MAX);
        assert_eq!(sat_divided_by(-42, 0), i64::MAX);
        // Saturated inputs stay saturated.
        assert_eq!(sat_divided_by(i64::MAX, 2), i64::MAX);
        assert_eq!(sat_divided_by(i64::MIN, 2), i64::MIN);
        // Divisors larger than i64::MAX.
        let big_d = (i64::MAX as u64) + 1;
        assert_eq!(sat_divided_by(0, big_d), 0);
        assert_eq!(sat_divided_by(i64::MAX - 1, big_d), 0);
        assert_eq!(sat_divided_by(-1, big_d), -1);
        assert_eq!(sat_divided_by(i64::MIN + 1, big_d), -1);
    }

    #[test]
    fn model_one_argument_all_shapes_and_saturation() {
        assert_eq!(
            ModelOneArgument::default(),
            ModelOneArgument::ConstantCost(i64::MAX)
        );

        let c = ModelOneArgument::ConstantCost(42);
        assert_eq!(c.eval(0), 42);
        assert_eq!(c.eval(1_000), 42);

        let lin = ModelOneArgument::LinearInX(OneVariableLinear {
            intercept: 100,
            slope: 7,
        });
        assert_eq!(lin.eval(0), 100);
        assert_eq!(lin.eval(10), 170);
        assert_eq!(lin.eval(i64::MAX), i64::MAX);
        assert_eq!(
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: i64::MAX - 5,
                slope: 2,
            })
            .eval(10),
            i64::MAX
        );

        let quad = ModelOneArgument::QuadraticInX(OneVariableQuadratic {
            c0: 10,
            c1: 3,
            c2: 5,
        });
        // 10 + 5*4^2 + 3*4 = 10 + 80 + 12 = 102
        assert_eq!(quad.eval(4), 102);
        assert_eq!(quad.eval(0), 10);
        assert_eq!(quad.eval(10_000_000_000), i64::MAX);

        let fun = CostingFun::new(lin, quad);
        assert_eq!(fun.eval(4), ExBudget::new(128, 102));
    }

    #[test]
    fn model_two_arguments_all_shapes_and_saturation() {
        assert_eq!(
            ModelTwoArguments::default(),
            ModelTwoArguments::ConstantCost(i64::MAX)
        );

        let lin = OneVariableLinear {
            intercept: 10,
            slope: 3,
        };
        assert_eq!(ModelTwoArguments::ConstantCost(99).eval(5, 7), 99);
        assert_eq!(ModelTwoArguments::LinearInX(lin).eval(5, 7), 25);
        assert_eq!(
            ModelTwoArguments::LinearInX(lin).eval(i64::MAX, 0),
            i64::MAX
        );
        assert_eq!(ModelTwoArguments::LinearInY(lin).eval(5, 7), 31);
        assert_eq!(
            ModelTwoArguments::LinearInY(lin).eval(0, i64::MAX),
            i64::MAX
        );

        // LinearInY2 ignores `minimum` and evaluates intercept + slope * y.
        let sub = SubtractedSizes {
            intercept: 10,
            slope: 3,
            minimum: 50,
        };
        assert_eq!(ModelTwoArguments::LinearInY2(sub).eval(100, 4), 22);
        assert_eq!(
            ModelTwoArguments::LinearInY2(sub).eval(0, i64::MAX),
            i64::MAX
        );

        // LinearInXAndY: 10 + (3*5 + 4*7) = 53
        let lin2 = ModelTwoArguments::LinearInXAndY(TwoVariableLinear {
            intercept: 10,
            slope1: 3,
            slope2: 4,
        });
        assert_eq!(lin2.eval(5, 7), 53);
        assert_eq!(lin2.eval(i64::MAX / 2, i64::MAX / 2), i64::MAX);

        // AddedSizes: 10 + 3*(5 + 7) = 46
        assert_eq!(ModelTwoArguments::AddedSizes(lin).eval(5, 7), 46);
        assert_eq!(
            ModelTwoArguments::AddedSizes(lin).eval(i64::MAX, 1),
            i64::MAX
        );

        // SubtractedSizes: 10 + 3*max(2, x - y)
        let sub2 = SubtractedSizes {
            intercept: 10,
            slope: 3,
            minimum: 2,
        };
        assert_eq!(ModelTwoArguments::SubtractedSizes(sub2).eval(9, 4), 25);
        assert_eq!(ModelTwoArguments::SubtractedSizes(sub2).eval(4, 9), 16);
        assert_eq!(
            ModelTwoArguments::SubtractedSizes(sub2).eval(i64::MAX, 0),
            i64::MAX
        );

        // MultipliedSizes: 10 + 3*(5 * 7) = 115
        assert_eq!(ModelTwoArguments::MultipliedSizes(lin).eval(5, 7), 115);
        assert_eq!(
            ModelTwoArguments::MultipliedSizes(lin).eval(10_000_000_000, 10_000_000_000),
            i64::MAX
        );

        // MinSize / MaxSize
        assert_eq!(ModelTwoArguments::MinSize(lin).eval(5, 7), 25);
        assert_eq!(ModelTwoArguments::MinSize(lin).eval(7, 5), 25);
        assert_eq!(
            ModelTwoArguments::MinSize(lin).eval(i64::MAX, i64::MAX),
            i64::MAX
        );
        assert_eq!(ModelTwoArguments::MaxSize(lin).eval(5, 7), 31);
        assert_eq!(ModelTwoArguments::MaxSize(lin).eval(7, 5), 31);
        assert_eq!(ModelTwoArguments::MaxSize(lin).eval(0, i64::MAX), i64::MAX);

        // LinearOnDiagonal: on x == y -> 10 + 3*x; off diagonal -> 99
        let diag = ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
            constant: 99,
            intercept: 10,
            slope: 3,
        });
        assert_eq!(diag.eval(5, 5), 25);
        assert_eq!(diag.eval(5, 6), 99);
        assert_eq!(diag.eval(6, 5), 99);
        assert_eq!(diag.eval(i64::MAX, i64::MAX), i64::MAX);

        // ConstOffDiagonal: on x == y -> nested ModelOneArgument; off diagonal -> 99
        let off = ModelTwoArguments::ConstOffDiagonal(ConstantOrOneArgument {
            constant: 99,
            model: ModelOneArgument::QuadraticInX(OneVariableQuadratic {
                c0: 1,
                c1: 2,
                c2: 3,
            }),
        });
        assert_eq!(off.eval(4, 4), 1 + 2 * 4 + 3 * 16);
        assert_eq!(off.eval(4, 5), 99);
        assert_eq!(off.eval(5, 4), 99);
        assert_eq!(off.eval(i64::MAX, i64::MAX), i64::MAX);

        // ConstAboveDiagonal: constant when x < y; nested model when x >= y.
        let above = ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
            constant: 77,
            model: Box::new(ModelTwoArguments::MultipliedSizes(lin)),
        });
        assert_eq!(above.eval(3, 5), 77);
        assert_eq!(above.eval(5, 5), 10 + 3 * 25);
        assert_eq!(above.eval(6, 5), 10 + 3 * 30);
        assert_eq!(above.eval(i64::MAX, 2), i64::MAX);

        // ConstBelowDiagonal: constant when x > y; nested model when x <= y.
        let below = ModelTwoArguments::ConstBelowDiagonal(ConstantOrTwoArguments {
            constant: 88,
            model: Box::new(ModelTwoArguments::AddedSizes(lin)),
        });
        assert_eq!(below.eval(6, 5), 88);
        assert_eq!(below.eval(5, 5), 10 + 3 * 10);
        assert_eq!(below.eval(3, 5), 10 + 3 * 8);
        assert_eq!(below.eval(1, i64::MAX), i64::MAX);

        // AboveAndBelowDiagonal: ignores constant, passes (max(x, y), min(x, y)).
        let ab = ModelTwoArguments::AboveAndBelowDiagonal(ConstantOrTwoArguments {
            constant: 12345,
            model: Box::new(ModelTwoArguments::SubtractedSizes(SubtractedSizes {
                intercept: 10,
                slope: 3,
                minimum: 0,
            })),
        });
        // (3, 8) -> (8, 3) -> 10 + 3*(8 - 3) = 25
        assert_eq!(ab.eval(3, 8), 25);
        assert_eq!(ab.eval(8, 3), 25);
        assert_eq!(ab.eval(0, i64::MAX), i64::MAX);

        // QuadraticInY: 5 + 2*y + 3*y^2
        let qy = ModelTwoArguments::QuadraticInY(OneVariableQuadratic {
            c0: 5,
            c1: 2,
            c2: 3,
        });
        assert_eq!(qy.eval(999, 4), 5 + 8 + 48);
        assert_eq!(qy.eval(0, 10_000_000_000), i64::MAX);

        // QuadraticInXAndY with negative c02 (like divideInteger in V3) + minimum clamp.
        let qxy = ModelTwoArguments::QuadraticInXAndY(TwoVariableQuadratic {
            minimum: 100,
            c00: 50,
            c10: 10,
            c01: 20,
            c20: 3,
            c11: 4,
            c02: -10,
        });
        // x=3, y=2: 50 + 30 + 40 + 27 + 24 - 40 = 131 >= 100
        assert_eq!(qxy.eval(3, 2), 131);
        // x=0, y=5: 50 + 0 + 100 + 0 + 0 - 250 = -100 -> clamped to 100
        assert_eq!(qxy.eval(0, 5), 100);
        // Saturation with left-to-right addition: x=10^10 saturates c20*x^2 to MAX,
        // then + (c02 * 2 * 2) = MAX - 40.
        assert_eq!(qxy.eval(10_000_000_000, 2), i64::MAX - 40);
        assert_eq!(qxy.eval(10_000_000_000, 0), i64::MAX);

        // WithInteractionInXAndY: c10*x + c01*y + c11*(x*y) + c00
        let inter = ModelTwoArguments::WithInteractionInXAndY(TwoVariableWithInteraction {
            c00: 100,
            c10: 2,
            c01: 3,
            c11: 5,
        });
        // 2*4 + 3*6 + 5*(4*6) + 100 = 8 + 18 + 120 + 100 = 246
        assert_eq!(inter.eval(4, 6), 246);
        assert_eq!(inter.eval(10_000_000_000, 10_000_000_000), i64::MAX);

        let fun = CostingFun::new(inter, ModelTwoArguments::AddedSizes(lin));
        assert_eq!(fun.eval(4, 6), ExBudget::new(246, 40));
    }

    #[test]
    fn model_three_to_six_arguments_all_shapes_and_saturation() {
        assert_eq!(
            ModelThreeArguments::default(),
            ModelThreeArguments::ConstantCost(i64::MAX)
        );
        let lin = OneVariableLinear {
            intercept: 10,
            slope: 3,
        };
        assert_eq!(ModelThreeArguments::ConstantCost(7).eval(1, 2, 3), 7);
        assert_eq!(ModelThreeArguments::LinearInX(lin).eval(4, 5, 6), 22);
        assert_eq!(ModelThreeArguments::LinearInY(lin).eval(4, 5, 6), 25);
        assert_eq!(ModelThreeArguments::LinearInZ(lin).eval(4, 5, 6), 28);
        assert_eq!(
            ModelThreeArguments::LinearInZ(lin).eval(0, 0, i64::MAX),
            i64::MAX
        );

        let qz = ModelThreeArguments::QuadraticInZ(OneVariableQuadratic {
            c0: 1,
            c1: 2,
            c2: 3,
        });
        assert_eq!(qz.eval(9, 8, 5), 1 + 10 + 75);
        assert_eq!(qz.eval(0, 0, 10_000_000_000), i64::MAX);

        // LiteralInYOrLinearInZ: y == 0 -> linear in z; y != 0 -> y literally.
        let lit = ModelThreeArguments::LiteralInYOrLinearInZ(lin);
        assert_eq!(lit.eval(99, 0, 6), 28);
        assert_eq!(lit.eval(99, 42, 6), 42);
        assert_eq!(lit.eval(0, 0, i64::MAX), i64::MAX);

        // LinearInMaxYZ
        let max_yz = ModelThreeArguments::LinearInMaxYZ(lin);
        assert_eq!(max_yz.eval(99, 4, 9), 37);
        assert_eq!(max_yz.eval(99, 9, 4), 37);
        assert_eq!(max_yz.eval(0, i64::MAX, 1), i64::MAX);

        // LinearInYAndZ
        let lyz = ModelThreeArguments::LinearInYAndZ(TwoVariableLinear {
            intercept: 10,
            slope1: 2,
            slope2: 5,
        });
        assert_eq!(lyz.eval(99, 3, 4), 10 + 6 + 20);
        assert_eq!(lyz.eval(0, i64::MAX, 1), i64::MAX);

        // QuadraticInYAndZ
        let qyz = ModelThreeArguments::QuadraticInYAndZ(TwoVariableQuadratic {
            minimum: 50,
            c00: 10,
            c10: 2,
            c01: 3,
            c20: 4,
            c11: 5,
            c02: 6,
        });
        // y=2, z=3: 10 + 4 + 9 + 16 + 30 + 54 = 123
        assert_eq!(qyz.eval(99, 2, 3), 123);
        assert_eq!(qyz.eval(99, 0, 0), 50);
        assert_eq!(qyz.eval(0, 10_000_000_000, 1), i64::MAX);

        // ExpModCost: cost0 = c00 + c11*ee*mm + c12*ee*mm^2; if aa > mm add cost0 / 2.
        let expmod = ModelThreeArguments::ExpModCost(ExpModCosting {
            coefficient00: 100,
            coefficient11: 20,
            coefficient12: 3,
        });
        // ee=2, mm=5: cost0 = 100 + 20*2*5 + 3*2*25 = 100 + 200 + 150 = 450
        assert_eq!(expmod.eval(5, 2, 5), 450); // aa == mm -> no penalty
        assert_eq!(expmod.eval(4, 2, 5), 450); // aa < mm -> no penalty
        assert_eq!(expmod.eval(6, 2, 5), 675); // aa > mm -> 450 + 225
        // Odd cost0 tests integer floor division by 2: 100 + 0 + 3*1*1 = 103 -> 103 + 51 = 154
        let expmod_odd = ModelThreeArguments::ExpModCost(ExpModCosting {
            coefficient00: 100,
            coefficient11: 0,
            coefficient12: 3,
        });
        assert_eq!(expmod_odd.eval(2, 1, 1), 154);
        assert_eq!(expmod.eval(10, 1_000_000, 10_000_000), i64::MAX);
        // 50% penalty saturates when cost0 is below i64::MAX but 1.5 * cost0 > i64::MAX.
        let expmod_half_sat = ModelThreeArguments::ExpModCost(ExpModCosting {
            coefficient00: 7_000_000_000_000_000_000,
            coefficient11: 0,
            coefficient12: 0,
        });
        assert_eq!(expmod_half_sat.eval(1, 1, 1), 7_000_000_000_000_000_000);
        assert_eq!(expmod_half_sat.eval(2, 1, 1), i64::MAX);

        let fun3 = CostingFun::new(expmod, ModelThreeArguments::LinearInZ(lin));
        assert_eq!(fun3.eval(6, 2, 5), ExBudget::new(675, 25));

        // ModelFourArguments
        assert_eq!(
            ModelFourArguments::default(),
            ModelFourArguments::ConstantCost(i64::MAX)
        );
        assert_eq!(ModelFourArguments::ConstantCost(11).eval(1, 2, 3, 4), 11);
        let lin_u = ModelFourArguments::LinearInU(lin);
        assert_eq!(lin_u.eval(1, 2, 3, 4), 22);
        assert_eq!(lin_u.eval(1, 2, 3, i64::MAX), i64::MAX);
        assert_eq!(
            CostingFun::new(lin_u, ModelFourArguments::ConstantCost(5)).eval(1, 2, 3, 4),
            ExBudget::new(22, 5)
        );

        // ModelFiveArguments
        assert_eq!(
            ModelFiveArguments::default(),
            ModelFiveArguments::ConstantCost(i64::MAX)
        );
        assert_eq!(
            CostingFun::new(
                ModelFiveArguments::ConstantCost(12),
                ModelFiveArguments::ConstantCost(3)
            )
            .eval(1, 2, 3, 4, 5),
            ExBudget::new(12, 3)
        );

        // ModelSixArguments
        assert_eq!(
            ModelSixArguments::default(),
            ModelSixArguments::ConstantCost(i64::MAX)
        );
        assert_eq!(
            CostingFun::new(
                ModelSixArguments::ConstantCost(94375),
                ModelSixArguments::ConstantCost(32)
            )
            .eval(1, 2, 3, 4, 5, 6),
            ExBudget::new(94375, 32)
        );
    }

    struct CountingMeasure {
        size: i64,
        calls: std::cell::Cell<usize>,
    }

    impl CountingMeasure {
        fn new(size: i64) -> Self {
            Self {
                size,
                calls: std::cell::Cell::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.get()
        }
    }

    impl ExMemoryUsage for CountingMeasure {
        fn memory_usage(&self) -> i64 {
            self.calls.set(self.calls.get() + 1);
            self.size
        }
    }

    #[test]
    fn eval_lazy_matches_eager_eval_for_every_shape_and_skips_unused_args() {
        let lin = OneVariableLinear {
            intercept: 10,
            slope: 3,
        };
        let lin2 = TwoVariableLinear {
            intercept: 10,
            slope1: 3,
            slope2: 4,
        };
        let quad1 = OneVariableQuadratic {
            c0: 5,
            c1: 2,
            c2: 3,
        };
        let quad2 = TwoVariableQuadratic {
            minimum: 50,
            c00: 10,
            c10: 2,
            c01: 3,
            c20: 4,
            c11: 5,
            c02: -6,
        };
        let sub = SubtractedSizes {
            intercept: 10,
            slope: 3,
            minimum: 2,
        };
        let inter = TwoVariableWithInteraction {
            c00: 100,
            c10: 2,
            c01: 3,
            c11: 5,
        };

        // ModelOneArgument: all shapes.
        let one_shapes = [
            (ModelOneArgument::ConstantCost(42), 0usize),
            (ModelOneArgument::LinearInX(lin), 1),
            (ModelOneArgument::QuadraticInX(quad1), 1),
        ];
        for (model, expected_calls) in &one_shapes {
            for &x in &[0, 5, i64::MAX] {
                let cx = CountingMeasure::new(x);
                assert_eq!(model.eval_lazy(&cx), model.eval(x));
                assert_eq!(cx.calls(), *expected_calls, "{model:?} x={x}");
            }
        }
        // CostingFun<ModelOneArgument> caches x across cpu and memory.
        let cx = CountingMeasure::new(7);
        let cf1 = CostingFun::new(
            ModelOneArgument::LinearInX(lin),
            ModelOneArgument::QuadraticInX(quad1),
        );
        assert_eq!(cf1.eval_lazy(&cx), cf1.eval(7));
        assert_eq!(cx.calls(), 1);
        let cx_const = CountingMeasure::new(7);
        let cf1_const = CostingFun::new(
            ModelOneArgument::ConstantCost(11),
            ModelOneArgument::ConstantCost(22),
        );
        assert_eq!(cf1_const.eval_lazy(&cx_const), cf1_const.eval(7));
        assert_eq!(cx_const.calls(), 0);

        // ModelTwoArguments: all 18 shapes across x < y, x == y, x > y, and saturation.
        let two_shapes: Vec<(ModelTwoArguments, usize, usize)> = vec![
            (ModelTwoArguments::ConstantCost(99), 0, 0),
            (ModelTwoArguments::LinearInX(lin), 1, 0),
            (ModelTwoArguments::LinearInY(lin), 0, 1),
            (ModelTwoArguments::LinearInY2(sub), 0, 1),
            (ModelTwoArguments::LinearInXAndY(lin2), 1, 1),
            (ModelTwoArguments::AddedSizes(lin), 1, 1),
            (ModelTwoArguments::SubtractedSizes(sub), 1, 1),
            (ModelTwoArguments::MultipliedSizes(lin), 1, 1),
            (ModelTwoArguments::MinSize(lin), 1, 1),
            (ModelTwoArguments::MaxSize(lin), 1, 1),
            (
                ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
                    constant: 99,
                    intercept: 10,
                    slope: 3,
                }),
                1,
                1,
            ),
            (
                ModelTwoArguments::ConstOffDiagonal(ConstantOrOneArgument {
                    constant: 99,
                    model: ModelOneArgument::QuadraticInX(quad1),
                }),
                1,
                1,
            ),
            (
                ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
                    constant: 77,
                    model: Box::new(ModelTwoArguments::MultipliedSizes(lin)),
                }),
                1,
                1,
            ),
            (
                ModelTwoArguments::ConstBelowDiagonal(ConstantOrTwoArguments {
                    constant: 88,
                    model: Box::new(ModelTwoArguments::AddedSizes(lin)),
                }),
                1,
                1,
            ),
            (ModelTwoArguments::QuadraticInY(quad1), 0, 1),
            (ModelTwoArguments::QuadraticInXAndY(quad2), 1, 1),
            (ModelTwoArguments::WithInteractionInXAndY(inter), 1, 1),
            (
                ModelTwoArguments::AboveAndBelowDiagonal(ConstantOrTwoArguments {
                    constant: 123,
                    model: Box::new(ModelTwoArguments::SubtractedSizes(sub)),
                }),
                1,
                1,
            ),
        ];
        for (model, exp_x, exp_y) in &two_shapes {
            for &(x, y) in &[(3, 7), (5, 5), (9, 4), (0, i64::MAX), (i64::MAX, i64::MAX)] {
                let cx = CountingMeasure::new(x);
                let cy = CountingMeasure::new(y);
                assert_eq!(model.eval_lazy(&cx, &cy), model.eval(x, y));
                assert_eq!(cx.calls(), *exp_x, "{model:?} ({x}, {y})");
                assert_eq!(cy.calls(), *exp_y, "{model:?} ({x}, {y})");
            }
        }
        // CostingFun<ModelTwoArguments> caches both arguments across cpu and memory.
        let cx = CountingMeasure::new(4);
        let cy = CountingMeasure::new(9);
        let cf2_min = CostingFun::new(
            ModelTwoArguments::MinSize(lin),
            ModelTwoArguments::MinSize(lin),
        );
        assert_eq!(cf2_min.eval_lazy(&cx, &cy), cf2_min.eval(4, 9));
        assert_eq!((cx.calls(), cy.calls()), (1, 1));

        // ModelThreeArguments: all 10 shapes.
        let expmod = ExpModCosting {
            coefficient00: 100,
            coefficient11: 20,
            coefficient12: 3,
        };
        let three_shapes: Vec<(ModelThreeArguments, [usize; 3])> = vec![
            (ModelThreeArguments::ConstantCost(7), [0, 0, 0]),
            (ModelThreeArguments::LinearInX(lin), [1, 0, 0]),
            (ModelThreeArguments::LinearInY(lin), [0, 1, 0]),
            (ModelThreeArguments::LinearInZ(lin), [0, 0, 1]),
            (ModelThreeArguments::QuadraticInZ(quad1), [0, 0, 1]),
            (ModelThreeArguments::LinearInMaxYZ(lin), [0, 1, 1]),
            (ModelThreeArguments::LinearInYAndZ(lin2), [0, 1, 1]),
            (ModelThreeArguments::QuadraticInYAndZ(quad2), [0, 1, 1]),
            (ModelThreeArguments::ExpModCost(expmod), [1, 1, 1]),
        ];
        for (model, exp) in &three_shapes {
            for &(x, y, z) in &[(4, 2, 5), (5, 2, 5), (6, 2, 5), (0, 0, i64::MAX)] {
                let cx = CountingMeasure::new(x);
                let cy = CountingMeasure::new(y);
                let cz = CountingMeasure::new(z);
                assert_eq!(model.eval_lazy(&cx, &cy, &cz), model.eval(x, y, z));
                assert_eq!([cx.calls(), cy.calls(), cz.calls()], *exp, "{model:?}");
            }
        }
        // LiteralInYOrLinearInZ: skips z when y != 0, measures z when y == 0, never measures x.
        let lit = ModelThreeArguments::LiteralInYOrLinearInZ(lin);
        let (cx, cy, cz) = (
            CountingMeasure::new(9),
            CountingMeasure::new(42),
            CountingMeasure::new(6),
        );
        assert_eq!(lit.eval_lazy(&cx, &cy, &cz), lit.eval(9, 42, 6));
        assert_eq!([cx.calls(), cy.calls(), cz.calls()], [0, 1, 0]);
        let (cx, cy, cz) = (
            CountingMeasure::new(9),
            CountingMeasure::new(0),
            CountingMeasure::new(6),
        );
        assert_eq!(lit.eval_lazy(&cx, &cy, &cz), lit.eval(9, 0, 6));
        assert_eq!([cx.calls(), cy.calls(), cz.calls()], [0, 1, 1]);

        // CostingFun<ModelThreeArguments>: writeBits-like (LinearInY, LinearInX) skips z.
        let (cx, cy, cz) = (
            CountingMeasure::new(3),
            CountingMeasure::new(4),
            CountingMeasure::new(5),
        );
        let cf3 = CostingFun::new(
            ModelThreeArguments::LinearInY(lin),
            ModelThreeArguments::LinearInX(lin),
        );
        assert_eq!(cf3.eval_lazy(&cx, &cy, &cz), cf3.eval(3, 4, 5));
        assert_eq!([cx.calls(), cy.calls(), cz.calls()], [1, 1, 0]);

        // ModelFourArguments, ModelFiveArguments, ModelSixArguments.
        let (cx, cy, cz, cu) = (
            CountingMeasure::new(1),
            CountingMeasure::new(2),
            CountingMeasure::new(3),
            CountingMeasure::new(4),
        );
        let cf4_const = CostingFun::new(
            ModelFourArguments::ConstantCost(11),
            ModelFourArguments::ConstantCost(22),
        );
        assert_eq!(
            cf4_const.eval_lazy(&cx, &cy, &cz, &cu),
            cf4_const.eval(1, 2, 3, 4)
        );
        assert_eq!(
            [cx.calls(), cy.calls(), cz.calls(), cu.calls()],
            [0, 0, 0, 0]
        );
        let cf4_lin = CostingFun::new(
            ModelFourArguments::LinearInU(lin),
            ModelFourArguments::LinearInU(lin),
        );
        assert_eq!(
            cf4_lin.eval_lazy(&cx, &cy, &cz, &cu),
            cf4_lin.eval(1, 2, 3, 4)
        );
        assert_eq!(
            [cx.calls(), cy.calls(), cz.calls(), cu.calls()],
            [0, 0, 0, 1]
        );

        let (c1, c2, c3, c4, c5, c6) = (
            CountingMeasure::new(1),
            CountingMeasure::new(2),
            CountingMeasure::new(3),
            CountingMeasure::new(4),
            CountingMeasure::new(5),
            CountingMeasure::new(6),
        );
        let cf5 = CostingFun::new(
            ModelFiveArguments::ConstantCost(12),
            ModelFiveArguments::ConstantCost(3),
        );
        assert_eq!(
            cf5.eval_lazy(&c1, &c2, &c3, &c4, &c5),
            cf5.eval(1, 2, 3, 4, 5)
        );
        assert_eq!(
            [c1.calls(), c2.calls(), c3.calls(), c4.calls(), c5.calls()],
            [0; 5]
        );

        let cf6 = CostingFun::new(
            ModelSixArguments::ConstantCost(94_375),
            ModelSixArguments::ConstantCost(32),
        );
        assert_eq!(
            cf6.eval_lazy(&c1, &c2, &c3, &c4, &c5, &c6),
            cf6.eval(1, 2, 3, 4, 5, 6)
        );
        assert_eq!(
            [
                c1.calls(),
                c2.calls(),
                c3.calls(),
                c4.calls(),
                c5.calls(),
                c6.calls()
            ],
            [0; 6]
        );
    }

    #[test]
    fn min_size_and_diagonal_models_bound_large_data_traversal_in_either_order() {
        use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::super::size::{DataNodeCount, data_nodes_visited, reset_visit_counters};
        use crate::uplc::Constant;

        let small = PlutusData::BigInt(BigInt::Int(Int::from(0))); // size 5, 1 node
        let flat_big = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 50_000]));
        let map_big = PlutusData::Map(KeyValuePairs::Def(vec![
            (small.clone(), small.clone());
            25_000
        ]));
        let mut deep_big = small.clone();
        for _ in 0..5_000 {
            deep_big = PlutusData::Array(MaybeIndefArray::Def(vec![deep_big]));
        }

        let min_fun = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 1_060_367,
                slope: 12_586,
            }),
            ModelTwoArguments::ConstantCost(1),
        );
        let expected_small = min_fun.eval(5, 5);

        for big in [&flat_big, &map_big, &deep_big] {
            reset_visit_counters();
            assert_eq!(min_fun.eval_lazy(big, &small), expected_small);
            assert!(
                data_nodes_visited() <= 4,
                "(big, small) visited={}",
                data_nodes_visited()
            );

            reset_visit_counters();
            assert_eq!(min_fun.eval_lazy(&small, big), expected_small);
            assert!(
                data_nodes_visited() <= 4,
                "(small, big) visited={}",
                data_nodes_visited()
            );
        }

        // Wrapped Constant::Data and DataNodeCount also bound visits in either order.
        let big_const = Constant::Data(crate::uplc::Data::try_from(&flat_big).expect("valid"));
        let small_const = Constant::Data(crate::uplc::Data::try_from(&small).expect("valid"));
        reset_visit_counters();
        assert_eq!(min_fun.eval_lazy(&big_const, &small_const), expected_small);
        assert!(data_nodes_visited() <= 4);
        reset_visit_counters();
        assert_eq!(min_fun.eval_lazy(&small_const, &big_const), expected_small);
        assert!(data_nodes_visited() <= 4);

        let expected_one_node = min_fun.eval(1, 1);
        reset_visit_counters();
        assert_eq!(
            min_fun.eval_lazy(DataNodeCount(&flat_big), DataNodeCount(&small)),
            expected_one_node
        );
        assert!(data_nodes_visited() <= 4);
        reset_visit_counters();
        assert_eq!(
            min_fun.eval_lazy(DataNodeCount(&small), DataNodeCount(&flat_big)),
            expected_one_node
        );
        assert!(data_nodes_visited() <= 4);

        // Diagonal shapes stop early when one Data is small and the other is large.
        let diag = ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
            constant: 777,
            intercept: 10,
            slope: 3,
        });
        reset_visit_counters();
        assert_eq!(diag.eval_lazy(&flat_big, &small), 777);
        assert!(data_nodes_visited() <= 4);
        reset_visit_counters();
        assert_eq!(diag.eval_lazy(&small, &flat_big), 777);
        assert!(data_nodes_visited() <= 4);

        let above = ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
            constant: 888,
            model: Box::new(ModelTwoArguments::ConstantCost(111)),
        });
        reset_visit_counters();
        assert_eq!(above.eval_lazy(&small, &flat_big), 888);
        assert!(data_nodes_visited() <= 4);
        // When x > y and nested model is constant, big is still bounded.
        reset_visit_counters();
        assert_eq!(above.eval_lazy(&flat_big, &small), 111);
        assert!(data_nodes_visited() <= 4);

        let below = ModelTwoArguments::ConstBelowDiagonal(ConstantOrTwoArguments {
            constant: 999,
            model: Box::new(ModelTwoArguments::ConstantCost(222)),
        });
        reset_visit_counters();
        assert_eq!(below.eval_lazy(&flat_big, &small), 999);
        assert!(data_nodes_visited() <= 4);
        reset_visit_counters();
        assert_eq!(below.eval_lazy(&small, &flat_big), 222);
        assert!(data_nodes_visited() <= 4);

        // Drop deep_big iteratively to avoid recursive PlutusData::drop.
        crate::uplc::data::drain_plutus_data(&mut deep_big);
    }

    #[test]
    fn eval_lazy_matches_eager_eval_on_streamed_arguments() {
        use ModelTwoArguments as Two;

        let lin = OneVariableLinear {
            intercept: 10,
            slope: 3,
        };
        // Different slopes, so swapped arguments change the cost.
        let lin2 = TwoVariableLinear {
            intercept: 10,
            slope1: 3,
            slope2: 4,
        };
        let or_two = |model| ConstantOrTwoArguments {
            constant: 77,
            model: Box::new(model),
        };
        let shapes = [
            Two::LinearInX(lin),
            Two::LinearInY(lin),
            Two::LinearInXAndY(lin2),
            Two::MinSize(lin),
            Two::MaxSize(lin),
            Two::LinearOnDiagonal(ConstantOrLinear {
                constant: 99,
                intercept: 10,
                slope: 3,
            }),
            Two::ConstOffDiagonal(ConstantOrOneArgument {
                constant: 98,
                model: ModelOneArgument::LinearInX(lin),
            }),
            Two::ConstAboveDiagonal(or_two(Two::LinearInXAndY(lin2))),
            Two::ConstBelowDiagonal(or_two(Two::LinearInXAndY(lin2))),
            Two::AboveAndBelowDiagonal(or_two(Two::LinearInXAndY(lin2))),
        ];
        // Strings stream in chunks of 100 characters.
        let sizes = [0i64, 1, 99, 100, 101, 250];
        let text = |size: i64| "a".repeat(size as usize);

        // Every pair of shapes, so the memory shape runs on what the CPU shape cached.
        for cpu in &shapes {
            for memory in &shapes {
                let f = CostingFun::new(cpu.clone(), memory.clone());
                for x in sizes {
                    for y in sizes {
                        let expected = f.eval(x, y);
                        let (sx, sy) = (text(x), text(y));
                        let (cx, cy) = (CountingMeasure::new(x), CountingMeasure::new(y));
                        assert_eq!(f.eval_lazy(&sx, &sy), expected, "{f:?} ({x}, {y})");
                        assert_eq!(f.eval_lazy(&cx, &sy), expected, "{f:?} ({x}, {y})");
                        assert_eq!(f.eval_lazy(&sx, &cy), expected, "{f:?} ({x}, {y})");
                        assert_eq!(f.eval_lazy(&cx, &cy), expected, "{f:?} ({x}, {y})");
                    }
                }
            }
        }

        let three_shapes = [
            ModelThreeArguments::LinearInMaxYZ(lin),
            ModelThreeArguments::LinearInYAndZ(lin2),
            ModelThreeArguments::ExpModCost(ExpModCosting {
                coefficient00: 100,
                coefficient11: 20,
                coefficient12: 3,
            }),
        ];
        for model in &three_shapes {
            for x in sizes {
                for (y, z) in [(1, 100), (100, 1), (100, 100), (2, 250)] {
                    assert_eq!(
                        model.eval_lazy(text(x), text(y), text(z)),
                        model.eval(x, y, z),
                        "{model:?} ({x}, {y}, {z})"
                    );
                }
            }
        }
    }

    // Independent reference stream helpers mirroring CostStream.hs and CostingFun/Core.hs.
    fn ref_sum(xs: &[i64]) -> i64 {
        xs.iter().copied().fold(0i64, i64::saturating_add)
    }

    fn ref_add_stream(xs: &[i64], ys: &[i64]) -> Vec<i64> {
        if xs.len() == 1 && ys.len() == 1 {
            return vec![xs[0].saturating_add(ys[0])];
        }
        let mut out = Vec::with_capacity(xs.len() + ys.len());
        let (mut i, mut j) = (0usize, 0usize);
        let mut take_left = true;
        loop {
            if take_left {
                out.push(xs[i]);
                if i + 1 == xs.len() {
                    out.extend_from_slice(&ys[j..]);
                    return out;
                }
                i += 1;
                take_left = false;
            } else {
                out.push(ys[j]);
                if j + 1 == ys.len() {
                    out.extend_from_slice(&xs[i..]);
                    return out;
                }
                j += 1;
                take_left = true;
            }
        }
    }

    fn ref_min_stream(xs: &[i64], ys: &[i64]) -> Vec<i64> {
        if xs.len() == 1 && ys.len() == 1 {
            return vec![xs[0].min(ys[0])];
        }
        let mut out = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        let (mut rem_l, mut rem_r) = (None, None);
        loop {
            let l = match rem_l.take() {
                Some(v) => v,
                None if i < xs.len() => {
                    let v = xs[i];
                    i += 1;
                    v
                }
                None => break,
            };
            let r = match rem_r.take() {
                Some(v) => v,
                None if j < ys.len() => {
                    let v = ys[j];
                    j += 1;
                    v
                }
                None => break,
            };
            match l.cmp(&r) {
                std::cmp::Ordering::Less => {
                    out.push(l);
                    rem_r = Some(r.saturating_sub(l));
                }
                std::cmp::Ordering::Equal => out.push(l),
                std::cmp::Ordering::Greater => {
                    out.push(r);
                    rem_l = Some(l.saturating_sub(r));
                }
            }
        }
        out
    }

    fn ref_scale_linear(intercept: i64, slope: i64, xs: &[i64]) -> i64 {
        let mapped: Vec<i64> = xs.iter().map(|&c| slope.saturating_mul(c)).collect();
        ref_sum(&ref_add_stream(&[intercept], &mapped))
    }

    fn ref_scale_linear2(intercept: i64, slope1: i64, xs: &[i64], slope2: i64, ys: &[i64]) -> i64 {
        let mx: Vec<i64> = xs.iter().map(|&c| slope1.saturating_mul(c)).collect();
        let my: Vec<i64> = ys.iter().map(|&c| slope2.saturating_mul(c)).collect();
        let added = ref_add_stream(&mx, &my);
        ref_sum(&ref_add_stream(&[intercept], &added))
    }

    fn ref_scale_quadratic(c0: i64, c1: i64, c2: i64, xs: &[i64]) -> i64 {
        let mut deltas = Vec::with_capacity(xs.len());
        let mut r = 0i64;
        for &x in xs {
            let delta = 2i64
                .saturating_mul(c2)
                .saturating_mul(x)
                .saturating_mul(r)
                .saturating_add(c2.saturating_mul(x).saturating_mul(x))
                .saturating_add(c1.saturating_mul(x));
            deltas.push(delta);
            r = r.saturating_add(x);
        }
        ref_sum(&ref_add_stream(&[c0], &deltas))
    }

    #[test]
    fn lazy_stream_scaling_matches_reference_saturation_across_all_streamed_shapes() {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::super::size::{DataNodeCount, ValueTotalSize};
        use crate::uplc::{Constant, Type, Value};

        let s101 = "a".repeat(101); // reference Text chunks: [100, 1]
        let s100 = "a".repeat(100); // reference Text chunks: [100] (single chunk)
        let s5 = "hello"; // reference Text chunks: [5] (single chunk)
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0))); // [5]
        let data2 = PlutusData::Array(MaybeIndefArray::Def(vec![i0.clone()])); // [4, 5], nodes [1, 1]
        let list101 = Constant::List(Arc::new(Type::Unit), vec![Constant::Unit; 101].into()); // [100, 1]
        let mut outer = BTreeMap::new();
        outer.insert(
            b"p1".to_vec(),
            BTreeMap::from([(b"a".to_vec(), 1), (b"b".to_vec(), 2)]),
        );
        outer.insert(b"p2".to_vec(), BTreeMap::from([(b"c".to_vec(), 3)]));
        let multi_policy_val = Value::from_validated_map(outer); // reference ValueTotalSize: single chunk [3]

        let lin_sat = OneVariableLinear {
            intercept: -1,
            slope: i64::MAX,
        };
        let quad_sat = OneVariableQuadratic {
            c0: 0,
            c1: -1,
            c2: i64::MAX,
        };

        // ModelOneArgument: linear and quadratic chunkwise saturation vs single-chunk scalar.
        assert_eq!(ref_scale_linear(-1, i64::MAX, &[100, 1]), i64::MAX);
        assert_eq!(ref_scale_linear(-1, i64::MAX, &[100]), i64::MAX - 1);
        assert_eq!(ref_scale_quadratic(0, -1, i64::MAX, &[100, 1]), i64::MAX);
        assert_eq!(ref_scale_quadratic(0, -1, i64::MAX, &[100]), i64::MAX - 100);

        let m1_lin = ModelOneArgument::LinearInX(lin_sat);
        let m1_quad = ModelOneArgument::QuadraticInX(quad_sat);
        // Eager scalar eval stays unchanged.
        assert_eq!(m1_lin.eval(101), i64::MAX - 1);
        assert_eq!(m1_quad.eval(101), i64::MAX - 101);
        // Multi-chunk lazy inputs scale chunkwise.
        assert_eq!(m1_lin.eval_lazy(s101.as_str()), i64::MAX);
        assert_eq!(m1_quad.eval_lazy(s101.as_str()), i64::MAX);
        assert_eq!(
            m1_lin.eval_lazy(&data2),
            ref_scale_linear(-1, i64::MAX, &[4, 5])
        );
        assert_eq!(
            m1_quad.eval_lazy(&data2),
            ref_scale_quadratic(0, -1, i64::MAX, &[4, 5])
        );
        assert_eq!(
            m1_lin.eval_lazy(DataNodeCount(&data2)),
            ref_scale_linear(-1, i64::MAX, &[1, 1])
        );
        assert_eq!(
            m1_quad.eval_lazy(DataNodeCount(&data2)),
            ref_scale_quadratic(0, -1, i64::MAX, &[1, 1])
        );
        assert_eq!(m1_lin.eval_lazy(&list101), i64::MAX);
        assert_eq!(m1_quad.eval_lazy(&list101), i64::MAX);
        // Single-chunk lazy inputs keep single-chunk semantics (including multi-policy Value).
        assert_eq!(m1_lin.eval_lazy(s100.as_str()), i64::MAX - 1);
        assert_eq!(m1_quad.eval_lazy(s100.as_str()), i64::MAX - 100);
        assert_eq!(m1_lin.eval_lazy(&multi_policy_val), i64::MAX - 1);
        assert_eq!(m1_quad.eval_lazy(&multi_policy_val), i64::MAX - 3);
        assert_eq!(
            m1_lin.eval_lazy(ValueTotalSize(&multi_policy_val)),
            i64::MAX - 1
        );

        // ModelTwoArguments: all streamed shapes.
        assert_eq!(
            ModelTwoArguments::LinearInX(lin_sat).eval_lazy(s101.as_str(), s5),
            i64::MAX
        );
        assert_eq!(
            ModelTwoArguments::LinearInY(lin_sat).eval_lazy(s5, s101.as_str()),
            i64::MAX
        );
        assert_eq!(
            ModelTwoArguments::LinearInY2(SubtractedSizes {
                intercept: -1,
                slope: i64::MAX,
                minimum: 99,
            })
            .eval_lazy(s5, s101.as_str()),
            i64::MAX
        );
        assert_eq!(
            ModelTwoArguments::QuadraticInY(quad_sat).eval_lazy(s5, s101.as_str()),
            i64::MAX
        );

        // AddedSizes: single+single collapses via CostLast, whereas multi+single interleaves.
        let added = ModelTwoArguments::AddedSizes(lin_sat);
        assert_eq!(
            added.eval_lazy(s5, s5),
            ref_scale_linear(-1, i64::MAX, &ref_add_stream(&[5], &[5]))
        );
        assert_eq!(added.eval_lazy(s5, s5), i64::MAX - 1);
        assert_eq!(
            added.eval_lazy(s101.as_str(), s5),
            ref_scale_linear(-1, i64::MAX, &ref_add_stream(&[100, 1], &[5]))
        );
        assert_eq!(added.eval_lazy(s101.as_str(), s5), i64::MAX);
        assert_eq!(
            added.eval_lazy(s5, s101.as_str()),
            ref_scale_linear(-1, i64::MAX, &ref_add_stream(&[5], &[100, 1]))
        );
        assert_eq!(added.eval_lazy(s5, s101.as_str()), i64::MAX);
        assert_eq!(
            added.eval_lazy(s101.as_str(), s101.as_str()),
            ref_scale_linear(-1, i64::MAX, &ref_add_stream(&[100, 1], &[100, 1]))
        );

        // LinearInXAndY: single+single vs multi-chunk interleaving order with mixed-sign slopes.
        let lin2_sat = TwoVariableLinear {
            intercept: -10,
            slope1: i64::MAX,
            slope2: i64::MAX,
        };
        let m2_lin2 = ModelTwoArguments::LinearInXAndY(lin2_sat);
        assert_eq!(
            m2_lin2.eval_lazy(s5, s5),
            ref_scale_linear2(-10, i64::MAX, &[5], i64::MAX, &[5])
        );
        assert_eq!(m2_lin2.eval_lazy(s5, s5), i64::MAX - 10);
        assert_eq!(
            m2_lin2.eval_lazy(s101.as_str(), s5),
            ref_scale_linear2(-10, i64::MAX, &[100, 1], i64::MAX, &[5])
        );
        assert_eq!(m2_lin2.eval_lazy(s101.as_str(), s5), i64::MAX);
        assert_eq!(
            m2_lin2.eval_lazy(s5, s101.as_str()),
            ref_scale_linear2(-10, i64::MAX, &[5], i64::MAX, &[100, 1])
        );
        assert_eq!(m2_lin2.eval_lazy(s5, s101.as_str()), i64::MAX);

        // Interleaving order check: positive slope1 vs negative slope2 distinguishes chunk order.
        let lin2_order = TwoVariableLinear {
            intercept: i64::MAX - 5,
            slope1: 1,
            slope2: -1,
        };
        assert_eq!(
            ModelTwoArguments::LinearInXAndY(lin2_order).eval_lazy(s101.as_str(), s101.as_str()),
            ref_scale_linear2(i64::MAX - 5, 1, &[100, 1], -1, &[100, 1])
        );
        assert_eq!(
            ModelTwoArguments::LinearInXAndY(lin2_order).eval_lazy(s101.as_str(), s5),
            ref_scale_linear2(i64::MAX - 5, 1, &[100, 1], -1, &[5])
        );
        assert_eq!(
            ModelTwoArguments::LinearInXAndY(lin2_order).eval_lazy(s5, s101.as_str()),
            ref_scale_linear2(i64::MAX - 5, 1, &[5], -1, &[100, 1])
        );

        // MinSize: minCostStream scales emitted chunks, not collapsed scalar.
        let m2_min = ModelTwoArguments::MinSize(lin_sat);
        assert_eq!(m2_min.eval(101, 101), i64::MAX - 1);
        assert_eq!(
            m2_min.eval_lazy(s101.as_str(), s101.as_str()),
            ref_scale_linear(-1, i64::MAX, &ref_min_stream(&[100, 1], &[100, 1]))
        );
        assert_eq!(m2_min.eval_lazy(s101.as_str(), s101.as_str()), i64::MAX);
        assert_eq!(
            m2_min.eval_lazy(&data2, &i0),
            ref_scale_linear(-1, i64::MAX, &ref_min_stream(&[4, 5], &[5]))
        );
        assert_eq!(m2_min.eval_lazy(&data2, &i0), i64::MAX);
        assert_eq!(
            m2_min.eval_lazy(&i0, &data2),
            ref_scale_linear(-1, i64::MAX, &ref_min_stream(&[5], &[4, 5]))
        );
        assert_eq!(m2_min.eval_lazy(&i0, &data2), i64::MAX);
        // Single-chunk + single-chunk still gives scalar CostLast result.
        assert_eq!(m2_min.eval_lazy(s100.as_str(), s100.as_str()), i64::MAX - 1);

        // Diagonal/collapsed shapes pass CostLast scalar into nested models per Core.hs.
        assert_eq!(
            ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
                constant: 0,
                intercept: -1,
                slope: i64::MAX,
            })
            .eval_lazy(s101.as_str(), s101.as_str()),
            i64::MAX - 1
        );
        assert_eq!(
            ModelTwoArguments::ConstOffDiagonal(ConstantOrOneArgument {
                constant: 0,
                model: ModelOneArgument::QuadraticInX(quad_sat),
            })
            .eval_lazy(s101.as_str(), s101.as_str()),
            i64::MAX - 101
        );
        assert_eq!(
            ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
                constant: 0,
                model: Box::new(ModelTwoArguments::LinearInX(lin_sat)),
            })
            .eval_lazy(s101.as_str(), s5),
            i64::MAX - 1
        );
        assert_eq!(
            ModelTwoArguments::ConstBelowDiagonal(ConstantOrTwoArguments {
                constant: 0,
                model: Box::new(ModelTwoArguments::LinearInY(lin_sat)),
            })
            .eval_lazy(s5, s101.as_str()),
            i64::MAX - 1
        );
        assert_eq!(
            ModelTwoArguments::ConstBelowDiagonal(ConstantOrTwoArguments {
                constant: 0,
                model: Box::new(ModelTwoArguments::QuadraticInY(quad_sat)),
            })
            .eval_lazy(s5, s101.as_str()),
            i64::MAX - 101
        );
        assert_eq!(
            ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
                constant: 0,
                model: Box::new(ModelTwoArguments::MinSize(lin_sat)),
            })
            .eval_lazy(&data2, &i0),
            i64::MAX - 1
        );

        // ModelThreeArguments: all streamed shapes.
        assert_eq!(
            ModelThreeArguments::LinearInX(lin_sat).eval_lazy(s101.as_str(), s5, s5),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::LinearInY(lin_sat).eval_lazy(s5, s101.as_str(), s5),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::LinearInZ(lin_sat).eval_lazy(s5, s5, s101.as_str()),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::QuadraticInZ(quad_sat).eval_lazy(s5, s5, s101.as_str()),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::LiteralInYOrLinearInZ(lin_sat).eval_lazy(s5, "", s101.as_str()),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::LiteralInYOrLinearInZ(lin_sat).eval_lazy(s5, s5, s101.as_str()),
            5
        );
        assert_eq!(
            ModelThreeArguments::LinearInYAndZ(lin2_sat).eval_lazy(s5, s101.as_str(), s5),
            i64::MAX
        );
        assert_eq!(
            ModelThreeArguments::LinearInYAndZ(lin2_order).eval_lazy(
                s5,
                s101.as_str(),
                s101.as_str()
            ),
            ref_scale_linear2(i64::MAX - 5, 1, &[100, 1], -1, &[100, 1])
        );

        // ModelFourArguments: LinearInU.
        assert_eq!(
            ModelFourArguments::LinearInU(lin_sat).eval_lazy(s5, s5, s5, s101.as_str()),
            i64::MAX
        );
    }

    #[test]
    fn mixed_cpu_memory_costing_funs_preserve_chunks_without_retraversal() {
        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::super::size::{data_nodes_visited, reset_visit_counters, str_chunks_visited};

        let s101 = "a".repeat(101); // 2 chunks: [100, 1]
        let s5 = "hello"; // 1 chunk: [5]
        let lin_sat = OneVariableLinear {
            intercept: -1,
            slope: i64::MAX,
        };
        let quad_sat = OneVariableQuadratic {
            c0: 0,
            c1: -1,
            c2: i64::MAX,
        };

        // 1-arg: CPU linear + memory quadratic (and reverse) preserve chunks and scan once.
        let cf1 = CostingFun::new(
            ModelOneArgument::LinearInX(lin_sat),
            ModelOneArgument::QuadraticInX(quad_sat),
        );
        reset_visit_counters();
        assert_eq!(cf1.eval_lazy(s101.as_str()), ExBudget::MAX);
        assert_eq!(str_chunks_visited(), 2);

        // 2-arg: CPU collapses via MaxSize/SubtractedSizes/LinearOnDiagonal, then memory streams!
        let cf2_max_lin = CostingFun::new(
            ModelTwoArguments::MaxSize(OneVariableLinear {
                intercept: 0,
                slope: 1,
            }),
            ModelTwoArguments::LinearInX(lin_sat),
        );
        reset_visit_counters();
        assert_eq!(
            cf2_max_lin.eval_lazy(s101.as_str(), s5),
            ExBudget::new(101, i64::MAX)
        );
        assert_eq!(str_chunks_visited(), 3);

        let cf2_quad_xy_quad_y = CostingFun::new(
            ModelTwoArguments::QuadraticInXAndY(TwoVariableQuadratic {
                minimum: 0,
                c00: 0,
                c10: 1,
                c01: 1,
                c20: 0,
                c11: 0,
                c02: 0,
            }),
            ModelTwoArguments::QuadraticInY(quad_sat),
        );
        reset_visit_counters();
        assert_eq!(
            cf2_quad_xy_quad_y.eval_lazy(s5, s101.as_str()),
            ExBudget::new(106, i64::MAX)
        );
        assert_eq!(str_chunks_visited(), 3);

        let cf2_diag_added = CostingFun::new(
            ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
                constant: 7,
                intercept: -1,
                slope: i64::MAX,
            }),
            ModelTwoArguments::AddedSizes(lin_sat),
        );
        reset_visit_counters();
        assert_eq!(
            cf2_diag_added.eval_lazy(s101.as_str(), s101.as_str()),
            ExBudget::new(i64::MAX - 1, i64::MAX)
        );
        assert_eq!(str_chunks_visited(), 4);

        // Partial consumption in CPU (ConstAboveDiagonal / MinSize) followed by full chunked memory.
        let small = PlutusData::BigInt(BigInt::Int(Int::from(0))); // [5], 1 node
        let data3 = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 3])); // [4, 5, 5, 5], 4 nodes
        let cf2_partial_then_stream = CostingFun::new(
            ModelTwoArguments::ConstAboveDiagonal(ConstantOrTwoArguments {
                constant: 10,
                model: Box::new(ModelTwoArguments::ConstantCost(20)),
            }),
            ModelTwoArguments::LinearInX(lin_sat),
        );
        reset_visit_counters();
        assert_eq!(
            cf2_partial_then_stream.eval_lazy(&data3, &small),
            ExBudget::new(20, i64::MAX)
        );
        assert_eq!(data_nodes_visited(), 3); // 2 in data3 + 1 in small; stops once saturated at i64::MAX

        // Both CPU and memory MinSize on (big, small) remain bounded and visit big only once.
        let big = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 50_000]));
        let cf2_both_min = CostingFun::new(
            ModelTwoArguments::MinSize(lin_sat),
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 10,
                slope: 2,
            }),
        );
        reset_visit_counters();
        assert_eq!(
            cf2_both_min.eval_lazy(&big, &small),
            ExBudget::new(i64::MAX, 20)
        );
        assert!(data_nodes_visited() <= 4);

        // 3-arg: CPU collapses via LinearInMaxYZ / ExpModCost, memory still streams chunks.
        let cf3 = CostingFun::new(
            ModelThreeArguments::LinearInMaxYZ(OneVariableLinear {
                intercept: 0,
                slope: 1,
            }),
            ModelThreeArguments::LinearInYAndZ(TwoVariableLinear {
                intercept: -10,
                slope1: i64::MAX,
                slope2: i64::MAX,
            }),
        );
        reset_visit_counters();
        assert_eq!(
            cf3.eval_lazy(s5, s101.as_str(), s5),
            ExBudget::new(101, i64::MAX)
        );
        assert_eq!(str_chunks_visited(), 3);

        // 4-arg: both CPU and memory linear in u preserve chunks and scan once.
        let cf4 = CostingFun::new(
            ModelFourArguments::LinearInU(lin_sat),
            ModelFourArguments::LinearInU(OneVariableLinear {
                intercept: 1,
                slope: 2,
            }),
        );
        reset_visit_counters();
        assert_eq!(
            cf4.eval_lazy(s5, s5, s5, s101.as_str()),
            ExBudget::new(i64::MAX, 203)
        );
        assert_eq!(str_chunks_visited(), 2);
    }

    #[test]
    fn unsaturated_multichunk_quadratic_stream_includes_cross_term() {
        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        // Text chunks for 101 ASCII scalars are [100, 1]; chunk deltas for c2 = 1 are
        // 100^2 = 10_000 and (2 * 1 * 1 * 100) + 1^2 = 201, totaling 10_201.
        let s101 = "a".repeat(101);
        let quad_sq = OneVariableQuadratic {
            c0: 0,
            c1: 0,
            c2: 1,
        };
        assert_eq!(
            ModelOneArgument::QuadraticInX(quad_sq).eval_lazy(s101.as_str()),
            10_201
        );
        assert_eq!(
            ModelTwoArguments::QuadraticInY(quad_sq).eval_lazy("a", s101.as_str()),
            10_201
        );
        assert_eq!(
            ModelThreeArguments::QuadraticInZ(quad_sq).eval_lazy("a", "a", s101.as_str()),
            10_201
        );

        // Three-chunk string [100, 100, 5] with non-zero c0, c1, c2 != 1:
        // 7 + 3 * 205 + 2 * 205^2 = 7 + 615 + 84_050 = 84_672.
        let s205 = "a".repeat(205);
        let quad_full = OneVariableQuadratic {
            c0: 7,
            c1: 3,
            c2: 2,
        };
        assert_eq!(
            ModelOneArgument::QuadraticInX(quad_full).eval_lazy(s205.as_str()),
            84_672
        );
        assert_eq!(ModelOneArgument::QuadraticInX(quad_full).eval(205), 84_672);

        // Multi-chunk PlutusData [4, 5, 5] (total size 14): 14^2 = 196,
        // and 7 + 3 * 14 + 2 * 14^2 = 441.
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        let data_pair = PlutusData::Array(MaybeIndefArray::Def(vec![i0.clone(), i0]));
        assert_eq!(
            ModelOneArgument::QuadraticInX(quad_sq).eval_lazy(&data_pair),
            196
        );
        assert_eq!(
            ModelOneArgument::QuadraticInX(quad_full).eval_lazy(&data_pair),
            441
        );

        // Mixed CPU/memory costing preserves chunkwise quadratic cross term.
        let mixed = CostingFun::new(
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 0,
                slope: 1,
            }),
            ModelOneArgument::QuadraticInX(quad_sq),
        );
        assert_eq!(mixed.eval_lazy(s101.as_str()), ExBudget::new(101, 10_201));
    }

    #[test]
    fn data_dag_costing_avoids_expansion_and_chunk_retention() {
        use std::sync::Arc;

        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::super::size::{data_nodes_visited, reset_visit_counters};
        use crate::uplc::{Constant, ConstantList, Data};

        fn shared_data_dag(levels: usize) -> Data {
            let mut cur = Data::integer(0);
            for _ in 0..levels {
                let node = Arc::new(Constant::Data(cur));
                let pair = ConstantList::new().cons(Arc::clone(&node)).cons(node);
                cur = Data::list(crate::uplc::DataList::from_constant_list(pair).expect("data"));
            }
            cur
        }

        let dag = shared_data_dag(64);
        let small_data = Data::integer(0);

        // 1-arg Linear+Linear and Quadratic+Linear on a 64-level shared Data DAG.
        let cf1_lin = CostingFun::new(
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 955_506,
                slope: 213_312,
            }),
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 0,
                slope: 2,
            }),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        let expected_sat = cf1_lin.eval(i64::MAX);
        assert_eq!(cf1_lin.eval_lazy(&dag), expected_sat);
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        let cf1_quad = CostingFun::new(
            ModelOneArgument::QuadraticInX(OneVariableQuadratic {
                c0: 10,
                c1: 3,
                c2: 2,
            }),
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 0,
                slope: 2,
            }),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(cf1_quad.eval_lazy(&dag), ExBudget::new(i64::MAX, i64::MAX));
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // Large non-cached PlutusData still caches zero chunks under lockstep 1-arg costing.
        let leaf = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        let flat_big = PlutusData::Array(MaybeIndefArray::Def(vec![leaf; 50_000]));
        reset_chunk_cache_counter();
        let _ = cf1_lin.eval_lazy(&flat_big);
        assert_eq!(chunks_cached(), 0);

        // Negative-intercept monotone LinearInX stops early under restricting limit.
        let cf1_neg_int = CostingFun::new(
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: -1_000,
                slope: 1_000_000,
            }),
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 0,
                slope: 2,
            }),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        let early = cf1_neg_int.eval_lazy_bounded(&dag, Some((10_000_000, 10_000_000)));
        assert!(early.cpu > 10_000_000 || early.mem > 10_000_000);
        assert!(
            data_nodes_visited() <= 20,
            "visited={}",
            data_nodes_visited()
        );
        assert_eq!(chunks_cached(), 0);

        // Negative-intercept saturating LinearInX preserves exact chunkwise saturation ([4, 5]).
        let two_node = Data::list(vec![Data::integer(0)]);
        let cf1_sat = CostingFun::new(
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: -1,
                slope: i64::MAX,
            }),
            ModelOneArgument::ConstantCost(0),
        );
        reset_chunk_cache_counter();
        assert_eq!(cf1_sat.eval_lazy(&two_node), ExBudget::new(i64::MAX, 0));
        assert_eq!(chunks_cached(), 0);

        // 2-arg MinSize+Constant, MinSize+MinSize, and QuadraticInY+LinearInY on shared DAG.
        let cf2_min_const = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 898_148,
                slope: 27_279,
            }),
            ModelTwoArguments::ConstantCost(1),
        );
        for (a, b, expected_sz) in [
            (&dag, &dag, i64::MAX),
            (&dag, &small_data, 5),
            (&small_data, &dag, 5),
        ] {
            reset_visit_counters();
            reset_chunk_cache_counter();
            assert_eq!(
                cf2_min_const.eval_lazy(a, b),
                cf2_min_const.eval(expected_sz, expected_sz)
            );
            assert_eq!(data_nodes_visited(), 0);
            assert_eq!(chunks_cached(), 0);
        }

        let cf2_min_min = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 100,
                slope: 20,
            }),
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 5,
                slope: 3,
            }),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_min_min.eval_lazy(&dag, &dag),
            ExBudget::new(i64::MAX, i64::MAX)
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        let cf2_quad_y = CostingFun::new(
            ModelTwoArguments::QuadraticInY(OneVariableQuadratic {
                c0: 10,
                c1: 3,
                c2: 2,
            }),
            ModelTwoArguments::LinearInY(OneVariableLinear {
                intercept: 0,
                slope: 2,
            }),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_quad_y.eval_lazy(&small_data, &dag),
            ExBudget::new(i64::MAX, i64::MAX)
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // Negative-intercept monotone MinSize stops early under restricting limit.
        let cf2_min_neg = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: -1_000,
                slope: 1_000_000,
            }),
            ModelTwoArguments::ConstantCost(1),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        let early_min = cf2_min_neg.eval_lazy_bounded(&dag, &dag, Some((10_000_000, 10_000_000)));
        assert!(early_min.cpu > 10_000_000);
        assert!(
            data_nodes_visited() <= 40,
            "visited={}",
            data_nodes_visited()
        );
        assert_eq!(chunks_cached(), 0);

        // Negative-intercept saturating MinSize preserves exact chunkwise saturation.
        let cf2_min_sat = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: -1,
                slope: i64::MAX,
            }),
            ModelTwoArguments::ConstantCost(0),
        );
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_min_sat.eval_lazy(&two_node, &two_node),
            ExBudget::new(i64::MAX, 0)
        );
        assert_eq!(chunks_cached(), 0);

        // 4-arg LinearInU + LinearInU caches zero chunks.
        let cf4 = CostingFun::new(
            ModelFourArguments::LinearInU(OneVariableLinear {
                intercept: 1,
                slope: 2,
            }),
            ModelFourArguments::LinearInU(OneVariableLinear {
                intercept: 3,
                slope: 4,
            }),
        );
        reset_chunk_cache_counter();
        assert_eq!(
            cf4.eval_lazy(&small_data, &small_data, &small_data, &flat_big),
            cf4.eval(0, 0, 0, 250_004)
        );
        assert_eq!(chunks_cached(), 0);
    }

    #[test]
    fn early_denial_preserves_known_and_constant_costs_without_expansion() {
        use std::sync::Arc;

        use dashu_int::IBig;
        use pallas_codec::utils::MaybeIndefArray;
        use pallas_primitives::{BigInt, Int, PlutusData};

        use super::super::size::{
            IntegerCostedLiterally, data_nodes_visited, reset_visit_counters,
        };
        use crate::uplc::{Constant, ConstantList, Data, DataList};

        fn shared_data_dag(levels: usize) -> Data {
            let mut cur = Data::integer(0);
            for _ in 0..levels {
                let node = Arc::new(Constant::Data(cur));
                let pair = ConstantList::new().cons(Arc::clone(&node)).cons(node);
                cur = Data::list(DataList::from_constant_list(pair).expect("data"));
            }
            cur
        }

        let small = Data::integer(0);
        let dag = shared_data_dag(64);
        let leaf = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        let flat_big = PlutusData::Array(MaybeIndefArray::Def(vec![leaf; 50_000]));

        // MinSize + ConstantCost on scalar Data preserves full CPU charge on memory denial.
        let cf_min_const = CostingFun::new(
            ModelTwoArguments::MinSize(OneVariableLinear {
                intercept: 898_148,
                slope: 27_279,
            }),
            ModelTwoArguments::ConstantCost(1),
        );
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf_min_const.eval_lazy_bounded(&small, &small, Some((10_000_000_000, 0))),
            cf_min_const.eval(5, 5)
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // MinSize + ConstantCost on 64-level shared Data DAG uses cached O(1) summary.
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf_min_const.eval_lazy_bounded(&dag, &dag, Some((10_000_000_000, 0))),
            cf_min_const.eval(i64::MAX, i64::MAX)
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // MinSize + ConstantCost on uncached 50,000-node PlutusData returns intercept without traversal.
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf_min_const.eval_lazy_bounded(&flat_big, &flat_big, Some((10_000_000_000, 0))),
            ExBudget::new(898_148, 1)
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // ConstantCost + ConstantCost preserves CPU charge on memory denial.
        let cf_const = CostingFun::new(
            ModelTwoArguments::ConstantCost(123_456),
            ModelTwoArguments::ConstantCost(7),
        );
        assert_eq!(
            cf_const.eval_lazy_bounded(&flat_big, &flat_big, Some((10_000_000_000, 0))),
            ExBudget::new(123_456, 7)
        );

        // LinearInX + ConstantCost with IntegerCostedLiterally preserves exact CPU charge.
        let cf_lin_const = CostingFun::new(
            ModelTwoArguments::LinearInX(OneVariableLinear {
                intercept: 116_711,
                slope: 1_957,
            }),
            ModelTwoArguments::ConstantCost(1),
        );
        let ten = IBig::from(10);
        assert_eq!(
            cf_lin_const.eval_lazy_bounded(
                IntegerCostedLiterally(&ten),
                &small,
                Some((10_000_000_000, 0)),
            ),
            cf_lin_const.eval(10, 0)
        );

        // General fallback 2-arg pair preserves known memory cost on tight CPU limit.
        let cf_fallback = CostingFun::new(
            ModelTwoArguments::MaxSize(OneVariableLinear {
                intercept: 1_000,
                slope: 100,
            }),
            ModelTwoArguments::AddedSizes(OneVariableLinear {
                intercept: 7,
                slope: 3,
            }),
        );
        let i_val = IBig::from(1);
        reset_visit_counters();
        reset_chunk_cache_counter();
        assert_eq!(
            cf_fallback.eval_lazy_bounded(&small, &i_val, Some((0, 10_000))),
            ExBudget::new(1_500, 7 + 3 * (5 + 1))
        );
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);

        // General fallback on uncached PlutusData returns memory intercept without traversing for memory.
        reset_visit_counters();
        reset_chunk_cache_counter();
        let fallback_uncached =
            cf_fallback.eval_lazy_bounded(&flat_big, &flat_big, Some((0, 10_000)));
        assert_eq!(fallback_uncached.mem, 7);
        assert!(fallback_uncached.cpu > 0);
        assert_eq!(data_nodes_visited(), 50_001 * 2);

        // Mixed-sign paired quadratic on cached Data::list([Data::integer(0)]) ([4, 5]) must stream.
        let two_node = Data::list(vec![Data::integer(0)]);
        let expected_quad = ref_scale_quadratic(0, -1, i64::MAX, &[4, 5]);
        assert_eq!(expected_quad, i64::MAX);
        let quad_mixed = OneVariableQuadratic {
            c0: 0,
            c1: -1,
            c2: i64::MAX,
        };
        let cf1_quad_mixed = CostingFun::new(
            ModelOneArgument::QuadraticInX(quad_mixed),
            ModelOneArgument::LinearInX(OneVariableLinear {
                intercept: 2,
                slope: 3,
            }),
        );
        reset_chunk_cache_counter();
        assert_eq!(
            cf1_quad_mixed.eval_lazy(&two_node),
            ExBudget::new(expected_quad, 29)
        );
        assert_eq!(chunks_cached(), 0);
        reset_chunk_cache_counter();
        assert_eq!(
            cf1_quad_mixed.eval_lazy_bounded(&two_node, Some((i64::MAX as i128, 100))),
            ExBudget::new(expected_quad, 29)
        );
        assert_eq!(chunks_cached(), 0);

        let cf2_quad_y_lin = CostingFun::new(
            ModelTwoArguments::QuadraticInY(quad_mixed),
            ModelTwoArguments::LinearInY(OneVariableLinear {
                intercept: 2,
                slope: 3,
            }),
        );
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_quad_y_lin.eval_lazy(&small, &two_node),
            ExBudget::new(expected_quad, 29)
        );
        assert_eq!(chunks_cached(), 0);
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_quad_y_lin.eval_lazy_bounded(&small, &two_node, Some((i64::MAX as i128, 100))),
            ExBudget::new(expected_quad, 29)
        );
        assert_eq!(chunks_cached(), 0);

        let cf2_quad_y_const = CostingFun::new(
            ModelTwoArguments::QuadraticInY(quad_mixed),
            ModelTwoArguments::ConstantCost(1),
        );
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_quad_y_const.eval_lazy(&small, &two_node),
            ExBudget::new(expected_quad, 1)
        );
        assert_eq!(chunks_cached(), 0);
        reset_chunk_cache_counter();
        assert_eq!(
            cf2_quad_y_const.eval_lazy_bounded(&small, &two_node, Some((i64::MAX as i128, 100))),
            ExBudget::new(expected_quad, 1)
        );
        assert_eq!(chunks_cached(), 0);
    }
}
