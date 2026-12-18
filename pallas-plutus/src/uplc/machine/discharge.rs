//! Iterative discharging (unloading) of [`CekValue`] back into a UPLC [`Term`].
//!
//! Matches `dischargeCekValue` in `UntypedPlutusCore.Evaluation.Machine.Cek.Internal`
//! and Figure `fig:discharge-cek-val` of `untyped-cek-machine.tex` without native-stack
//! recursion. A value the machine shares is discharged once, and its term is shared by
//! every place that refers to it.

use std::collections::HashMap;
use std::sync::Arc;

use crate::uplc::{DefaultFunction, Term};

use super::{CekValue, Env};

/// Identity of a shared value: its kind, the storage it shares, and what tells apart
/// values over the same storage.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shared {
    Delay { body: usize, env: usize },
    Lambda { body: usize, env: usize },
    Constr { fields: usize, tag: u64 },
    Builtin { args: usize, fun: u8, forces: u8 },
}

enum Task<'a> {
    Value(&'a CekValue),
    Term {
        term: &'a Arc<Term>,
        env: &'a Env,
        shift: usize,
    },
    BuildDelay,
    BuildLambda,
    BuildForce,
    BuildApply,
    BuildConstr {
        tag: u64,
        field_count: usize,
    },
    BuildCase {
        branch_count: usize,
    },
    BuildBuiltin {
        fun: DefaultFunction,
        forces: u8,
        arg_count: usize,
    },
    /// Records the term just built as the discharge of a shared value.
    Remember(Shared),
}

fn builtin_term(fun: DefaultFunction, forces: u8, args: Vec<Arc<Term>>) -> Arc<Term> {
    let mut acc = Arc::new(Term::Builtin(fun));
    for _ in 0..forces {
        acc = Arc::new(Term::Force(acc));
    }
    for argument in args {
        acc = Arc::new(Term::Apply {
            function: acc,
            argument,
        });
    }
    acc
}

impl CekValue {
    /// Builds the term this value stands for, substituting what its closures captured
    /// (`dischargeCekValue`).
    ///
    /// Evaluation is not charged for this term, which can be far larger than the budget
    /// spent: each closure over captured variables gets its own copy of its body. Terms
    /// built from one shared value are the same `Arc`, so walking the result as a tree
    /// (`==`, `Debug`) can take exponentially longer than building it.
    pub fn discharge(&self) -> Term {
        discharge(self)
    }
}

#[cfg(test)]
thread_local! {
    /// Number of discharges this thread has started.
    pub(super) static DISCHARGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn discharge(value: &CekValue) -> Term {
    #[cfg(test)]
    DISCHARGES.set(DISCHARGES.get() + 1);

    if let CekValue::Constant(constant) = value {
        return Term::Constant(Arc::clone(constant));
    }

    // Every key refers to storage `value` keeps alive for the whole call.
    let mut done: HashMap<Shared, Arc<Term>> = HashMap::new();
    let mut work = vec![Task::Value(value)];
    let mut results: Vec<Arc<Term>> = Vec::new();

    while let Some(task) = work.pop() {
        match task {
            Task::Value(value) => {
                let (shared, pending) = match value {
                    CekValue::Constant(constant) => {
                        results.push(Arc::new(Term::Constant(Arc::clone(constant))));
                        continue;
                    }
                    CekValue::Delay { body, env } if env.is_empty() => {
                        results.push(Arc::new(Term::Delay(Arc::clone(body))));
                        continue;
                    }
                    CekValue::Lambda { body, env } if env.is_empty() => {
                        results.push(Arc::new(Term::Lambda(Arc::clone(body))));
                        continue;
                    }
                    CekValue::Constr { tag, fields } if fields.is_empty() => {
                        results.push(Arc::new(Term::Constr {
                            tag: *tag,
                            fields: Vec::new(),
                        }));
                        continue;
                    }
                    CekValue::Builtin { fun, forces, args } if args.is_empty() => {
                        results.push(builtin_term(*fun, *forces, Vec::new()));
                        continue;
                    }
                    CekValue::Delay { body, env } => (
                        Shared::Delay {
                            body: Arc::as_ptr(body) as usize,
                            env: env.id(),
                        },
                        [
                            Task::BuildDelay,
                            Task::Term {
                                term: body,
                                env,
                                shift: 0,
                            },
                        ],
                    ),
                    CekValue::Lambda { body, env } => (
                        Shared::Lambda {
                            body: Arc::as_ptr(body) as usize,
                            env: env.id(),
                        },
                        [
                            Task::BuildLambda,
                            Task::Term {
                                term: body,
                                env,
                                shift: 1,
                            },
                        ],
                    ),
                    CekValue::Constr { tag, fields } => {
                        let shared = Shared::Constr {
                            fields: fields.storage_id(),
                            tag: *tag,
                        };
                        if let Some(term) = done.get(&shared) {
                            results.push(Arc::clone(term));
                            continue;
                        }
                        work.push(Task::Remember(shared));
                        work.push(Task::BuildConstr {
                            tag: *tag,
                            field_count: fields.len(),
                        });
                        work.extend(fields.iter().rev().map(Task::Value));
                        continue;
                    }
                    CekValue::Builtin { fun, forces, args } => {
                        let shared = Shared::Builtin {
                            args: args.storage_id(),
                            fun: fun.tag(),
                            forces: *forces,
                        };
                        if let Some(term) = done.get(&shared) {
                            results.push(Arc::clone(term));
                            continue;
                        }
                        work.push(Task::Remember(shared));
                        work.push(Task::BuildBuiltin {
                            fun: *fun,
                            forces: *forces,
                            arg_count: args.len(),
                        });
                        work.extend(args.iter().rev().map(Task::Value));
                        continue;
                    }
                };
                if let Some(term) = done.get(&shared) {
                    results.push(Arc::clone(term));
                } else {
                    work.push(Task::Remember(shared));
                    work.extend(pending);
                }
            }
            Task::Remember(shared) => {
                let term = results.last().expect("discharge stack underflow");
                done.insert(shared, Arc::clone(term));
            }
            Task::Term { term, env, shift } => match &**term {
                Term::Var(index) => match index.checked_sub(shift).and_then(|free| env.get(free)) {
                    Some(bound) => work.push(Task::Value(bound)),
                    None => results.push(Arc::clone(term)),
                },
                Term::Constant(_) | Term::Builtin(_) | Term::Error => {
                    results.push(Arc::clone(term));
                }
                Term::Delay(inner) => {
                    work.push(Task::BuildDelay);
                    work.push(Task::Term {
                        term: inner,
                        env,
                        shift,
                    });
                }
                Term::Lambda(inner) => {
                    work.push(Task::BuildLambda);
                    work.push(Task::Term {
                        term: inner,
                        env,
                        shift: shift.saturating_add(1),
                    });
                }
                Term::Force(inner) => {
                    work.push(Task::BuildForce);
                    work.push(Task::Term {
                        term: inner,
                        env,
                        shift,
                    });
                }
                Term::Apply { function, argument } => {
                    work.push(Task::BuildApply);
                    work.push(Task::Term {
                        term: argument,
                        env,
                        shift,
                    });
                    work.push(Task::Term {
                        term: function,
                        env,
                        shift,
                    });
                }
                Term::Constr { tag, fields } => {
                    if fields.is_empty() {
                        results.push(Arc::clone(term));
                    } else {
                        work.push(Task::BuildConstr {
                            tag: *tag,
                            field_count: fields.len(),
                        });
                        work.extend(fields.iter().rev().map(|term| Task::Term {
                            term,
                            env,
                            shift,
                        }));
                    }
                }
                Term::Case {
                    scrutinee,
                    branches,
                } => {
                    work.push(Task::BuildCase {
                        branch_count: branches.len(),
                    });
                    work.extend(
                        branches
                            .iter()
                            .rev()
                            .map(|term| Task::Term { term, env, shift }),
                    );
                    work.push(Task::Term {
                        term: scrutinee,
                        env,
                        shift,
                    });
                }
            },
            Task::BuildDelay => {
                let inner = results.pop().expect("discharge stack underflow");
                results.push(Arc::new(Term::Delay(inner)));
            }
            Task::BuildLambda => {
                let inner = results.pop().expect("discharge stack underflow");
                results.push(Arc::new(Term::Lambda(inner)));
            }
            Task::BuildForce => {
                let inner = results.pop().expect("discharge stack underflow");
                results.push(Arc::new(Term::Force(inner)));
            }
            Task::BuildApply => {
                let argument = results.pop().expect("discharge stack underflow");
                let function = results.pop().expect("discharge stack underflow");
                results.push(Arc::new(Term::Apply { function, argument }));
            }
            Task::BuildConstr { tag, field_count } => {
                let split_at = results.len() - field_count;
                let fields = results.split_off(split_at);
                results.push(Arc::new(Term::Constr { tag, fields }));
            }
            Task::BuildCase { branch_count } => {
                let split_at = results.len() - branch_count;
                let branches = results.split_off(split_at);
                let scrutinee = results.pop().expect("discharge stack underflow");
                results.push(Arc::new(Term::Case {
                    scrutinee,
                    branches,
                }));
            }
            Task::BuildBuiltin {
                fun,
                forces,
                arg_count,
            } => {
                let split_at = results.len() - arg_count;
                let args = results.split_off(split_at);
                results.push(builtin_term(fun, forces, args));
            }
        }
    }

    debug_assert_eq!(results.len(), 1);
    drop(done);
    let root = results.pop().expect("discharge produces one root term");
    Arc::try_unwrap(root).unwrap_or_else(|arc| (*arc).clone())
}
