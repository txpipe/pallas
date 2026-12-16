//! Persistent skew-binary random-access environment for the CEK machine,
//! with stack-safe iterative dropping for deeply nested closures and values.

use std::sync::Arc;

use super::CekValue;

/// Complete binary tree node inside a skew-binary random-access [`Env`].
struct EnvTree {
    value: CekValue,
    children: Option<(Arc<EnvTree>, Arc<EnvTree>)>,
}

/// Spine node of a skew-binary random-access [`Env`].
struct EnvNode {
    size: usize,
    tree: Arc<EnvTree>,
    next: Env,
}

/// Persistent de Bruijn environment supporting `O(1)` extension, `O(1)` cloning,
/// and `O(log n)` 1-based lookup (`O(1)` for index `1`).
#[derive(Clone, Default)]
pub struct Env(Option<Arc<EnvNode>>);

impl Env {
    /// Creates an empty environment.
    pub const fn empty() -> Self {
        Self(None)
    }

    /// Returns `true` if this environment has no bindings.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// Extends this environment with a new innermost binding (de Bruijn index `1`).
    pub fn cons(&self, value: CekValue) -> Self {
        if let Some(first) = &self.0
            && let Some(second) = &first.next.0
            && first.size == second.size
        {
            let size = 1 + first.size + second.size;
            let tree = Arc::new(EnvTree {
                value,
                children: Some((Arc::clone(&first.tree), Arc::clone(&second.tree))),
            });
            return Self(Some(Arc::new(EnvNode {
                size,
                tree,
                next: second.next.clone(),
            })));
        }

        Self(Some(Arc::new(EnvNode {
            size: 1,
            tree: Arc::new(EnvTree {
                value,
                children: None,
            }),
            next: self.clone(),
        })))
    }

    /// Looks up a 1-based de Bruijn index in this environment.
    pub fn get(&self, index: usize) -> Option<&CekValue> {
        let mut offset = index.checked_sub(1)?;
        let mut current = self.0.as_deref();
        while let Some(node) = current {
            if offset < node.size {
                return lookup_tree(&node.tree, node.size, offset);
            }
            offset -= node.size;
            current = node.next.0.as_deref();
        }
        None
    }
}

fn lookup_tree(mut tree: &EnvTree, mut size: usize, mut offset: usize) -> Option<&CekValue> {
    loop {
        if offset == 0 {
            return Some(&tree.value);
        }
        let (left, right) = tree.children.as_ref()?;
        let half = size / 2;
        if offset <= half {
            tree = left;
            offset -= 1;
        } else {
            tree = right;
            offset -= 1 + half;
        }
        size = half;
    }
}

enum DropWork {
    Value(CekValue),
    Node(Arc<EnvNode>),
    Tree(Arc<EnvTree>),
}

fn detach_value(value: &mut CekValue, work: &mut Vec<DropWork>) {
    match value {
        CekValue::Constant(_) => {}
        CekValue::Delay { env, .. } | CekValue::Lambda { env, .. } => {
            if let Some(node) = env.0.take() {
                work.push(DropWork::Node(node));
            }
        }
        CekValue::Constr { fields, .. } => {
            if !fields.is_empty() {
                work.extend(std::mem::take(fields).into_iter().map(DropWork::Value));
            }
        }
        CekValue::Builtin { args, .. } => {
            if !args.is_empty() {
                work.extend(std::mem::take(args).into_iter().map(DropWork::Value));
            }
        }
    }
}

fn drain_work(mut work: Vec<DropWork>) {
    while let Some(item) = work.pop() {
        match item {
            DropWork::Value(mut value) => detach_value(&mut value, &mut work),
            DropWork::Node(arc) => {
                if let Ok(node) = Arc::try_unwrap(arc) {
                    let EnvNode { tree, mut next, .. } = node;
                    if let Some(next_node) = next.0.take() {
                        work.push(DropWork::Node(next_node));
                    }
                    work.push(DropWork::Tree(tree));
                }
            }
            DropWork::Tree(arc) => {
                if let Ok(tree) = Arc::try_unwrap(arc) {
                    let EnvTree {
                        mut value,
                        children,
                    } = tree;
                    detach_value(&mut value, &mut work);
                    if let Some((left, right)) = children {
                        work.push(DropWork::Tree(right));
                        work.push(DropWork::Tree(left));
                    }
                }
            }
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(node) = self.0.take() {
            drain_work(vec![DropWork::Node(node)]);
        }
    }
}

impl Drop for CekValue {
    fn drop(&mut self) {
        match self {
            Self::Constant(_) => return,
            Self::Delay { env, .. } | Self::Lambda { env, .. } if env.is_empty() => return,
            Self::Constr { fields, .. } if fields.is_empty() => return,
            Self::Builtin { args, .. } if args.is_empty() => return,
            _ => {}
        }
        let mut work = Vec::new();
        detach_value(self, &mut work);
        drain_work(work);
    }
}
