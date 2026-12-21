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
        self.clone().into_cons(value)
    }

    /// Extends this environment by consuming it, avoiding a root refcount increment.
    pub(super) fn into_cons(self, value: CekValue) -> Self {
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
            next: self,
        })))
    }

    /// Identifies this environment's bindings, or `0` for the empty environment.
    pub(super) fn id(&self) -> usize {
        self.0.as_ref().map_or(0, |node| Arc::as_ptr(node) as usize)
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
    Values(Vec<CekValue>),
    Node(Arc<EnvNode>),
    Tree(Arc<EnvTree>),
}

/// Queues what `node` holds if this was its last reference.
fn release_node(node: Arc<EnvNode>, work: &mut Vec<DropWork>) {
    if let Some(EnvNode { tree, mut next, .. }) = Arc::into_inner(node) {
        if let Some(next_node) = next.0.take() {
            work.push(DropWork::Node(next_node));
        }
        work.push(DropWork::Tree(tree));
    }
}

/// Moves what only `value` holds into `work`, leaving it trivial to drop.
fn detach_value(value: &mut CekValue, work: &mut Vec<DropWork>) {
    match value {
        CekValue::Constant(_) => {}
        CekValue::Delay { env, .. } | CekValue::Lambda { env, .. } => {
            if let Some(node) = env.0.take() {
                release_node(node, work);
            }
        }
        CekValue::Constr { fields: values, .. } | CekValue::Builtin { args: values, .. } => {
            if let Some(values) = values.take_unshared() {
                work.push(DropWork::Values(values));
            }
        }
    }
}

fn drain_work(mut work: Vec<DropWork>) {
    while let Some(item) = work.pop() {
        match item {
            DropWork::Values(mut values) => {
                for value in &mut values {
                    detach_value(value, &mut work);
                }
            }
            DropWork::Node(node) => release_node(node, &mut work),
            DropWork::Tree(tree) => {
                if let Some(EnvTree {
                    mut value,
                    children,
                }) = Arc::into_inner(tree)
                {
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
        let mut cur = self.0.take();
        while let Some(node) = cur {
            let Some(EnvNode { tree, mut next, .. }) = Arc::into_inner(node) else {
                return;
            };
            let next_node = next.0.take();
            match Arc::into_inner(tree) {
                None => cur = next_node,
                Some(EnvTree {
                    value,
                    children: None,
                }) if matches!(value, CekValue::Constant(_)) => {
                    drop(value);
                    cur = next_node;
                }
                Some(EnvTree {
                    mut value,
                    children,
                }) => {
                    let mut work = Vec::new();
                    if let Some(nn) = next_node {
                        work.push(DropWork::Node(nn));
                    }
                    detach_value(&mut value, &mut work);
                    if let Some((left, right)) = children {
                        work.push(DropWork::Tree(right));
                        work.push(DropWork::Tree(left));
                    }
                    drain_work(work);
                    return;
                }
            }
        }
    }
}

impl Drop for CekValue {
    fn drop(&mut self) {
        if matches!(self, CekValue::Constant(_)) {
            return;
        }
        let mut work = Vec::new();
        detach_value(self, &mut work);
        if !work.is_empty() {
            drain_work(work);
        }
    }
}
