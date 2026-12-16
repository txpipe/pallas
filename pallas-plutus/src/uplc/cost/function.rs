//! Costing function shapes and saturating `i64` arithmetic.
//!
//! Mirrors `PlutusCore.Evaluation.Machine.CostingFun.Core` and `Data.SatInt`
//! (Plutus tag `1.73.0.0`). Every arithmetic operation saturates at
//! `[i64::MIN, i64::MAX]` in the same left-to-right evaluation order as the
//! Haskell reference.

use super::ExBudget;
use super::size::{ExMemoryUsage, SizeStream, StreamCmp, compare_streams, min_streams};

/// Caches a lazily evaluated argument size across CPU and memory costing models.
struct LazyArg<T> {
    value: T,
    cached: Option<i64>,
}

impl<T: ExMemoryUsage> LazyArg<T> {
    #[inline]
    fn new(value: T) -> Self {
        Self {
            value,
            cached: None,
        }
    }

    #[inline]
    fn get(&mut self) -> i64 {
        if let Some(size) = self.cached {
            return size;
        }
        let size = self.value.memory_usage();
        self.cached = Some(size);
        size
    }

    #[inline]
    fn stream(&self) -> SizeStream<'_> {
        match self.cached {
            Some(size) => SizeStream::single(size),
            None => self.value.memory_usage_stream(),
        }
    }

    #[inline]
    fn set_exact(&mut self, exact: Option<i64>) {
        if let Some(size) = exact {
            self.cached = Some(size);
        }
    }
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

    fn eval_arg<X: ExMemoryUsage>(&self, x: &mut LazyArg<X>) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => f.eval(x.get()),
            Self::QuadraticInX(f) => f.eval(x.get()),
        }
    }

    /// Evaluates this one-argument costing model, measuring `x` only if the shape depends on it.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage) -> i64 {
        let mut x = LazyArg::new(x);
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

    /// Evaluates CPU and memory costs, measuring `x` at most once and skipping it if both shapes
    /// are constant.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage) -> ExBudget {
        let mut x = LazyArg::new(x);
        ExBudget::new(self.cpu.eval_arg(&mut x), self.memory.eval_arg(&mut x))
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

    fn eval_args<X: ExMemoryUsage, Y: ExMemoryUsage>(
        &self,
        x: &mut LazyArg<X>,
        y: &mut LazyArg<Y>,
    ) -> i64 {
        let mut current = self;
        loop {
            match current {
                Self::ConstantCost(c) => return *c,
                Self::LinearInX(f) => return f.eval(x.get()),
                Self::LinearInY(f) => return f.eval(y.get()),
                Self::LinearInY2(s) => {
                    return OneVariableLinear {
                        intercept: s.intercept,
                        slope: s.slope,
                    }
                    .eval(y.get());
                }
                Self::LinearInXAndY(f) => return f.eval(x.get(), y.get()),
                Self::AddedSizes(f) => return f.eval(x.get().saturating_add(y.get())),
                Self::SubtractedSizes(s) => return s.eval(x.get(), y.get()),
                Self::MultipliedSizes(f) => return f.eval(x.get().saturating_mul(y.get())),
                Self::MinSize(f) => {
                    let (min_val, exact_x, exact_y) = min_streams(x.stream(), y.stream());
                    x.set_exact(exact_x);
                    y.set_exact(exact_y);
                    return f.eval(min_val);
                }
                Self::MaxSize(f) => return f.eval(x.get().max(y.get())),
                Self::LinearOnDiagonal(c) => match compare_streams(x.stream(), y.stream()) {
                    StreamCmp::Equal(v) => {
                        x.set_exact(Some(v));
                        y.set_exact(Some(v));
                        return OneVariableLinear {
                            intercept: c.intercept,
                            slope: c.slope,
                        }
                        .eval(v);
                    }
                    StreamCmp::Less { a, b } => {
                        x.set_exact(Some(a));
                        y.set_exact(b);
                        return c.constant;
                    }
                    StreamCmp::Greater { a, b } => {
                        x.set_exact(a);
                        y.set_exact(Some(b));
                        return c.constant;
                    }
                },
                Self::ConstOffDiagonal(c) => match compare_streams(x.stream(), y.stream()) {
                    StreamCmp::Equal(v) => {
                        x.set_exact(Some(v));
                        y.set_exact(Some(v));
                        return c.model.eval(v);
                    }
                    StreamCmp::Less { a, b } => {
                        x.set_exact(Some(a));
                        y.set_exact(b);
                        return c.constant;
                    }
                    StreamCmp::Greater { a, b } => {
                        x.set_exact(a);
                        y.set_exact(Some(b));
                        return c.constant;
                    }
                },
                Self::ConstAboveDiagonal(c) => match compare_streams(x.stream(), y.stream()) {
                    StreamCmp::Less { a, b } => {
                        x.set_exact(Some(a));
                        y.set_exact(b);
                        return c.constant;
                    }
                    StreamCmp::Equal(v) => {
                        x.set_exact(Some(v));
                        y.set_exact(Some(v));
                        return c.model.eval(v, v);
                    }
                    StreamCmp::Greater { a, b } => {
                        x.set_exact(a);
                        y.set_exact(Some(b));
                        current = &c.model;
                    }
                },
                Self::ConstBelowDiagonal(c) => match compare_streams(x.stream(), y.stream()) {
                    StreamCmp::Greater { a, b } => {
                        x.set_exact(a);
                        y.set_exact(Some(b));
                        return c.constant;
                    }
                    StreamCmp::Equal(v) => {
                        x.set_exact(Some(v));
                        y.set_exact(Some(v));
                        return c.model.eval(v, v);
                    }
                    StreamCmp::Less { a, b } => {
                        x.set_exact(Some(a));
                        y.set_exact(b);
                        current = &c.model;
                    }
                },
                Self::QuadraticInY(f) => return f.eval(y.get()),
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

    /// Evaluates this two-argument costing model lazily, measuring only the arguments used by
    /// the shape and bounding `MinSize` and diagonal comparisons to the smaller argument.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage, y: impl ExMemoryUsage) -> i64 {
        let mut x = LazyArg::new(x);
        let mut y = LazyArg::new(y);
        self.eval_args(&mut x, &mut y)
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

    /// Evaluates CPU and memory costs lazily, measuring each argument only when needed and
    /// bounding `MinSize` and diagonal comparisons to the smaller argument.
    #[inline]
    pub fn eval_lazy(&self, x: impl ExMemoryUsage, y: impl ExMemoryUsage) -> ExBudget {
        let mut x = LazyArg::new(x);
        let mut y = LazyArg::new(y);
        ExBudget::new(
            self.cpu.eval_args(&mut x, &mut y),
            self.memory.eval_args(&mut x, &mut y),
        )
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
        x: &mut LazyArg<X>,
        y: &mut LazyArg<Y>,
        z: &mut LazyArg<Z>,
    ) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInX(f) => f.eval(x.get()),
            Self::LinearInY(f) => f.eval(y.get()),
            Self::LinearInZ(f) => f.eval(z.get()),
            Self::QuadraticInZ(f) => f.eval(z.get()),
            Self::LiteralInYOrLinearInZ(f) => {
                let yv = y.get();
                if yv == 0 { f.eval(z.get()) } else { yv }
            }
            Self::LinearInMaxYZ(f) => f.eval(y.get().max(z.get())),
            Self::LinearInYAndZ(f) => f.eval(y.get(), z.get()),
            Self::QuadraticInYAndZ(f) => f.eval(y.get(), z.get()),
            Self::ExpModCost(f) => {
                let ee = y.get();
                let mm = z.get();
                let apply_penalty = match compare_streams(x.stream(), SizeStream::single(mm)) {
                    StreamCmp::Less { a, .. } => {
                        x.set_exact(Some(a));
                        false
                    }
                    StreamCmp::Equal(v) => {
                        x.set_exact(Some(v));
                        false
                    }
                    StreamCmp::Greater { a, .. } => {
                        x.set_exact(a);
                        true
                    }
                };
                f.eval_with_penalty(ee, mm, apply_penalty)
            }
        }
    }

    /// Evaluates this three-argument costing model lazily, measuring only the arguments used by
    /// the shape.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
    ) -> i64 {
        let mut x = LazyArg::new(x);
        let mut y = LazyArg::new(y);
        let mut z = LazyArg::new(z);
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

    /// Evaluates CPU and memory costs lazily, measuring only the arguments used by either shape.
    #[inline]
    pub fn eval_lazy(
        &self,
        x: impl ExMemoryUsage,
        y: impl ExMemoryUsage,
        z: impl ExMemoryUsage,
    ) -> ExBudget {
        let mut x = LazyArg::new(x);
        let mut y = LazyArg::new(y);
        let mut z = LazyArg::new(z);
        ExBudget::new(
            self.cpu.eval_args(&mut x, &mut y, &mut z),
            self.memory.eval_args(&mut x, &mut y, &mut z),
        )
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

    fn eval_args<U: ExMemoryUsage>(&self, u: &mut LazyArg<U>) -> i64 {
        match *self {
            Self::ConstantCost(c) => c,
            Self::LinearInU(f) => f.eval(u.get()),
        }
    }

    /// Evaluates this four-argument costing model lazily, measuring only `u` when linear.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
    ) -> i64 {
        let mut u = LazyArg::new(u);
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

    /// Evaluates CPU and memory costs lazily, measuring only `u` if either shape depends on it.
    #[inline]
    pub fn eval_lazy(
        &self,
        _x: impl ExMemoryUsage,
        _y: impl ExMemoryUsage,
        _z: impl ExMemoryUsage,
        u: impl ExMemoryUsage,
    ) -> ExBudget {
        let mut u = LazyArg::new(u);
        ExBudget::new(self.cpu.eval_args(&mut u), self.memory.eval_args(&mut u))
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
        let big_const = Constant::Data(flat_big.clone());
        let small_const = Constant::Data(small.clone());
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

        // Drop deep_big iteratively via Constant::Data to avoid recursive PlutusData::drop.
        drop(Constant::Data(deep_big));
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
                        model.eval_lazy(&text(x), &text(y), &text(z)),
                        model.eval(x, y, z),
                        "{model:?} ({x}, {y}, {z})"
                    );
                }
            }
        }
    }
}
