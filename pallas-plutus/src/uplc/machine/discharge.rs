//! Iterative discharging (unloading) of [`CekValue`] back into a UPLC [`Term`].
//!
//! Matches `dischargeCekValue` in `UntypedPlutusCore.Evaluation.Machine.Cek.Internal`
//! and Figure `fig:discharge-cek-val` of `untyped-cek-machine.tex` without native-stack
//! recursion.

use std::sync::Arc;

use crate::uplc::{DefaultFunction, Term};

use super::{CekValue, Env};

enum Task {
    Value(CekValue),
    Term {
        term: Arc<Term>,
        env: Env,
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
}

/// Converts a final [`CekValue`] back into a UPLC [`Term`] by substituting
/// captured environments iteratively.
pub(crate) fn discharge(value: CekValue) -> Term {
    if let CekValue::Constant(constant) = &value {
        return Term::Constant(Arc::clone(constant));
    }

    let mut work = vec![Task::Value(value)];
    let mut results: Vec<Arc<Term>> = Vec::new();

    while let Some(task) = work.pop() {
        match task {
            Task::Value(mut val) => match &mut val {
                CekValue::Constant(constant) => {
                    results.push(Arc::new(Term::Constant(Arc::clone(constant))));
                }
                CekValue::Delay { body, env } => {
                    let body = Arc::clone(body);
                    let env = std::mem::take(env);
                    if env.is_empty() {
                        results.push(Arc::new(Term::Delay(body)));
                    } else {
                        work.push(Task::BuildDelay);
                        work.push(Task::Term {
                            term: body,
                            env,
                            shift: 0,
                        });
                    }
                }
                CekValue::Lambda { body, env } => {
                    let body = Arc::clone(body);
                    let env = std::mem::take(env);
                    if env.is_empty() {
                        results.push(Arc::new(Term::Lambda(body)));
                    } else {
                        work.push(Task::BuildLambda);
                        work.push(Task::Term {
                            term: body,
                            env,
                            shift: 1,
                        });
                    }
                }
                CekValue::Constr { tag, fields } => {
                    let tag = *tag;
                    let fields = std::mem::take(fields);
                    if fields.is_empty() {
                        results.push(Arc::new(Term::Constr {
                            tag,
                            fields: Vec::new(),
                        }));
                    } else {
                        work.push(Task::BuildConstr {
                            tag,
                            field_count: fields.len(),
                        });
                        for field in fields.into_iter().rev() {
                            work.push(Task::Value(field));
                        }
                    }
                }
                CekValue::Builtin { fun, forces, args } => {
                    let fun = *fun;
                    let forces = *forces;
                    let args = std::mem::take(args);
                    work.push(Task::BuildBuiltin {
                        fun,
                        forces,
                        arg_count: args.len(),
                    });
                    for arg in args.into_iter().rev() {
                        work.push(Task::Value(arg));
                    }
                }
            },
            Task::Term { term, env, shift } => {
                if env.is_empty() {
                    results.push(term);
                    continue;
                }
                match &*term {
                    Term::Var(index) => {
                        if *index <= shift {
                            results.push(term);
                        } else if let Some(bound) = env.get(*index - shift) {
                            work.push(Task::Value(bound.clone()));
                        } else {
                            results.push(term);
                        }
                    }
                    Term::Constant(_) | Term::Builtin(_) | Term::Error => {
                        results.push(term);
                    }
                    Term::Delay(inner) => {
                        work.push(Task::BuildDelay);
                        work.push(Task::Term {
                            term: Arc::clone(inner),
                            env,
                            shift,
                        });
                    }
                    Term::Lambda(inner) => {
                        work.push(Task::BuildLambda);
                        work.push(Task::Term {
                            term: Arc::clone(inner),
                            env,
                            shift: shift.saturating_add(1),
                        });
                    }
                    Term::Force(inner) => {
                        work.push(Task::BuildForce);
                        work.push(Task::Term {
                            term: Arc::clone(inner),
                            env,
                            shift,
                        });
                    }
                    Term::Apply { function, argument } => {
                        work.push(Task::BuildApply);
                        work.push(Task::Term {
                            term: Arc::clone(argument),
                            env: env.clone(),
                            shift,
                        });
                        work.push(Task::Term {
                            term: Arc::clone(function),
                            env,
                            shift,
                        });
                    }
                    Term::Constr { tag, fields } => {
                        if fields.is_empty() {
                            results.push(term);
                        } else {
                            work.push(Task::BuildConstr {
                                tag: *tag,
                                field_count: fields.len(),
                            });
                            for field in fields.iter().rev() {
                                work.push(Task::Term {
                                    term: Arc::clone(field),
                                    env: env.clone(),
                                    shift,
                                });
                            }
                        }
                    }
                    Term::Case {
                        scrutinee,
                        branches,
                    } => {
                        work.push(Task::BuildCase {
                            branch_count: branches.len(),
                        });
                        for branch in branches.iter().rev() {
                            work.push(Task::Term {
                                term: Arc::clone(branch),
                                env: env.clone(),
                                shift,
                            });
                        }
                        work.push(Task::Term {
                            term: Arc::clone(scrutinee),
                            env,
                            shift,
                        });
                    }
                }
            }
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
                results.push(acc);
            }
        }
    }

    debug_assert_eq!(results.len(), 1);
    let root = results.pop().expect("discharge produces one root term");
    Arc::try_unwrap(root).unwrap_or_else(|arc| (*arc).clone())
}
