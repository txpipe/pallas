//! Stack-safe trait implementations for recursive UPLC AST types.
//!
//! `Term`, `Type`, and `Constant` (including embedded `PlutusData`) can nest
//! thousands of levels deep inside valid flat-encoded scripts. Every recursive
//! traversal (`Drop`, `Clone`, `PartialEq`, `Hash`, `Debug`) runs on an
//! explicit heap stack so deep trees never overflow a 2 MiB thread stack.

use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

use super::{Constant, Data, DataView, Term, Type};

fn detach_term_children(term: &mut Term, pending: &mut Vec<Arc<Term>>) {
    static DUMMY: LazyLock<Arc<Term>> = LazyLock::new(|| Arc::new(Term::Error));
    let dummy = &*DUMMY;
    match term {
        Term::Delay(inner) | Term::Lambda(inner) | Term::Force(inner) => {
            if !Arc::ptr_eq(inner, dummy) {
                pending.push(std::mem::replace(inner, Arc::clone(dummy)));
            }
        }
        Term::Apply { function, argument } => {
            if !Arc::ptr_eq(function, dummy) {
                pending.push(std::mem::replace(function, Arc::clone(dummy)));
            }
            if !Arc::ptr_eq(argument, dummy) {
                pending.push(std::mem::replace(argument, Arc::clone(dummy)));
            }
        }
        Term::Constr { fields, .. } => {
            if !fields.is_empty() {
                pending.extend(std::mem::take(fields));
            }
        }
        Term::Case {
            scrutinee,
            branches,
        } => {
            if !Arc::ptr_eq(scrutinee, dummy) {
                pending.push(std::mem::replace(scrutinee, Arc::clone(dummy)));
            }
            if !branches.is_empty() {
                pending.extend(std::mem::take(branches));
            }
        }
        Term::Var(_) | Term::Constant(_) | Term::Error | Term::Builtin(_) => {}
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        if matches!(
            self,
            Self::Var(_) | Self::Constant(_) | Self::Error | Self::Builtin(_)
        ) {
            return;
        }
        let mut pending = Vec::new();
        detach_term_children(self, &mut pending);
        while let Some(arc) = pending.pop() {
            if let Ok(mut inner) = Arc::try_unwrap(arc) {
                detach_term_children(&mut inner, &mut pending);
            }
        }
    }
}

impl PartialEq for Term {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right) {
                continue;
            }
            match (left, right) {
                (Self::Var(a), Self::Var(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Delay(a), Self::Delay(b))
                | (Self::Lambda(a), Self::Lambda(b))
                | (Self::Force(a), Self::Force(b)) => {
                    pending.push((a, b));
                }
                (
                    Self::Apply {
                        function: lf,
                        argument: la,
                    },
                    Self::Apply {
                        function: rf,
                        argument: ra,
                    },
                ) => {
                    pending.push((la, ra));
                    pending.push((lf, rf));
                }
                (Self::Constant(a), Self::Constant(b)) => {
                    if !Arc::ptr_eq(a, b) && a != b {
                        return false;
                    }
                }
                (Self::Error, Self::Error) => {}
                (Self::Builtin(a), Self::Builtin(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (
                    Self::Constr {
                        tag: lt,
                        fields: lf,
                    },
                    Self::Constr {
                        tag: rt,
                        fields: rf,
                    },
                ) => {
                    if lt != rt || lf.len() != rf.len() {
                        return false;
                    }
                    pending.extend(
                        lf.iter()
                            .rev()
                            .zip(rf.iter().rev())
                            .map(|(a, b)| (&**a, &**b)),
                    );
                }
                (
                    Self::Case {
                        scrutinee: ls,
                        branches: lb,
                    },
                    Self::Case {
                        scrutinee: rs,
                        branches: rb,
                    },
                ) => {
                    if lb.len() != rb.len() {
                        return false;
                    }
                    pending.extend(
                        lb.iter()
                            .rev()
                            .zip(rb.iter().rev())
                            .map(|(a, b)| (&**a, &**b)),
                    );
                    pending.push((ls, rs));
                }
                _ => return false,
            }
        }
        true
    }
}

impl fmt::Debug for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Step<'a> {
            Term(&'a Term),
            Str(&'static str),
        }

        let mut stack = vec![Step::Term(self)];
        while let Some(step) = stack.pop() {
            match step {
                Step::Str(s) => f.write_str(s)?,
                Step::Term(term) => match term {
                    Self::Var(i) => write!(f, "Var({i})")?,
                    Self::Delay(inner) => {
                        f.write_str("Delay(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Term(inner));
                    }
                    Self::Lambda(inner) => {
                        f.write_str("Lambda(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Term(inner));
                    }
                    Self::Apply { function, argument } => {
                        f.write_str("Apply { function: ")?;
                        stack.push(Step::Str(" }"));
                        stack.push(Step::Term(argument));
                        stack.push(Step::Str(", argument: "));
                        stack.push(Step::Term(function));
                    }
                    Self::Constant(constant) => {
                        f.write_str("Constant(")?;
                        fmt::Debug::fmt(constant.as_ref(), f)?;
                        f.write_str(")")?;
                    }
                    Self::Force(inner) => {
                        f.write_str("Force(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Term(inner));
                    }
                    Self::Error => f.write_str("Error")?,
                    Self::Builtin(fun) => write!(f, "Builtin({fun:?})")?,
                    Self::Constr { tag, fields } => {
                        write!(f, "Constr {{ tag: {tag}, fields: [")?;
                        stack.push(Step::Str("] }"));
                        for (idx, field) in fields.iter().enumerate().rev() {
                            stack.push(Step::Term(field));
                            if idx > 0 {
                                stack.push(Step::Str(", "));
                            }
                        }
                    }
                    Self::Case {
                        scrutinee,
                        branches,
                    } => {
                        f.write_str("Case { scrutinee: ")?;
                        stack.push(Step::Str("] }"));
                        for (idx, branch) in branches.iter().enumerate().rev() {
                            stack.push(Step::Term(branch));
                            if idx > 0 {
                                stack.push(Step::Str(", "));
                            }
                        }
                        stack.push(Step::Str(", branches: ["));
                        stack.push(Step::Term(scrutinee));
                    }
                },
            }
        }
        Ok(())
    }
}

fn detach_type_children(ty: &mut Type, pending: &mut Vec<Arc<Type>>) {
    static DUMMY: LazyLock<Arc<Type>> = LazyLock::new(|| Arc::new(Type::Unit));
    let dummy = &*DUMMY;
    match ty {
        Type::List(elem) | Type::Array(elem) => {
            if !Arc::ptr_eq(elem, dummy) {
                pending.push(std::mem::replace(elem, Arc::clone(dummy)));
            }
        }
        Type::Pair(fst, snd) => {
            if !Arc::ptr_eq(fst, dummy) {
                pending.push(std::mem::replace(fst, Arc::clone(dummy)));
            }
            if !Arc::ptr_eq(snd, dummy) {
                pending.push(std::mem::replace(snd, Arc::clone(dummy)));
            }
        }
        Type::Integer
        | Type::ByteString
        | Type::String
        | Type::Unit
        | Type::Bool
        | Type::Data
        | Type::Bls12_381G1Element
        | Type::Bls12_381G2Element
        | Type::Bls12_381MlResult
        | Type::Value => {}
    }
}

impl Drop for Type {
    fn drop(&mut self) {
        if !matches!(self, Self::List(_) | Self::Pair(_, _) | Self::Array(_)) {
            return;
        }
        let mut pending = Vec::new();
        detach_type_children(self, &mut pending);
        while let Some(arc) = pending.pop() {
            if let Ok(mut inner) = Arc::try_unwrap(arc) {
                detach_type_children(&mut inner, &mut pending);
            }
        }
    }
}

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right) {
                continue;
            }
            match (left, right) {
                (Self::Integer, Self::Integer)
                | (Self::ByteString, Self::ByteString)
                | (Self::String, Self::String)
                | (Self::Unit, Self::Unit)
                | (Self::Bool, Self::Bool)
                | (Self::Data, Self::Data)
                | (Self::Bls12_381G1Element, Self::Bls12_381G1Element)
                | (Self::Bls12_381G2Element, Self::Bls12_381G2Element)
                | (Self::Bls12_381MlResult, Self::Bls12_381MlResult)
                | (Self::Value, Self::Value) => {}
                (Self::List(a), Self::List(b)) | (Self::Array(a), Self::Array(b)) => {
                    pending.push((a, b));
                }
                (Self::Pair(la, lb), Self::Pair(ra, rb)) => {
                    pending.push((lb, rb));
                    pending.push((la, ra));
                }
                _ => return false,
            }
        }
        true
    }
}

impl Hash for Type {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut pending = vec![self];
        while let Some(ty) = pending.pop() {
            match ty {
                Self::Integer => 0u8.hash(state),
                Self::ByteString => 1u8.hash(state),
                Self::String => 2u8.hash(state),
                Self::Unit => 3u8.hash(state),
                Self::Bool => 4u8.hash(state),
                Self::List(elem) => {
                    5u8.hash(state);
                    pending.push(elem);
                }
                Self::Pair(fst, snd) => {
                    6u8.hash(state);
                    pending.push(snd);
                    pending.push(fst);
                }
                Self::Data => 7u8.hash(state),
                Self::Bls12_381G1Element => 8u8.hash(state),
                Self::Bls12_381G2Element => 9u8.hash(state),
                Self::Bls12_381MlResult => 10u8.hash(state),
                Self::Array(elem) => {
                    11u8.hash(state);
                    pending.push(elem);
                }
                Self::Value => 12u8.hash(state),
            }
        }
    }
}

impl fmt::Debug for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Step<'a> {
            Type(&'a Type),
            Str(&'static str),
        }

        let mut stack = vec![Step::Type(self)];
        while let Some(step) = stack.pop() {
            match step {
                Step::Str(s) => f.write_str(s)?,
                Step::Type(ty) => match ty {
                    Self::Integer => f.write_str("Integer")?,
                    Self::ByteString => f.write_str("ByteString")?,
                    Self::String => f.write_str("String")?,
                    Self::Unit => f.write_str("Unit")?,
                    Self::Bool => f.write_str("Bool")?,
                    Self::List(elem) => {
                        f.write_str("List(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Type(elem));
                    }
                    Self::Pair(fst, snd) => {
                        f.write_str("Pair(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Type(snd));
                        stack.push(Step::Str(", "));
                        stack.push(Step::Type(fst));
                    }
                    Self::Data => f.write_str("Data")?,
                    Self::Bls12_381G1Element => f.write_str("Bls12_381G1Element")?,
                    Self::Bls12_381G2Element => f.write_str("Bls12_381G2Element")?,
                    Self::Bls12_381MlResult => f.write_str("Bls12_381MlResult")?,
                    Self::Array(elem) => {
                        f.write_str("Array(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Type(elem));
                    }
                    Self::Value => f.write_str("Value")?,
                },
            }
        }
        Ok(())
    }
}

fn detach_constant_children(constant: &mut Constant, pending_arcs: &mut Vec<Arc<Constant>>) {
    static DUMMY: LazyLock<Arc<Constant>> = LazyLock::new(|| Arc::new(Constant::Unit));
    let dummy = &*DUMMY;
    match constant {
        Constant::List(_, items) => items.detach_into(pending_arcs),
        Constant::Array(_, items) => items.detach_into(pending_arcs),
        Constant::Pair(fst, snd) => {
            if !Arc::ptr_eq(fst, dummy) {
                pending_arcs.push(std::mem::replace(fst, Arc::clone(dummy)));
            }
            if !Arc::ptr_eq(snd, dummy) {
                pending_arcs.push(std::mem::replace(snd, Arc::clone(dummy)));
            }
        }
        Constant::Data(data) => data.detach_into(pending_arcs),
        Constant::Integer(_)
        | Constant::ByteString(_)
        | Constant::String(_)
        | Constant::Unit
        | Constant::Bool(_)
        | Constant::Bls12_381G1Element(_)
        | Constant::Bls12_381G2Element(_)
        | Constant::Bls12_381MlResult(_)
        | Constant::Value(_) => {}
    }
}

impl Drop for Constant {
    fn drop(&mut self) {
        if !matches!(
            self,
            Self::List(_, _) | Self::Array(_, _) | Self::Pair(_, _) | Self::Data(_)
        ) {
            return;
        }
        let mut pending_arcs = Vec::new();
        detach_constant_children(self, &mut pending_arcs);
        drop_constants(pending_arcs);
    }
}

/// Drops constants and everything only they hold on an explicit heap stack.
pub(super) fn drop_constants(mut pending_arcs: Vec<Arc<Constant>>) {
    while let Some(arc) = pending_arcs.pop() {
        if let Some(mut inner) = Arc::into_inner(arc) {
            detach_constant_children(&mut inner, &mut pending_arcs);
        }
    }
}

impl Clone for Constant {
    fn clone(&self) -> Self {
        match self {
            Constant::Integer(i) => Constant::Integer(i.clone()),
            Constant::ByteString(b) => Constant::ByteString(b.clone()),
            Constant::String(s) => Constant::String(s.clone()),
            Constant::Unit => Constant::Unit,
            Constant::Bool(b) => Constant::Bool(*b),
            Constant::Data(d) => Constant::Data(d.clone()),
            Constant::Bls12_381G1Element(g) => Constant::Bls12_381G1Element(g.clone()),
            Constant::Bls12_381G2Element(g) => Constant::Bls12_381G2Element(g.clone()),
            Constant::Bls12_381MlResult(m) => Constant::Bls12_381MlResult(m.clone()),
            Constant::Value(v) => Constant::Value(v.clone()),
            Constant::Pair(fst, snd) => Constant::Pair(Arc::clone(fst), Arc::clone(snd)),
            Constant::List(ty, items) => Constant::List(Arc::clone(ty), items.clone()),
            Constant::Array(ty, items) => Constant::Array(Arc::clone(ty), items.clone()),
        }
    }
}

/// Structural `Type` equality cache memoizing `(left, right)` pointer pairs.
///
/// Only pairs verified structurally equal remain in `seen`; any pairs inserted
/// during a failing [`Self::eq`] call are rolled back so callers can safely
/// reuse the cache after a `false` result.
#[derive(Default)]
struct TypeEqCache<'a> {
    seen: HashSet<(*const Type, *const Type)>,
    pending: Vec<(&'a Type, &'a Type)>,
    added: Vec<(*const Type, *const Type)>,
}

impl<'a> TypeEqCache<'a> {
    fn eq(&mut self, left: &'a Type, right: &'a Type) -> bool {
        debug_assert!(self.pending.is_empty());
        debug_assert!(self.added.is_empty());
        self.pending.push((left, right));
        while let Some((l, r)) = self.pending.pop() {
            if std::ptr::eq(l, r) {
                continue;
            }
            match (l, r) {
                (Type::Integer, Type::Integer)
                | (Type::ByteString, Type::ByteString)
                | (Type::String, Type::String)
                | (Type::Unit, Type::Unit)
                | (Type::Bool, Type::Bool)
                | (Type::Data, Type::Data)
                | (Type::Bls12_381G1Element, Type::Bls12_381G1Element)
                | (Type::Bls12_381G2Element, Type::Bls12_381G2Element)
                | (Type::Bls12_381MlResult, Type::Bls12_381MlResult)
                | (Type::Value, Type::Value) => {}
                (Type::List(a), Type::List(b)) | (Type::Array(a), Type::Array(b)) => {
                    let pair = (l as *const Type, r as *const Type);
                    if self.seen.insert(pair) {
                        self.added.push(pair);
                        self.pending.push((a.as_ref(), b.as_ref()));
                    }
                }
                (Type::Pair(la, lb), Type::Pair(ra, rb)) => {
                    let pair = (l as *const Type, r as *const Type);
                    if self.seen.insert(pair) {
                        self.added.push(pair);
                        self.pending.push((lb.as_ref(), rb.as_ref()));
                        self.pending.push((la.as_ref(), ra.as_ref()));
                    }
                }
                _ => {
                    for pair in self.added.drain(..) {
                        self.seen.remove(&pair);
                    }
                    self.pending.clear();
                    return false;
                }
            }
        }
        self.added.clear();
        true
    }
}

impl PartialEq for Constant {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        let mut type_eq_cache: Option<TypeEqCache<'_>> = None;
        let mut seen_pairs: Option<HashSet<(*const Constant, *const Constant)>> = None;
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right) {
                continue;
            }
            match (left, right) {
                (Self::Integer(a), Self::Integer(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::ByteString(a), Self::ByteString(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::String(a), Self::String(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Unit, Self::Unit) => {}
                (Self::Bool(a), Self::Bool(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::List(lt, lx), Self::List(rt, rx)) => {
                    if lx.len() != rx.len() {
                        return false;
                    }
                    if !Arc::ptr_eq(lt, rt)
                        && !type_eq_cache
                            .get_or_insert_with(TypeEqCache::default)
                            .eq(lt, rt)
                    {
                        return false;
                    }
                    // Cells both lists share are equal; compare the ones before them.
                    let (mut left, mut right) = (lx, rx);
                    while let (Some((l, left_tail)), Some((r, right_tail))) =
                        (left.split_first(), right.split_first())
                    {
                        if left.ptr_eq(right) {
                            break;
                        }
                        pending.push((l.as_ref(), r.as_ref()));
                        (left, right) = (left_tail, right_tail);
                    }
                }
                (Self::Array(lt, lx), Self::Array(rt, rx)) => {
                    if lx.len() != rx.len() {
                        return false;
                    }
                    if !Arc::ptr_eq(lt, rt)
                        && !type_eq_cache
                            .get_or_insert_with(TypeEqCache::default)
                            .eq(lt, rt)
                    {
                        return false;
                    }
                    if lx.ptr_eq(rx) {
                        continue;
                    }
                    for (l, r) in lx.iter_arcs().rev().zip(rx.iter_arcs().rev()) {
                        if Arc::ptr_eq(l, r) {
                            continue;
                        }
                        if (Arc::strong_count(l) > 1 || Arc::strong_count(r) > 1)
                            && !seen_pairs
                                .get_or_insert_with(HashSet::new)
                                .insert((Arc::as_ptr(l), Arc::as_ptr(r)))
                        {
                            continue;
                        }
                        pending.push((l.as_ref(), r.as_ref()));
                    }
                }
                (Self::Pair(la, lb), Self::Pair(ra, rb)) => {
                    for (l, r) in [(lb, rb), (la, ra)] {
                        if Arc::ptr_eq(l, r) {
                            continue;
                        }
                        if (Arc::strong_count(l) > 1 || Arc::strong_count(r) > 1)
                            && !seen_pairs
                                .get_or_insert_with(HashSet::new)
                                .insert((Arc::as_ptr(l), Arc::as_ptr(r)))
                        {
                            continue;
                        }
                        pending.push((l, r));
                    }
                }
                (Self::Data(a), Self::Data(b)) => match (a.view(), b.view()) {
                    (DataView::Constr(lt, lf), DataView::Constr(rt, rf)) => {
                        if !std::ptr::eq(lt, rt) && lt != rt {
                            return false;
                        }
                        let (lx, rx) = (lf.as_constant_list(), rf.as_constant_list());
                        if lx.len() != rx.len() {
                            return false;
                        }
                        let (mut left_l, mut right_l) = (lx, rx);
                        while let (Some((l, left_tail)), Some((r, right_tail))) =
                            (left_l.split_first(), right_l.split_first())
                        {
                            if left_l.ptr_eq(right_l) {
                                break;
                            }
                            if !Arc::ptr_eq(l, r)
                                && ((Arc::strong_count(l) <= 1 && Arc::strong_count(r) <= 1)
                                    || seen_pairs
                                        .get_or_insert_with(HashSet::new)
                                        .insert((Arc::as_ptr(l), Arc::as_ptr(r))))
                            {
                                pending.push((l.as_ref(), r.as_ref()));
                            }
                            (left_l, right_l) = (left_tail, right_tail);
                        }
                    }
                    (DataView::List(la), DataView::List(ra)) => {
                        let (lx, rx) = (la.as_constant_list(), ra.as_constant_list());
                        if lx.len() != rx.len() {
                            return false;
                        }
                        let (mut left_l, mut right_l) = (lx, rx);
                        while let (Some((l, left_tail)), Some((r, right_tail))) =
                            (left_l.split_first(), right_l.split_first())
                        {
                            if left_l.ptr_eq(right_l) {
                                break;
                            }
                            if !Arc::ptr_eq(l, r)
                                && ((Arc::strong_count(l) <= 1 && Arc::strong_count(r) <= 1)
                                    || seen_pairs
                                        .get_or_insert_with(HashSet::new)
                                        .insert((Arc::as_ptr(l), Arc::as_ptr(r))))
                            {
                                pending.push((l.as_ref(), r.as_ref()));
                            }
                            (left_l, right_l) = (left_tail, right_tail);
                        }
                    }
                    (DataView::Map(lm), DataView::Map(rm)) => {
                        let (lx, rx) = (lm.as_constant_list(), rm.as_constant_list());
                        if lx.len() != rx.len() {
                            return false;
                        }
                        let (mut left_l, mut right_l) = (lx, rx);
                        while let (Some((l, left_tail)), Some((r, right_tail))) =
                            (left_l.split_first(), right_l.split_first())
                        {
                            if left_l.ptr_eq(right_l) {
                                break;
                            }
                            if !Arc::ptr_eq(l, r)
                                && ((Arc::strong_count(l) <= 1 && Arc::strong_count(r) <= 1)
                                    || seen_pairs
                                        .get_or_insert_with(HashSet::new)
                                        .insert((Arc::as_ptr(l), Arc::as_ptr(r))))
                            {
                                pending.push((l.as_ref(), r.as_ref()));
                            }
                            (left_l, right_l) = (left_tail, right_tail);
                        }
                    }
                    (DataView::I(li), DataView::I(ri)) => {
                        if !std::ptr::eq(li, ri) && li != ri {
                            return false;
                        }
                    }
                    (DataView::B(lb), DataView::B(rb)) => {
                        if !std::ptr::eq(lb, rb) && lb != rb {
                            return false;
                        }
                    }
                    _ => return false,
                },
                (Self::Bls12_381G1Element(a), Self::Bls12_381G1Element(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Bls12_381G2Element(a), Self::Bls12_381G2Element(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Bls12_381MlResult(a), Self::Bls12_381MlResult(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Value(a), Self::Value(b)) => {
                    if a != b {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl Constant {
    fn fmt_with_expected<'a>(
        &'a self,
        f: &mut fmt::Formatter<'_>,
        expected: Option<&'a Type>,
    ) -> fmt::Result {
        enum Step<'a> {
            Constant(&'a Constant, Option<&'a Type>),
            Data(&'a Data),
            Str(&'static str),
        }

        fn push_data_list<'a>(stack: &mut Vec<Step<'a>>, items: &'a super::DataList) {
            let first = stack.len();
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    stack.push(Step::Str(", "));
                }
                stack.push(Step::Data(item));
            }
            stack[first..].reverse();
        }

        let mut stack = vec![Step::Constant(self, expected)];
        let mut type_eq_cache: Option<TypeEqCache<'a>> = None;
        while let Some(step) = stack.pop() {
            match step {
                Step::Str(s) => f.write_str(s)?,
                Step::Constant(constant, expected) => match constant {
                    Self::Integer(i) => write!(f, "Integer({i:?})")?,
                    Self::ByteString(b) => write!(f, "ByteString({b:?})")?,
                    Self::String(s) => write!(f, "String({s:?})")?,
                    Self::Unit => f.write_str("Unit")?,
                    Self::Bool(b) => write!(f, "Bool({b:?})")?,
                    Self::List(ty, items) => {
                        let elide_ty = matches!(
                            expected,
                            Some(Type::List(exp))
                                if Arc::ptr_eq(ty, exp)
                                    || type_eq_cache
                                        .get_or_insert_with(TypeEqCache::default)
                                        .eq(ty, exp)
                        );
                        if elide_ty {
                            f.write_str("List([")?;
                        } else {
                            f.write_str("List(")?;
                            fmt::Debug::fmt(ty.as_ref(), f)?;
                            f.write_str(", [")?;
                        }
                        stack.push(Step::Str("])"));
                        let item_expected = Some(ty.as_ref());
                        let first = stack.len();
                        for (idx, item) in items.iter().enumerate() {
                            if idx > 0 {
                                stack.push(Step::Str(", "));
                            }
                            stack.push(Step::Constant(item, item_expected));
                        }
                        stack[first..].reverse();
                    }
                    Self::Pair(fst, snd) => {
                        let (exp_fst, exp_snd) = match expected {
                            Some(Type::Pair(ef, es)) => (Some(ef.as_ref()), Some(es.as_ref())),
                            _ => (None, None),
                        };
                        f.write_str("Pair(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Constant(snd, exp_snd));
                        stack.push(Step::Str(", "));
                        stack.push(Step::Constant(fst, exp_fst));
                    }
                    Self::Array(ty, items) => {
                        let elide_ty = matches!(
                            expected,
                            Some(Type::Array(exp))
                                if Arc::ptr_eq(ty, exp)
                                    || type_eq_cache
                                        .get_or_insert_with(TypeEqCache::default)
                                        .eq(ty, exp)
                        );
                        if elide_ty {
                            f.write_str("Array([")?;
                        } else {
                            f.write_str("Array(")?;
                            fmt::Debug::fmt(ty.as_ref(), f)?;
                            f.write_str(", [")?;
                        }
                        stack.push(Step::Str("])"));
                        let item_expected = Some(ty.as_ref());
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Step::Constant(item, item_expected));
                            if idx > 0 {
                                stack.push(Step::Str(", "));
                            }
                        }
                    }
                    Self::Data(data) => {
                        f.write_str("Data(")?;
                        stack.push(Step::Str(")"));
                        stack.push(Step::Data(data));
                    }
                    Self::Bls12_381G1Element(g) => write!(f, "Bls12_381G1Element({g:?})")?,
                    Self::Bls12_381G2Element(g) => write!(f, "Bls12_381G2Element({g:?})")?,
                    Self::Bls12_381MlResult(m) => write!(f, "Bls12_381MlResult({m:?})")?,
                    Self::Value(v) => write!(f, "Value({v:?})")?,
                },
                Step::Data(data) => match data.view() {
                    DataView::I(n) => write!(f, "I({n:?})")?,
                    DataView::B(bs) => write!(f, "B({bs:?})")?,
                    DataView::List(items) => {
                        f.write_str("List([")?;
                        stack.push(Step::Str("])"));
                        push_data_list(&mut stack, items);
                    }
                    DataView::Map(entries) => {
                        f.write_str("Map([")?;
                        stack.push(Step::Str("])"));
                        let first = stack.len();
                        for (idx, (k, v)) in entries.iter().enumerate() {
                            if idx > 0 {
                                stack.push(Step::Str(", "));
                            }
                            stack.push(Step::Str("("));
                            stack.push(Step::Data(k));
                            stack.push(Step::Str(", "));
                            stack.push(Step::Data(v));
                            stack.push(Step::Str(")"));
                        }
                        stack[first..].reverse();
                    }
                    DataView::Constr(tag, fields) => {
                        write!(f, "Constr({tag:?}, [")?;
                        stack.push(Step::Str("])"));
                        push_data_list(&mut stack, fields);
                    }
                },
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Constant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_with_expected(f, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_pair_dag(height: usize, leaf: Type) -> Arc<Type> {
        let mut cur = Arc::new(leaf);
        for _ in 0..height {
            cur = Arc::new(Type::Pair(Arc::clone(&cur), Arc::clone(&cur)));
        }
        cur
    }

    #[test]
    fn type_eq_cache_memoizes_list_array_and_pair_entries() {
        let list_a = Type::List(Arc::new(Type::List(Arc::new(Type::Integer))));
        let list_b = Type::List(Arc::new(Type::List(Arc::new(Type::Integer))));
        let arr_a = Type::Array(Arc::new(Type::Array(Arc::new(Type::Bool))));
        let arr_b = Type::Array(Arc::new(Type::Array(Arc::new(Type::Bool))));
        let pair_a = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));
        let pair_b = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));

        let mut cache = TypeEqCache::default();

        assert!(cache.eq(&list_a, &list_b));
        assert_eq!(cache.seen.len(), 2);
        assert!(
            cache
                .seen
                .contains(&(&list_a as *const Type, &list_b as *const Type))
        );
        assert!(cache.eq(&list_a, &list_b));
        assert_eq!(cache.seen.len(), 2);

        assert!(cache.eq(&arr_a, &arr_b));
        assert_eq!(cache.seen.len(), 4);
        assert!(
            cache
                .seen
                .contains(&(&arr_a as *const Type, &arr_b as *const Type))
        );
        assert!(cache.eq(&arr_a, &arr_b));
        assert_eq!(cache.seen.len(), 4);

        assert!(cache.eq(&pair_a, &pair_b));
        assert_eq!(cache.seen.len(), 5);
        assert!(
            cache
                .seen
                .contains(&(&pair_a as *const Type, &pair_b as *const Type))
        );
        assert!(cache.eq(&pair_a, &pair_b));
        assert_eq!(cache.seen.len(), 5);

        assert!(cache.pending.is_empty());
        assert!(cache.added.is_empty());
    }

    #[test]
    fn type_eq_cache_rolls_back_on_mismatch_without_poisoning() {
        let valid_a = Arc::new(Type::List(Arc::new(Type::Integer)));
        let valid_b = Arc::new(Type::List(Arc::new(Type::Integer)));

        let mut cache = TypeEqCache::default();
        assert!(cache.eq(&valid_a, &valid_b));
        assert_eq!(cache.seen.len(), 1);

        // Compound mismatch whose first child matches (inserting intermediate pairs
        // into `seen`) before the second child fails.
        let mismatch_l = Type::Pair(
            Arc::new(Type::Pair(
                Arc::new(Type::List(Arc::new(Type::Integer))),
                Arc::new(Type::Array(Arc::new(Type::Bool))),
            )),
            Arc::new(Type::Unit),
        );
        let mismatch_r = Type::Pair(
            Arc::new(Type::Pair(
                Arc::new(Type::List(Arc::new(Type::Integer))),
                Arc::new(Type::Array(Arc::new(Type::Bool))),
            )),
            Arc::new(Type::Bool),
        );

        assert!(!cache.eq(&mismatch_l, &mismatch_r));
        assert_eq!(cache.seen.len(), 1);
        assert!(cache.seen.contains(&(
            valid_a.as_ref() as *const Type,
            valid_b.as_ref() as *const Type
        )));
        assert!(
            !cache
                .seen
                .contains(&(&mismatch_l as *const Type, &mismatch_r as *const Type))
        );
        assert!(cache.pending.is_empty());
        assert!(cache.added.is_empty());
        assert!(!cache.eq(&mismatch_l, &mismatch_r));
        assert_eq!(cache.seen.len(), 1);

        // A failing comparison that traverses an already-cached equal pair preserves
        // that pre-existing entry while rolling back only the newly added pairs.
        let shared_mismatch_l = Type::Pair(Arc::clone(&valid_a), Arc::new(Type::Unit));
        let shared_mismatch_r = Type::Pair(Arc::clone(&valid_b), Arc::new(Type::Bool));
        assert!(!cache.eq(&shared_mismatch_l, &shared_mismatch_r));
        assert_eq!(cache.seen.len(), 1);
        assert!(cache.seen.contains(&(
            valid_a.as_ref() as *const Type,
            valid_b.as_ref() as *const Type
        )));
        assert!(!cache.eq(&shared_mismatch_l, &shared_mismatch_r));
        assert_eq!(cache.seen.len(), 1);

        // First-child Pair mismatch leaves the second child queued in `pending`;
        // rollback must clear `pending` so subsequent cache reuse succeeds.
        let fst_mismatch_l = Type::Pair(Arc::new(Type::Unit), Arc::new(Type::String));
        let fst_mismatch_r = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));
        assert!(!cache.eq(&fst_mismatch_l, &fst_mismatch_r));
        assert!(cache.pending.is_empty());
        assert!(cache.added.is_empty());
        assert_eq!(cache.seen.len(), 1);
        assert!(cache.eq(&valid_a, &valid_b));
        let fresh_match_l = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));
        let fresh_match_r = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));
        assert!(cache.eq(&fresh_match_l, &fresh_match_r));
        assert!(cache.pending.is_empty());
        assert!(cache.added.is_empty());
        assert_eq!(cache.seen.len(), 2);
    }

    #[test]
    fn height_40_pair_dag_eq_and_debug_elision_use_type_eq_cache() {
        struct DebugWithExpected<'a>(&'a Constant, Option<&'a Type>);

        impl fmt::Debug for DebugWithExpected<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt_with_expected(f, self.1)
            }
        }

        let dag_a = build_pair_dag(40, Type::Integer);
        let dag_b = build_pair_dag(40, Type::Integer);
        let dag_diff = build_pair_dag(40, Type::Bool);

        let mut cache = TypeEqCache::default();
        assert!(cache.eq(&dag_a, &dag_b));
        assert_eq!(cache.seen.len(), 40);
        assert!(!cache.eq(&dag_a, &dag_diff));
        assert!(cache.pending.is_empty());
        assert!(cache.added.is_empty());
        assert_eq!(cache.seen.len(), 40);
        assert!(cache.eq(&dag_a, &dag_b));
        assert_eq!(cache.seen.len(), 40);

        let list_a = Constant::List(Arc::clone(&dag_a), Vec::new().into());
        let list_b = Constant::List(Arc::clone(&dag_b), Vec::new().into());
        let list_diff = Constant::List(Arc::clone(&dag_diff), Vec::new().into());
        assert_eq!(list_a, list_b);
        assert_ne!(list_a, list_diff);

        let arr_a = Constant::Array(Arc::clone(&dag_a), crate::uplc::ConstantArray::new());
        let arr_b = Constant::Array(Arc::clone(&dag_b), crate::uplc::ConstantArray::new());
        let arr_diff = Constant::Array(Arc::clone(&dag_diff), crate::uplc::ConstantArray::new());
        assert_eq!(arr_a, arr_b);
        assert_ne!(arr_a, arr_diff);

        let expected_list_ty = Type::List(Arc::clone(&dag_a));
        assert_eq!(
            format!("{:?}", DebugWithExpected(&list_b, Some(&expected_list_ty))),
            "List([])"
        );
        let expected_arr_ty = Type::Array(Arc::clone(&dag_a));
        assert_eq!(
            format!("{:?}", DebugWithExpected(&arr_b, Some(&expected_arr_ty))),
            "Array([])"
        );
    }

    #[test]
    fn shared_constant_pair_dag_clones_compares_and_drops_safely() {
        fn build_const_dag(height: usize, leaf: Constant) -> Arc<Constant> {
            let mut cur = Arc::new(leaf);
            for _ in 0..height {
                cur = Arc::new(Constant::Pair(Arc::clone(&cur), Arc::clone(&cur)));
            }
            cur
        }

        let dag_a = build_const_dag(40, Constant::Unit);
        let dag_b = build_const_dag(40, Constant::Unit);
        let dag_diff = build_const_dag(40, Constant::Bool(false));

        let root_a = Constant::Pair(Arc::clone(&dag_a), Arc::clone(&dag_a));
        let root_a_clone = root_a.clone();
        match (&root_a, &root_a_clone) {
            (Constant::Pair(fa, sa), Constant::Pair(fb, sb)) => {
                assert!(Arc::ptr_eq(fa, fb));
                assert!(Arc::ptr_eq(sa, sb));
            }
            _ => unreachable!(),
        }

        assert_eq!(root_a, root_a_clone);
        assert_eq!(dag_a, dag_b);
        assert_ne!(dag_a, dag_diff);

        // Dropping one copy keeps shared halves alive; dropping the last copy
        // unwraps and frees the DAG without exponential traversal or recursion.
        let strong_before = Arc::strong_count(&dag_a);
        drop(root_a_clone);
        assert_eq!(Arc::strong_count(&dag_a), strong_before - 2);
        drop(root_a);
        assert_eq!(Arc::strong_count(&dag_a), 1);
    }

    #[test]
    fn pair_eq_compares_a_shared_half_with_each_of_its_partners() {
        let int = |n: u8| Arc::new(Constant::Integer(n.into()));

        // Halves are visited second first, so the matching half comes first and
        // must not settle the comparison of the other one.
        let one = int(1);
        let shared = Constant::Pair(Arc::clone(&one), one);
        let distinct = Constant::Pair(int(2), int(1));
        assert_ne!(shared, distinct);
        assert_ne!(distinct, shared);
        assert_eq!(shared, Constant::Pair(int(1), int(1)));
    }
}
