//! Immutable array of constants with shared element storage.
//!
//! Models the strict vectors behind `DefaultUniArray` (CIP-138) so cloning,
//! indexing, and converting between lists and arrays share element payloads in
//! constant time per reference.

use std::fmt;
use std::iter::FusedIterator;
use std::slice;
use std::sync::Arc;

use super::Constant;

/// Elements of an `array` constant: an immutable, reference-counted slice of
/// shared [`Arc<Constant>`] elements.
///
/// Cloning is constant-time and copies no elements. Empty arrays do not
/// allocate.
#[derive(Clone, Default)]
pub struct ConstantArray(Option<Arc<Vec<Arc<Constant>>>>);

impl ConstantArray {
    /// Creates an empty array.
    pub const fn new() -> Self {
        Self(None)
    }

    /// Returns the number of elements.
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |items| items.len())
    }

    /// Returns `true` if the array has no elements.
    pub fn is_empty(&self) -> bool {
        self.0.as_deref().is_none_or(Vec::is_empty)
    }

    /// Returns the element at `index`, or `None` if out of bounds.
    pub fn get(&self, index: usize) -> Option<&Arc<Constant>> {
        self.0.as_deref().and_then(|items| items.get(index))
    }

    /// Returns the backing slice of shared element references.
    pub fn as_slice(&self) -> &[Arc<Constant>] {
        match &self.0 {
            Some(items) => items.as_slice(),
            None => &[],
        }
    }

    /// Returns an iterator over the elements, first to last.
    pub fn iter(&self) -> ConstantArrayIter<'_> {
        ConstantArrayIter {
            inner: self.as_slice().iter(),
        }
    }

    /// Returns an iterator over the shared [`Arc<Constant>`] elements.
    pub fn iter_arcs(&self) -> slice::Iter<'_, Arc<Constant>> {
        self.as_slice().iter()
    }

    /// Returns `true` if both arrays point to the same backing storage (or are both empty).
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Empties the array, moving elements whose backing storage no other array
    /// shares into `pending` so the caller can drop them without recursion.
    pub(crate) fn detach_into(&mut self, pending: &mut Vec<Arc<Constant>>) {
        if let Some(items) = self.0.take().and_then(Arc::into_inner) {
            pending.extend(items);
        }
    }
}

impl Drop for ConstantArray {
    fn drop(&mut self) {
        if self.0.is_none() {
            return;
        }
        let mut pending = Vec::new();
        self.detach_into(&mut pending);
        super::traits::drop_constants(pending);
    }
}

impl FromIterator<Arc<Constant>> for ConstantArray {
    fn from_iter<I: IntoIterator<Item = Arc<Constant>>>(iter: I) -> Self {
        let items: Vec<Arc<Constant>> = iter.into_iter().collect();
        Self::from(items)
    }
}

impl FromIterator<Constant> for ConstantArray {
    fn from_iter<I: IntoIterator<Item = Constant>>(iter: I) -> Self {
        iter.into_iter().map(Arc::new).collect()
    }
}

impl From<Vec<Arc<Constant>>> for ConstantArray {
    fn from(items: Vec<Arc<Constant>>) -> Self {
        if items.is_empty() {
            Self(None)
        } else {
            Self(Some(Arc::new(items)))
        }
    }
}

impl From<Vec<Constant>> for ConstantArray {
    fn from(items: Vec<Constant>) -> Self {
        items.into_iter().collect()
    }
}

impl PartialEq for ConstantArray {
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        let (left, right) = (self.as_slice(), other.as_slice());
        if left.len() != right.len() {
            return false;
        }
        left.iter()
            .zip(right.iter())
            .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }
}

impl Eq for ConstantArray {}

impl fmt::Debug for ConstantArray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a> IntoIterator for &'a ConstantArray {
    type Item = &'a Constant;
    type IntoIter = ConstantArrayIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Iterator over the elements of a [`ConstantArray`], first to last.
#[derive(Clone)]
pub struct ConstantArrayIter<'a> {
    inner: slice::Iter<'a, Arc<Constant>>,
}

impl<'a> Iterator for ConstantArrayIter<'a> {
    type Item = &'a Constant;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(Arc::as_ref)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl DoubleEndedIterator for ConstantArrayIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.next_back().map(Arc::as_ref)
    }
}

impl ExactSizeIterator for ConstantArrayIter<'_> {}

impl FusedIterator for ConstantArrayIter<'_> {}

#[cfg(test)]
mod tests {
    use dashu_int::IBig;

    use super::*;
    use crate::uplc::Type;

    fn int(n: i64) -> Constant {
        Constant::Integer(IBig::from(n))
    }

    fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .expect("spawn 2 MiB test thread")
            .join()
            .expect("2 MiB stack test panicked");
    }

    #[test]
    fn clone_and_indexing_share_elements_without_copying() {
        let empty = ConstantArray::new();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert!(empty.get(0).is_none());
        assert_eq!(empty, ConstantArray::default());
        assert_eq!(empty, ConstantArray::from(Vec::<Constant>::new()));
        assert_eq!(format!("{empty:?}"), "[]");

        let e1 = Arc::new(int(10));
        let e2 = Arc::new(int(20));
        let arr: ConstantArray = vec![Arc::clone(&e1), Arc::clone(&e2)].into();
        let copy = arr.clone();

        assert_eq!(arr.len(), 2);
        assert!(arr.ptr_eq(&copy));
        assert!(Arc::ptr_eq(arr.get(0).unwrap(), &e1));
        assert!(Arc::ptr_eq(arr.get(1).unwrap(), &e2));
        assert_eq!(arr.get(2), None);
        assert_eq!(arr, ConstantArray::from(vec![int(10), int(20)]));
        assert_ne!(arr, ConstantArray::from(vec![int(10), int(21)]));
        assert_ne!(arr, ConstantArray::from(vec![int(10)]));
        assert_eq!(format!("{arr:?}"), "[Integer(10), Integer(20)]");
        assert_eq!(
            arr.iter().rev().collect::<Vec<_>>(),
            vec![&int(20), &int(10)]
        );
    }

    #[test]
    fn deeply_nested_arrays_drop_on_a_small_stack() {
        run_on_2mib_stack(|| {
            let mut ty = Arc::new(Type::Unit);
            let mut nested = Constant::Unit;
            for _ in 0..100_000 {
                nested = Constant::Array(Arc::clone(&ty), vec![nested].into());
                ty = Arc::new(Type::Array(ty));
            }
            let copy = nested.clone();
            assert!(copy == nested);
            drop(nested);
            drop(copy);
        });
    }
}
