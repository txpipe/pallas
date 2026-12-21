//! Immutable list of constants with shared tails.
//!
//! Models the linked lists behind `DefaultUniList` in `PlutusCore.Default.Universe`, whose
//! head, tail and cons the list builtins and `case` are costed as constant-time.

use std::fmt;
use std::iter::FusedIterator;
use std::sync::Arc;

use super::Constant;

/// Tracks whether every element of a list belongs to a fast-checked builtin shape.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Mixed,
    Data,
    DataPair,
    Integer,
}

fn constant_kind_and_data_summary(c: &Constant) -> (ListKind, i64, i64) {
    match c {
        Constant::Data(d) => (
            ListKind::Data,
            d.cached_memory_usage(),
            d.cached_node_count(),
        ),
        Constant::Pair(k, v) => match (k.as_ref(), v.as_ref()) {
            (Constant::Data(kd), Constant::Data(vd)) => (
                ListKind::DataPair,
                kd.cached_memory_usage()
                    .saturating_add(vd.cached_memory_usage()),
                kd.cached_node_count()
                    .saturating_add(vd.cached_node_count()),
            ),
            _ => (ListKind::Mixed, 0, 0),
        },
        Constant::Integer(_) => (ListKind::Integer, 0, 0),
        _ => (ListKind::Mixed, 0, 0),
    }
}

/// One cell of a [`ConstantList`].
struct Cell {
    head: Arc<Constant>,
    tail: ConstantList,
    /// Number of elements from this cell to the end of the list.
    len: usize,
    kind: ListKind,
    /// Saturating sum of `Data` memory usage across elements (or pair entries), or `0`.
    data_size: i64,
    /// Saturating sum of `Data` node counts across elements (or pair entries), or `0`.
    data_nodes: i64,
}

/// Elements of a `list` constant: an immutable singly linked list.
///
/// Cloning, prepending an element and taking the tail are constant-time and copy no
/// element: lists built from one another share their common tail.
#[derive(Clone, Default)]
pub struct ConstantList(Option<Arc<Cell>>);

impl ConstantList {
    /// Creates an empty list.
    pub const fn new() -> Self {
        Self(None)
    }

    /// Returns the number of elements.
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |cell| cell.len)
    }

    /// Returns `true` if the list has no elements.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// Returns the list made of `head` followed by this list, which it shares.
    pub fn cons(&self, head: Arc<Constant>) -> Self {
        self.clone().into_cons(head)
    }

    /// Prepends `head` to this list, moving `self` into the tail without an extra clone.
    pub(crate) fn into_cons(self, head: Arc<Constant>) -> Self {
        let (head_kind, head_size, head_nodes) = constant_kind_and_data_summary(&head);
        let (kind, data_size, data_nodes) = match &self.0 {
            None => (head_kind, head_size, head_nodes),
            Some(cell) if cell.kind == head_kind => (
                head_kind,
                head_size.saturating_add(cell.data_size),
                head_nodes.saturating_add(cell.data_nodes),
            ),
            Some(_) => (ListKind::Mixed, 0, 0),
        };
        let len = self.len().saturating_add(1);
        Self(Some(Arc::new(Cell {
            head,
            tail: self,
            len,
            kind,
            data_size,
            data_nodes,
        })))
    }

    /// Builds a list from elements already yielded in reverse (tail-to-head) order.
    pub(crate) fn from_rev_iter(iter: impl IntoIterator<Item = Arc<Constant>>) -> Self {
        iter.into_iter()
            .fold(Self::new(), |list, item| list.into_cons(item))
    }

    /// Returns the saturating sum of `Data` memory usage across all elements (or pair entries).
    pub(crate) fn data_size(&self) -> i64 {
        self.0.as_ref().map_or(0, |cell| cell.data_size)
    }

    /// Returns the saturating sum of `Data` node counts across all elements (or pair entries).
    pub(crate) fn data_nodes(&self) -> i64 {
        self.0.as_ref().map_or(0, |cell| cell.data_nodes)
    }

    /// Returns `true` if every element is [`Constant::Data`].
    pub(crate) fn all_data(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|cell| cell.kind == ListKind::Data)
    }

    /// Returns `true` if every element is a pair of [`Constant::Data`] values.
    pub(crate) fn all_data_pairs(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|cell| cell.kind == ListKind::DataPair)
    }

    /// Returns `true` if every element is [`Constant::Integer`].
    pub(crate) fn all_integers(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|cell| cell.kind == ListKind::Integer)
    }

    /// Returns the first element and the rest of the list, or `None` if the list is empty.
    pub fn split_first(&self) -> Option<(&Arc<Constant>, &Self)> {
        self.0.as_deref().map(|cell| (&cell.head, &cell.tail))
    }

    /// Returns the first element, or `None` if the list is empty.
    pub fn first(&self) -> Option<&Arc<Constant>> {
        self.0.as_deref().map(|cell| &cell.head)
    }

    /// Returns an iterator over the elements, first to last.
    pub fn iter(&self) -> ConstantListIter<'_> {
        ConstantListIter { rest: self }
    }

    /// Returns an iterator over the shared [`Arc<Constant>`] elements, first to last.
    pub fn iter_arcs(&self) -> ConstantListArcIter<'_> {
        ConstantListArcIter { rest: self }
    }

    /// Returns `true` if both lists are the same cells, which makes them equal.
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Empties the list, moving the elements of the cells no other list shares into
    /// `pending` so the caller can drop them without recursion.
    pub(crate) fn detach_into(&mut self, pending: &mut Vec<Arc<Constant>>) {
        let mut next = self.0.take();
        while let Some(cell) = next.take().and_then(Arc::into_inner) {
            let Cell { head, mut tail, .. } = cell;
            pending.push(head);
            next = tail.0.take();
        }
    }
}

impl Drop for ConstantList {
    fn drop(&mut self) {
        if self.0.is_none() {
            return;
        }
        let mut pending = Vec::new();
        self.detach_into(&mut pending);
        super::traits::drop_constants(pending);
    }
}

impl FromIterator<Arc<Constant>> for ConstantList {
    fn from_iter<I: IntoIterator<Item = Arc<Constant>>>(iter: I) -> Self {
        let items: Vec<Arc<Constant>> = iter.into_iter().collect();
        Self::from_rev_iter(items.into_iter().rev())
    }
}

impl FromIterator<Constant> for ConstantList {
    fn from_iter<I: IntoIterator<Item = Constant>>(iter: I) -> Self {
        iter.into_iter().map(Arc::new).collect()
    }
}

impl From<Vec<Constant>> for ConstantList {
    fn from(items: Vec<Constant>) -> Self {
        Self::from_rev_iter(items.into_iter().rev().map(Arc::new))
    }
}

impl PartialEq for ConstantList {
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        let (mut left, mut right) = (self, other);
        while let (Some((a, left_tail)), Some((b, right_tail))) =
            (left.split_first(), right.split_first())
        {
            if left.ptr_eq(right) {
                return true;
            }
            if !Arc::ptr_eq(a, b) && a != b {
                return false;
            }
            (left, right) = (left_tail, right_tail);
        }
        true
    }
}

impl Eq for ConstantList {}

impl fmt::Debug for ConstantList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a> IntoIterator for &'a ConstantList {
    type Item = &'a Constant;
    type IntoIter = ConstantListIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Iterator over the elements of a [`ConstantList`], first to last.
#[derive(Clone)]
pub struct ConstantListIter<'a> {
    rest: &'a ConstantList,
}

impl<'a> ConstantListIter<'a> {
    /// Returns the part of the list not yet yielded.
    pub fn as_list(&self) -> &'a ConstantList {
        self.rest
    }
}

impl<'a> Iterator for ConstantListIter<'a> {
    type Item = &'a Constant;

    fn next(&mut self) -> Option<Self::Item> {
        let (head, tail) = self.rest.split_first()?;
        self.rest = tail;
        Some(head)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.rest.len();
        (len, Some(len))
    }
}

impl ExactSizeIterator for ConstantListIter<'_> {}

impl FusedIterator for ConstantListIter<'_> {}

/// Iterator over the shared [`Arc<Constant>`] elements of a [`ConstantList`], first to last.
#[derive(Clone)]
pub struct ConstantListArcIter<'a> {
    rest: &'a ConstantList,
}

impl<'a> ConstantListArcIter<'a> {
    /// Returns the part of the list not yet yielded.
    pub fn as_list(&self) -> &'a ConstantList {
        self.rest
    }
}

impl<'a> Iterator for ConstantListArcIter<'a> {
    type Item = &'a Arc<Constant>;

    fn next(&mut self) -> Option<Self::Item> {
        let (head, tail) = self.rest.split_first()?;
        self.rest = tail;
        Some(head)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.rest.len();
        (len, Some(len))
    }
}

impl ExactSizeIterator for ConstantListArcIter<'_> {}

impl FusedIterator for ConstantListArcIter<'_> {}

#[cfg(test)]
mod tests {
    use dashu_int::IBig;

    use super::*;
    use crate::uplc::Type;

    fn int(n: i64) -> Constant {
        Constant::Integer(IBig::from(n))
    }

    fn ints(values: &[i64]) -> ConstantList {
        values.iter().copied().map(int).collect()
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
    fn collects_in_order_and_reports_length() {
        let empty = ConstantList::new();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert!(empty.split_first().is_none());
        assert!(empty.first().is_none());
        assert_eq!(empty, ConstantList::default());

        let list = ints(&[1, 2, 3]);
        assert!(!list.is_empty());
        assert_eq!(list.len(), 3);
        assert_eq!(list.iter().len(), 3);
        assert_eq!(
            list.iter().cloned().collect::<Vec<_>>(),
            vec![int(1), int(2), int(3)]
        );
        assert_eq!(list, ConstantList::from(vec![int(1), int(2), int(3)]));
        assert_eq!(
            list,
            [1, 2, 3].map(|n| Arc::new(int(n))).into_iter().collect()
        );
        assert_eq!(**list.first().unwrap(), int(1));
        assert_eq!(format!("{list:?}"), "[Integer(1), Integer(2), Integer(3)]");
        assert_eq!(format!("{empty:?}"), "[]");
    }

    #[test]
    fn tail_and_cons_share_cells_without_copying_elements() {
        let list = ints(&[1, 2, 3]);
        let (head, tail) = list.split_first().unwrap();
        assert_eq!(**head, int(1));
        assert_eq!(*tail, ints(&[2, 3]));
        assert_eq!(tail.len(), 2);

        // The tail is the list's own second cell, and consing onto it shares it again.
        let consed = tail.cons(Arc::new(int(9)));
        assert_eq!(consed, ints(&[9, 2, 3]));
        assert!(consed.split_first().unwrap().1.ptr_eq(tail));
        assert!(Arc::ptr_eq(
            consed
                .iter()
                .as_list()
                .split_first()
                .unwrap()
                .1
                .first()
                .unwrap(),
            tail.first().unwrap()
        ));

        let mut iter = list.iter();
        iter.next();
        assert!(iter.as_list().ptr_eq(tail));
        assert_eq!(iter.len(), 2);
    }

    #[test]
    fn equality_is_by_elements() {
        assert_eq!(ints(&[1, 2]), ints(&[1, 2]));
        assert_ne!(ints(&[1, 2]), ints(&[1, 3]));
        assert_ne!(ints(&[1, 2]), ints(&[1]));
        assert_ne!(ints(&[1]), ConstantList::new());

        // Lists that diverge before a shared tail compare their own cells only.
        let shared = ints(&[5, 6]);
        assert_eq!(shared.cons(Arc::new(int(1))), shared.cons(Arc::new(int(1))));
        assert_ne!(shared.cons(Arc::new(int(1))), shared.cons(Arc::new(int(2))));
    }

    #[test]
    fn long_and_deeply_nested_lists_drop_on_a_small_stack() {
        run_on_2mib_stack(|| {
            let long: ConstantList = (0..300_000).map(|_| Constant::Unit).collect();
            assert_eq!(long.len(), 300_000);
            let tail = long.split_first().unwrap().1.clone();
            drop(long);
            assert_eq!(tail.len(), 299_999);
            drop(tail);

            let mut ty = Arc::new(Type::Unit);
            let mut nested = Constant::Unit;
            for _ in 0..100_000 {
                nested = Constant::List(Arc::clone(&ty), vec![nested].into());
                ty = Arc::new(Type::List(ty));
            }
            let copy = nested.clone();
            assert!(copy == nested);
            drop(nested);
            drop(copy);
        });
    }

    #[test]
    fn kind_tracking_and_iter_arcs_preserve_invariants_and_sharing() {
        use crate::uplc::Data;

        let empty = ConstantList::new();
        assert!(empty.all_data());
        assert!(empty.all_data_pairs());
        assert!(empty.all_integers());

        let ints = ints(&[1, 2]);
        assert!(ints.all_integers());
        assert!(!ints.all_data());
        assert!(!ints.all_data_pairs());

        let mixed = ints.cons(Arc::new(Constant::Unit));
        assert!(!mixed.all_integers());
        assert!(!mixed.all_data());
        assert!(!mixed.all_data_pairs());
        // The tail keeps its own tracked kind.
        assert!(mixed.split_first().unwrap().1.all_integers());

        let d1 = Arc::new(Constant::Data(Data::integer(1)));
        let d2 = Arc::new(Constant::Data(Data::bytes(vec![0xaa])));
        let data_list = ConstantList::new()
            .cons(Arc::clone(&d2))
            .cons(Arc::clone(&d1));
        assert!(data_list.all_data());
        assert!(!data_list.all_data_pairs());
        assert!(!data_list.all_integers());
        let arcs: Vec<&Arc<Constant>> = data_list.iter_arcs().collect();
        assert_eq!(arcs.len(), 2);
        assert!(Arc::ptr_eq(arcs[0], &d1));
        assert!(Arc::ptr_eq(arcs[1], &d2));

        let pair = Arc::new(Constant::Pair(Arc::clone(&d1), Arc::clone(&d2)));
        let pair_list = ConstantList::new().cons(Arc::clone(&pair));
        assert!(pair_list.all_data_pairs());
        assert!(!pair_list.all_data());
        assert!(!pair_list.all_integers());
        let mixed_pair = pair_list.cons(Arc::new(Constant::Pair(
            Arc::clone(&d1),
            Arc::new(Constant::Unit),
        )));
        assert!(!mixed_pair.all_data_pairs());
        assert!(mixed_pair.split_first().unwrap().1.all_data_pairs());
    }
}
