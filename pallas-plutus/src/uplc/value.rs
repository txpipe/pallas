//! Built-in multi-asset `value` constant and operations (CIP-153).
//!
//! Mirrors `PlutusCore.Value` and `doc/plutus-core-spec/cardano/builtins{6,7}.tex`
//! (Plutus tag `1.73.0.0`). Outer and inner maps are persistent augmented AVL
//! trees so single-coin updates and policy filters share untouched subtrees and
//! preserve the depth-based cost model complexity.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use dashu_int::IBig;
use pallas_codec::minicbor;
use pallas_codec::utils::KeyValuePairs;
use pallas_primitives::{BigInt, BoundedBytes, Int, PlutusData};

/// Inline, copyable key storing a currency symbol or token name (`<= 32` bytes).
///
/// Trailing bytes past `len` are always zero so derived equality matches
/// slice equality.
#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyBytes {
    len: u8,
    buf: [u8; Value::MAX_KEY_LEN],
}

impl KeyBytes {
    fn try_from_slice(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > Value::MAX_KEY_LEN {
            return None;
        }
        let mut buf = [0u8; Value::MAX_KEY_LEN];
        buf[..bytes.len()].copy_from_slice(bytes);
        Some(Self {
            len: bytes.len() as u8,
            buf,
        })
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        &self.buf[..usize::from(self.len)]
    }
}

impl Ord for KeyBytes {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl PartialOrd for KeyBytes {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for KeyBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_slice(), f)
    }
}

/// Monoidal summary cached at every node of an [`AvlMap`].
trait Summary<V>: Copy {
    fn empty() -> Self;
    fn combine(val: &V, left: Self, right: Self) -> Self;
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct TokenSummary {
    len: usize,
    neg_count: usize,
}

impl Summary<i128> for TokenSummary {
    #[inline]
    fn empty() -> Self {
        Self {
            len: 0,
            neg_count: 0,
        }
    }

    #[inline]
    fn combine(val: &i128, left: Self, right: Self) -> Self {
        Self {
            len: 1 + left.len + right.len,
            neg_count: usize::from(*val < 0) + left.neg_count + right.neg_count,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct PolicySummary {
    len: usize,
    total_size: usize,
    max_inner: usize,
    neg_count: usize,
}

impl Summary<TokenMap> for PolicySummary {
    #[inline]
    fn empty() -> Self {
        Self {
            len: 0,
            total_size: 0,
            max_inner: 0,
            neg_count: 0,
        }
    }

    #[inline]
    fn combine(val: &TokenMap, left: Self, right: Self) -> Self {
        let inner = val.summary();
        Self {
            len: 1 + left.len + right.len,
            total_size: inner.len + left.total_size + right.total_size,
            max_inner: inner.len.max(left.max_inner).max(right.max_inner),
            neg_count: inner.neg_count + left.neg_count + right.neg_count,
        }
    }
}

struct Node<V, S> {
    key: KeyBytes,
    val: V,
    height: u8,
    summary: S,
    left: Option<Arc<Self>>,
    right: Option<Arc<Self>>,
}

impl<V, S: Summary<V>> Node<V, S> {
    fn new(key: KeyBytes, val: V, left: Option<Arc<Self>>, right: Option<Arc<Self>>) -> Arc<Self> {
        let lh = node_height(&left);
        let rh = node_height(&right);
        let ls = node_summary(&left);
        let rs = node_summary(&right);
        let summary = S::combine(&val, ls, rs);
        Arc::new(Self {
            key,
            val,
            height: 1 + lh.max(rh),
            summary,
            left,
            right,
        })
    }
}

#[inline]
fn node_height<V, S>(node: &Option<Arc<Node<V, S>>>) -> u8 {
    node.as_deref().map_or(0, |n| n.height)
}

#[inline]
fn node_summary<V, S: Summary<V>>(node: &Option<Arc<Node<V, S>>>) -> S {
    node.as_deref().map_or_else(S::empty, |n| n.summary)
}

#[inline]
fn balance_factor<V, S>(node: &Node<V, S>) -> i8 {
    node_height(&node.left) as i8 - node_height(&node.right) as i8
}

fn balance<V: Clone, S: Summary<V>>(
    key: KeyBytes,
    val: V,
    left: Option<Arc<Node<V, S>>>,
    right: Option<Arc<Node<V, S>>>,
) -> Arc<Node<V, S>> {
    let bf = node_height(&left) as i8 - node_height(&right) as i8;
    if bf > 1 {
        let l = left.expect("left child present when bf > 1");
        if balance_factor(&l) >= 0 {
            // LL rotation.
            let new_right = Node::new(key, val, l.right.clone(), right);
            Node::new(l.key, l.val.clone(), l.left.clone(), Some(new_right))
        } else {
            // LR double rotation.
            let lr = l.right.as_ref().expect("left-right child present");
            let new_left = Node::new(l.key, l.val.clone(), l.left.clone(), lr.left.clone());
            let new_right = Node::new(key, val, lr.right.clone(), right);
            Node::new(lr.key, lr.val.clone(), Some(new_left), Some(new_right))
        }
    } else if bf < -1 {
        let r = right.expect("right child present when bf < -1");
        if balance_factor(&r) <= 0 {
            // RR rotation.
            let new_left = Node::new(key, val, left, r.left.clone());
            Node::new(r.key, r.val.clone(), Some(new_left), r.right.clone())
        } else {
            // RL double rotation.
            let rl = r.left.as_ref().expect("right-left child present");
            let new_left = Node::new(key, val, left, rl.left.clone());
            let new_right = Node::new(r.key, r.val.clone(), rl.right.clone(), r.right.clone());
            Node::new(rl.key, rl.val.clone(), Some(new_left), Some(new_right))
        }
    } else {
        Node::new(key, val, left, right)
    }
}

fn insert_node<V: Clone, S: Summary<V>>(
    node: &Option<Arc<Node<V, S>>>,
    key: KeyBytes,
    val: V,
) -> Arc<Node<V, S>> {
    let Some(n) = node else {
        return Node::new(key, val, None, None);
    };
    match key.cmp(&n.key) {
        Ordering::Less => balance(
            n.key,
            n.val.clone(),
            Some(insert_node(&n.left, key, val)),
            n.right.clone(),
        ),
        Ordering::Greater => balance(
            n.key,
            n.val.clone(),
            n.left.clone(),
            Some(insert_node(&n.right, key, val)),
        ),
        Ordering::Equal => Node::new(key, val, n.left.clone(), n.right.clone()),
    }
}

fn insert_node_if_ne<V: Clone + PartialEq, S: Summary<V>>(
    node: &Option<Arc<Node<V, S>>>,
    key: KeyBytes,
    val: V,
) -> Option<Arc<Node<V, S>>> {
    let Some(n) = node else {
        return Some(Node::new(key, val, None, None));
    };
    match key.cmp(&n.key) {
        Ordering::Less => {
            let new_left = insert_node_if_ne(&n.left, key, val)?;
            Some(balance(
                n.key,
                n.val.clone(),
                Some(new_left),
                n.right.clone(),
            ))
        }
        Ordering::Greater => {
            let new_right = insert_node_if_ne(&n.right, key, val)?;
            Some(balance(
                n.key,
                n.val.clone(),
                n.left.clone(),
                Some(new_right),
            ))
        }
        Ordering::Equal => {
            if n.val == val {
                None
            } else {
                Some(Node::new(key, val, n.left.clone(), n.right.clone()))
            }
        }
    }
}

fn remove_min<V: Clone, S: Summary<V>>(
    node: &Arc<Node<V, S>>,
) -> (KeyBytes, V, Option<Arc<Node<V, S>>>) {
    match &node.left {
        None => (node.key, node.val.clone(), node.right.clone()),
        Some(_) => {
            let (mk, mv, new_left) = remove_min(node.left.as_ref().expect("checked Some"));
            (
                mk,
                mv,
                Some(balance(
                    node.key,
                    node.val.clone(),
                    new_left,
                    node.right.clone(),
                )),
            )
        }
    }
}

fn remove_node<V: Clone, S: Summary<V>>(
    node: &Option<Arc<Node<V, S>>>,
    key: &[u8],
) -> Option<Option<Arc<Node<V, S>>>> {
    let n = node.as_ref()?;
    match key.cmp(n.key.as_slice()) {
        Ordering::Less => {
            let new_left = remove_node(&n.left, key)?;
            Some(Some(balance(
                n.key,
                n.val.clone(),
                new_left,
                n.right.clone(),
            )))
        }
        Ordering::Greater => {
            let new_right = remove_node(&n.right, key)?;
            Some(Some(balance(
                n.key,
                n.val.clone(),
                n.left.clone(),
                new_right,
            )))
        }
        Ordering::Equal => match (&n.left, &n.right) {
            (None, r) => Some(r.clone()),
            (l, None) => Some(l.clone()),
            (Some(_), Some(r)) => {
                let (mk, mv, new_right) = remove_min(r);
                Some(Some(balance(mk, mv, n.left.clone(), new_right)))
            }
        },
    }
}

fn from_sorted_iter<V, S: Summary<V>, I: Iterator<Item = (KeyBytes, V)>>(
    len: usize,
    iter: &mut I,
) -> Option<Arc<Node<V, S>>> {
    if len == 0 {
        return None;
    }
    let left_len = len / 2;
    let right_len = len - left_len - 1;
    let left = from_sorted_iter(left_len, iter);
    let (key, val) = iter.next().expect("ExactSizeIterator length matches");
    let right = from_sorted_iter(right_len, iter);
    Some(Node::new(key, val, left, right))
}

/// Persistent augmented AVL map keyed by [`KeyBytes`].
struct AvlMap<V, S>(Option<Arc<Node<V, S>>>);

impl<V, S> Default for AvlMap<V, S> {
    fn default() -> Self {
        Self(None)
    }
}

impl<V, S> Clone for AvlMap<V, S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<V, S: Summary<V>> AvlMap<V, S> {
    #[inline]
    fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    #[inline]
    fn summary(&self) -> S {
        node_summary(&self.0)
    }

    #[inline]
    fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn get(&self, key: &[u8]) -> Option<&V> {
        let mut cursor = self.0.as_deref();
        while let Some(n) = cursor {
            match key.cmp(n.key.as_slice()) {
                Ordering::Less => cursor = n.left.as_deref(),
                Ordering::Greater => cursor = n.right.as_deref(),
                Ordering::Equal => return Some(&n.val),
            }
        }
        None
    }

    fn get_entry(&self, key: &[u8]) -> Option<(KeyBytes, &V)> {
        let mut cursor = self.0.as_deref();
        while let Some(n) = cursor {
            match key.cmp(n.key.as_slice()) {
                Ordering::Less => cursor = n.left.as_deref(),
                Ordering::Greater => cursor = n.right.as_deref(),
                Ordering::Equal => return Some((n.key, &n.val)),
            }
        }
        None
    }

    fn from_sorted<I: ExactSizeIterator<Item = (KeyBytes, V)>>(mut iter: I) -> Self {
        Self(from_sorted_iter(iter.len(), &mut iter))
    }

    fn iter(&self) -> AvlIter<'_, V, S> {
        let mut stack = match &self.0 {
            Some(root) => Vec::with_capacity(usize::from(root.height)),
            None => Vec::new(),
        };
        let mut cursor = self.0.as_deref();
        while let Some(n) = cursor {
            stack.push(n);
            cursor = n.left.as_deref();
        }
        AvlIter { stack }
    }
}

impl<V: Clone, S: Summary<V>> AvlMap<V, S> {
    fn insert(&self, key: KeyBytes, val: V) -> Self {
        Self(Some(insert_node(&self.0, key, val)))
    }

    fn remove(&self, key: &[u8]) -> Option<Self> {
        remove_node(&self.0, key).map(Self)
    }
}

impl<V: Clone + PartialEq, S: Summary<V>> AvlMap<V, S> {
    fn insert_if_ne(&self, key: KeyBytes, val: V) -> Option<Self> {
        insert_node_if_ne(&self.0, key, val).map(|root| Self(Some(root)))
    }
}

impl<V: PartialEq, S: Summary<V> + PartialEq> PartialEq for AvlMap<V, S> {
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        if self.summary() != other.summary() {
            return false;
        }
        self.iter().eq(other.iter())
    }
}

impl<V: Eq, S: Summary<V> + Eq> Eq for AvlMap<V, S> {}

struct AvlIter<'a, V, S> {
    stack: Vec<&'a Node<V, S>>,
}

impl<'a, V, S> Iterator for AvlIter<'a, V, S> {
    type Item = (&'a KeyBytes, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        let mut cursor = node.right.as_deref();
        while let Some(n) = cursor {
            self.stack.push(n);
            cursor = n.left.as_deref();
        }
        Some((&node.key, &node.val))
    }
}

type TokenMap = AvlMap<i128, TokenSummary>;
type PolicyMap = AvlMap<TokenMap, PolicySummary>;

struct DebugTokenMap<'a>(&'a TokenMap);

impl fmt::Debug for DebugTokenMap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.0.iter()).finish()
    }
}

struct DebugPolicyMap<'a>(&'a PolicyMap);

impl fmt::Debug for DebugPolicyMap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(k, v)| (k, DebugTokenMap(v))))
            .finish()
    }
}

/// Built-in multi-asset `value` constant (CIP-153).
///
/// Maps currency identifiers (`<= 32` bytes) to non-empty maps of token
/// identifiers (`<= 32` bytes) to non-zero signed 128-bit quantities.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Value {
    root: PolicyMap,
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Value")
            .field(&DebugPolicyMap(&self.root))
            .finish()
    }
}

fn strip_zeros(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .position(|&b| b != 0)
        .map_or(&[], |i| &bytes[i..])
}

fn u128_to_be_bytes(v: u128) -> BoundedBytes {
    BoundedBytes::from(strip_zeros(&v.to_be_bytes()).to_vec())
}

fn u128_from_be_bytes(bytes: &[u8]) -> Option<u128> {
    let s = strip_zeros(bytes);
    if s.len() > 16 {
        return None;
    }
    let mut buf = [0u8; 16];
    buf[16 - s.len()..].copy_from_slice(s);
    Some(u128::from_be_bytes(buf))
}

fn i128_to_plutus_bigint(qty: i128) -> BigInt {
    if let Ok(n) = minicbor::data::Int::try_from(qty) {
        BigInt::Int(Int(n))
    } else if qty >= 0 {
        BigInt::BigUInt(u128_to_be_bytes(qty as u128))
    } else {
        // CBOR tag 3 encodes `-1 - u`.
        BigInt::BigNInt(u128_to_be_bytes(qty.unsigned_abs() - 1))
    }
}

fn plutus_bigint_to_i128(bi: &BigInt) -> Option<i128> {
    match bi {
        BigInt::Int(v) => Some(i128::from(*v)),
        BigInt::BigUInt(bs) => i128::try_from(u128_from_be_bytes(bs)?).ok(),
        // CBOR tag 3 encodes `-1 - u`; `i128::MAX` maps to `i128::MIN`.
        BigInt::BigNInt(bs) => i128::try_from(u128_from_be_bytes(bs)?).ok().map(|u| -1 - u),
    }
}

fn data_map_entries<'a>(
    data: &'a PlutusData,
    msg: &str,
) -> Result<&'a [(PlutusData, PlutusData)], String> {
    match data {
        PlutusData::Map(KeyValuePairs::Def(xs) | KeyValuePairs::Indef(xs)) => Ok(xs),
        _ => Err(msg.into()),
    }
}

fn merge_token_maps(lhs: &TokenMap, rhs: &TokenMap) -> Result<TokenMap, String> {
    let mut merged = Vec::with_capacity(lhs.summary().len + rhs.summary().len);
    let mut li = lhs.iter();
    let mut ri = rhs.iter();
    let mut ln = li.next();
    let mut rn = ri.next();
    loop {
        match (ln, rn) {
            (Some((lk, &lq)), Some((rk, &rq))) => match lk.cmp(rk) {
                Ordering::Less => {
                    merged.push((*lk, lq));
                    ln = li.next();
                }
                Ordering::Greater => {
                    merged.push((*rk, rq));
                    rn = ri.next();
                }
                Ordering::Equal => {
                    let sum = lq
                        .checked_add(rq)
                        .ok_or("unionValue: quantity out of signed 128-bit integer bounds")?;
                    if sum != 0 {
                        merged.push((*lk, sum));
                    }
                    ln = li.next();
                    rn = ri.next();
                }
            },
            (Some((lk, &lq)), None) => {
                merged.push((*lk, lq));
                ln = li.next();
            }
            (None, Some((rk, &rq))) => {
                merged.push((*rk, rq));
                rn = ri.next();
            }
            (None, None) => break,
        }
    }
    Ok(TokenMap::from_sorted(merged.into_iter()))
}

fn token_map_contains(lhs: &TokenMap, rhs: &TokenMap) -> bool {
    if lhs.ptr_eq(rhs) {
        return true;
    }
    if lhs.summary().len < rhs.summary().len {
        return false;
    }
    let mut li = lhs.iter();
    for (rt, &rq) in rhs.iter() {
        loop {
            match li.next() {
                Some((lt, &lq)) => match lt.cmp(rt) {
                    Ordering::Less => continue,
                    Ordering::Equal if lq >= rq => break,
                    Ordering::Equal | Ordering::Greater => return false,
                },
                None => return false,
            }
        }
    }
    true
}

impl Value {
    /// Maximum byte length of a currency or token identifier in a `Value`.
    pub const MAX_KEY_LEN: usize = 32;
    /// Maximum total `(currency, token)` entries accepted by `valueData`.
    pub const VALUE_DATA_MAX_SIZE: usize = 40_000;
    /// Maximum number of policy IDs accepted by `keepPolicies` and `dropPolicies`.
    pub const POLICY_FILTER_MAX_IDS: usize = 256;

    /// Creates an empty value (all quantities zero).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Returns `true` if the value contains no non-zero quantities.
    pub fn is_empty(&self) -> bool {
        self.root.is_empty()
    }

    /// Returns the number of currency policies present in the value.
    pub fn outer_size(&self) -> usize {
        self.root.summary().len
    }

    /// Returns the stored quantity for `(currency, token)`, if present.
    pub fn get(&self, currency: &[u8], token: &[u8]) -> Option<i128> {
        if currency.len() > Self::MAX_KEY_LEN || token.len() > Self::MAX_KEY_LEN {
            return None;
        }
        self.root.get(currency)?.get(token).copied()
    }

    /// Materializes a sorted nested map copy of the value.
    pub fn to_map(&self) -> BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>> {
        self.root
            .iter()
            .map(|(c, ts)| {
                let inner = ts
                    .iter()
                    .map(|(t, &q)| (t.as_slice().to_vec(), q))
                    .collect();
                (c.as_slice().to_vec(), inner)
            })
            .collect()
    }

    /// Returns the total number of distinct `(currency, token)` entries.
    pub fn total_size(&self) -> usize {
        self.root.summary().total_size
    }

    /// Returns the size of the largest inner token map, or `0` if empty.
    pub fn max_inner_size(&self) -> usize {
        self.root.summary().max_inner
    }

    /// Returns the number of entries with strictly negative quantities.
    pub fn negative_count(&self) -> usize {
        self.root.summary().neg_count
    }

    pub(crate) fn from_validated_map(map: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>>) -> Self {
        debug_assert!(map.iter().all(|(c, ts)| {
            c.len() <= Self::MAX_KEY_LEN
                && !ts.is_empty()
                && ts
                    .iter()
                    .all(|(t, &q)| t.len() <= Self::MAX_KEY_LEN && q != 0)
        }));
        let policies = map.into_iter().map(|(c, ts)| {
            let c_key = KeyBytes::try_from_slice(&c).expect("validated currency key");
            let inner = TokenMap::from_sorted(ts.into_iter().map(|(t, q)| {
                let t_key = KeyBytes::try_from_slice(&t).expect("validated token key");
                (t_key, q)
            }));
            (c_key, inner)
        });
        Self {
            root: PolicyMap::from_sorted(policies),
        }
    }

    pub(crate) fn insert_coin(
        &self,
        currency: &[u8],
        token: &[u8],
        amount: &IBig,
    ) -> Result<Self, String> {
        if amount.is_zero() {
            return Ok(self.delete_coin(currency, token));
        }
        let (Some(c_key), Some(t_key)) = (
            KeyBytes::try_from_slice(currency),
            KeyBytes::try_from_slice(token),
        ) else {
            return Err("insertCoin: identifier exceeds 32 bytes".into());
        };
        let qty = i128::try_from(amount)
            .map_err(|_| "insertCoin: quantity out of signed 128-bit integer bounds")?;
        let new_inner = match self.root.get(currency) {
            Some(inner) => match inner.insert_if_ne(t_key, qty) {
                Some(updated) => updated,
                None => return Ok(self.clone()),
            },
            None => TokenMap::from_sorted(std::iter::once((t_key, qty))),
        };
        Ok(Self {
            root: self.root.insert(c_key, new_inner),
        })
    }

    fn delete_coin(&self, currency: &[u8], token: &[u8]) -> Self {
        if currency.len() > Self::MAX_KEY_LEN || token.len() > Self::MAX_KEY_LEN {
            return self.clone();
        }
        let Some((c_key, inner)) = self.root.get_entry(currency) else {
            return self.clone();
        };
        let Some(new_inner) = inner.remove(token) else {
            return self.clone();
        };
        let root = if new_inner.is_empty() {
            self.root.remove(currency).expect("checked present")
        } else {
            self.root.insert(c_key, new_inner)
        };
        Self { root }
    }

    pub(crate) fn lookup_coin(&self, currency: &[u8], token: &[u8]) -> i128 {
        self.get(currency, token).unwrap_or(0)
    }

    pub(crate) fn union_value(&self, other: &Self) -> Result<Self, String> {
        if self.is_empty() {
            return Ok(other.clone());
        }
        if other.is_empty() {
            return Ok(self.clone());
        }
        let mut policies = Vec::with_capacity(self.outer_size() + other.outer_size());
        let mut li = self.root.iter();
        let mut ri = other.root.iter();
        let mut ln = li.next();
        let mut rn = ri.next();
        loop {
            match (ln, rn) {
                (Some((lk, lv)), Some((rk, rv))) => match lk.cmp(rk) {
                    Ordering::Less => {
                        policies.push((*lk, lv.clone()));
                        ln = li.next();
                    }
                    Ordering::Greater => {
                        policies.push((*rk, rv.clone()));
                        rn = ri.next();
                    }
                    Ordering::Equal => {
                        let merged = merge_token_maps(lv, rv)?;
                        if !merged.is_empty() {
                            policies.push((*lk, merged));
                        }
                        ln = li.next();
                        rn = ri.next();
                    }
                },
                (Some((lk, lv)), None) => {
                    policies.push((*lk, lv.clone()));
                    ln = li.next();
                }
                (None, Some((rk, rv))) => {
                    policies.push((*rk, rv.clone()));
                    rn = ri.next();
                }
                (None, None) => break,
            }
        }
        Ok(Self {
            root: PolicyMap::from_sorted(policies.into_iter()),
        })
    }

    pub(crate) fn contains(&self, other: &Self) -> Result<bool, String> {
        if self.negative_count() > 0 || other.negative_count() > 0 {
            return Err("valueContains: value contains negative amounts".into());
        }
        if self.total_size() < other.total_size() || self.outer_size() < other.outer_size() {
            return Ok(false);
        }
        let mut li = self.root.iter();
        for (rc, rv) in other.root.iter() {
            loop {
                match li.next() {
                    Some((lc, lv)) => match lc.cmp(rc) {
                        Ordering::Less => continue,
                        Ordering::Equal => {
                            if !token_map_contains(lv, rv) {
                                return Ok(false);
                            }
                            break;
                        }
                        Ordering::Greater => return Ok(false),
                    },
                    None => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    pub(crate) fn to_data(&self) -> Result<PlutusData, String> {
        if self.total_size() > Self::VALUE_DATA_MAX_SIZE {
            return Err(format!(
                "valueData: maximum input size ({}) exceeded",
                Self::VALUE_DATA_MAX_SIZE
            ));
        }
        let to_bytes =
            |b: &KeyBytes| PlutusData::BoundedBytes(BoundedBytes::from(b.as_slice().to_vec()));
        let outer = self
            .root
            .iter()
            .map(|(c, ts)| {
                let inner = ts
                    .iter()
                    .map(|(t, &q)| (to_bytes(t), PlutusData::BigInt(i128_to_plutus_bigint(q))))
                    .collect();
                (to_bytes(c), PlutusData::Map(KeyValuePairs::Def(inner)))
            })
            .collect();
        Ok(PlutusData::Map(KeyValuePairs::Def(outer)))
    }

    pub(crate) fn from_data(data: &PlutusData) -> Result<Self, String> {
        let mut outer = Vec::new();
        let mut prev_c: Option<KeyBytes> = None;
        for (c_data, ts_data) in data_map_entries(data, "unValueData: expected outer Map")? {
            let PlutusData::BoundedBytes(c) = c_data else {
                return Err("unValueData: expected currency identifier as bytes".into());
            };
            let Some(c_key) = KeyBytes::try_from_slice(c) else {
                return Err("unValueData: invalid or unordered currency identifier".into());
            };
            if prev_c.is_some_and(|p| p >= c_key) {
                return Err("unValueData: invalid or unordered currency identifier".into());
            }
            prev_c = Some(c_key);

            let ts = data_map_entries(ts_data, "unValueData: expected inner Map")?;
            if ts.is_empty() {
                return Err("unValueData: empty inner map".into());
            }
            let mut inner = Vec::new();
            let mut prev_t: Option<KeyBytes> = None;
            for (t_data, q_data) in ts {
                let PlutusData::BoundedBytes(t) = t_data else {
                    return Err("unValueData: expected token identifier as bytes".into());
                };
                let Some(t_key) = KeyBytes::try_from_slice(t) else {
                    return Err("unValueData: invalid or unordered token identifier".into());
                };
                if prev_t.is_some_and(|p| p >= t_key) {
                    return Err("unValueData: invalid or unordered token identifier".into());
                }
                prev_t = Some(t_key);
                let PlutusData::BigInt(bi) = q_data else {
                    return Err("unValueData: expected integer quantity".into());
                };
                let q = plutus_bigint_to_i128(bi)
                    .filter(|&q| q != 0)
                    .ok_or("unValueData: invalid or zero quantity")?;
                inner.push((t_key, q));
            }
            outer.push((c_key, TokenMap::from_sorted(inner.into_iter())));
        }
        Ok(Self {
            root: PolicyMap::from_sorted(outer.into_iter()),
        })
    }

    pub(crate) fn scale(&self, scalar: &IBig) -> Result<Self, String> {
        if scalar.is_zero() || self.is_empty() {
            return Ok(Self::empty());
        }
        // `2^127 * (-1) = i128::MIN` is the only valid product outside `i128` scalar range.
        let factor = i128::try_from(scalar).ok();
        if factor == Some(1) {
            return Ok(self.clone());
        }
        if factor.is_none() && *scalar != (IBig::from(1u8) << 127) {
            return Err("scaleValue: quantity out of signed 128-bit integer bounds".into());
        }
        let scale_qty = |q: i128| -> Result<i128, String> {
            match factor {
                Some(s) => s.checked_mul(q),
                None => (q == -1).then_some(i128::MIN),
            }
            .ok_or_else(|| "scaleValue: quantity out of signed 128-bit integer bounds".into())
        };

        let mut policies = Vec::new();
        for (c, ts) in self.root.iter() {
            let mut inner = Vec::new();
            for (t, &q) in ts.iter() {
                inner.push((*t, scale_qty(q)?));
            }
            policies.push((*c, TokenMap::from_sorted(inner.into_iter())));
        }
        Ok(Self {
            root: PolicyMap::from_sorted(policies.into_iter()),
        })
    }

    pub(crate) fn policies(&self) -> impl Iterator<Item = &[u8]> {
        self.root.iter().map(|(k, _)| k.as_slice())
    }

    pub(crate) fn keep_policies(&self, policies: &[&[u8]]) -> Result<Self, String> {
        if policies.len() > Self::POLICY_FILTER_MAX_IDS {
            return Err("keepPolicies: maximum number of policy ids (256) exceeded".into());
        }
        if self.is_empty() || policies.is_empty() {
            return Ok(Self::empty());
        }
        let mut kept = Vec::new();
        for &p in policies {
            if p.len() > Self::MAX_KEY_LEN {
                continue;
            }
            if let Some((k, inner)) = self.root.get_entry(p) {
                kept.push((k, inner.clone()));
            }
        }
        kept.sort_unstable_by_key(|(k, _)| *k);
        kept.dedup_by(|a, b| a.0 == b.0);
        Ok(Self {
            root: PolicyMap::from_sorted(kept.into_iter()),
        })
    }

    pub(crate) fn drop_policies(&self, policies: &[&[u8]]) -> Result<Self, String> {
        if policies.len() > Self::POLICY_FILTER_MAX_IDS {
            return Err("dropPolicies: maximum number of policy ids (256) exceeded".into());
        }
        let mut root = self.root.clone();
        for &p in policies {
            if p.len() > Self::MAX_KEY_LEN {
                continue;
            }
            if let Some(next) = root.remove(p) {
                root = next;
            }
        }
        Ok(Self { root })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_avl_invariants<V, S: Summary<V> + PartialEq>(
        node: &Option<Arc<Node<V, S>>>,
        lower: Option<KeyBytes>,
        upper: Option<KeyBytes>,
    ) -> (u8, S) {
        let Some(n) = node else {
            return (0, S::empty());
        };
        if let Some(lo) = lower {
            assert!(lo < n.key, "BST lower bound violated");
        }
        if let Some(hi) = upper {
            assert!(n.key < hi, "BST upper bound violated");
        }
        let (lh, ls) = assert_avl_invariants(&n.left, lower, Some(n.key));
        let (rh, rs) = assert_avl_invariants(&n.right, Some(n.key), upper);
        let bf = lh as i8 - rh as i8;
        assert!(bf.abs() <= 1, "AVL balance violated: bf={bf}");
        let expected_height = 1 + lh.max(rh);
        assert_eq!(n.height, expected_height);
        let expected_summary = S::combine(&n.val, ls, rs);
        assert!(n.summary == expected_summary);
        (expected_height, expected_summary)
    }

    fn assert_value_avl_invariants(v: &Value) {
        let (_, ps) = assert_avl_invariants(&v.root.0, None, None);
        let mut total = 0usize;
        let mut max_inner = 0usize;
        let mut negs = 0usize;
        for (_, ts) in v.root.iter() {
            assert!(!ts.is_empty());
            let (_, tsum) = assert_avl_invariants(&ts.0, None, None);
            total += tsum.len;
            max_inner = max_inner.max(tsum.len);
            negs += tsum.neg_count;
            for (_, &q) in ts.iter() {
                assert_ne!(q, 0);
            }
        }
        assert_eq!(ps.total_size, total);
        assert_eq!(ps.max_inner, max_inner);
        assert_eq!(ps.neg_count, negs);
        assert_eq!(v.total_size(), total);
        assert_eq!(v.max_inner_size(), max_inner);
        assert_eq!(v.negative_count(), negs);
    }

    #[test]
    fn structural_sharing_on_updates_filters_and_disjoint_union() {
        let mut v = Value::empty();
        for p in 0u8..16 {
            for t in 0u8..8 {
                let qty = if (p + t) % 3 == 0 { -1 } else { 1 };
                v = v.insert_coin(&[p], &[t], &IBig::from(qty)).expect("insert");
            }
        }
        assert_value_avl_invariants(&v);

        // No-op update and missing-key/missing-policy deletes preserve root Arc.
        let same_qty = v.get(&[3], &[4]).unwrap();
        let noop = v
            .insert_coin(&[3], &[4], &IBig::from(same_qty))
            .expect("noop");
        assert!(v.root.ptr_eq(&noop.root));
        let miss_tok = v.insert_coin(&[3], &[99], &IBig::from(0)).expect("miss");
        assert!(v.root.ptr_eq(&miss_tok.root));
        let miss_pol = v.insert_coin(&[99], &[0], &IBig::from(0)).expect("miss");
        assert!(v.root.ptr_eq(&miss_pol.root));
        let over_del = v
            .insert_coin(&[0; 33], &[0], &IBig::from(0))
            .expect("oversize del");
        assert!(v.root.ptr_eq(&over_del.root));

        // Updating one policy shares every untouched inner TokenMap.
        let updated = v.insert_coin(&[5], &[2], &IBig::from(42)).expect("update");
        assert_value_avl_invariants(&updated);
        for p in 0u8..16 {
            let orig = v.root.get(&[p]).unwrap();
            let next = updated.root.get(&[p]).unwrap();
            if p == 5 {
                assert!(!orig.ptr_eq(next));
            } else {
                assert!(orig.ptr_eq(next));
            }
        }

        // keep_policies and drop_policies share all retained inner TokenMaps.
        let kept = v.keep_policies(&[&[2], &[9], &[14]]).expect("keep");
        assert_value_avl_invariants(&kept);
        for p in [2u8, 9, 14] {
            assert!(
                v.root
                    .get(&[p])
                    .unwrap()
                    .ptr_eq(kept.root.get(&[p]).unwrap())
            );
        }

        let dropped = v.drop_policies(&[&[2], &[9], &[14]]).expect("drop");
        assert_value_avl_invariants(&dropped);
        for p in 0u8..16 {
            if ![2u8, 9, 14].contains(&p) {
                assert!(
                    v.root
                        .get(&[p])
                        .unwrap()
                        .ptr_eq(dropped.root.get(&[p]).unwrap())
                );
            }
        }

        let drop_miss = v.drop_policies(&[&[99], &[100]]).expect("drop miss");
        assert!(v.root.ptr_eq(&drop_miss.root));

        // Disjoint union shares every inner TokenMap from both sides.
        let united = kept.union_value(&dropped).expect("union");
        assert_value_avl_invariants(&united);
        assert_eq!(united, v);
        for p in 0u8..16 {
            assert!(
                v.root
                    .get(&[p])
                    .unwrap()
                    .ptr_eq(united.root.get(&[p]).unwrap())
            );
        }
    }

    #[test]
    fn stress_avl_invariants_across_insert_update_delete_and_filters() {
        let mut v = Value::empty();
        for i in 0u16..120 {
            let p = [(i % 15) as u8];
            let t = [(i / 3) as u8];
            let q = if i % 2 == 0 {
                i128::from(i) + 1
            } else {
                -(i128::from(i) + 1)
            };
            v = v.insert_coin(&p, &t, &IBig::from(q)).expect("insert");
            assert_value_avl_invariants(&v);
        }
        for i in (0u16..120).step_by(2) {
            let p = [(i % 15) as u8];
            let t = [(i / 3) as u8];
            v = v.insert_coin(&p, &t, &IBig::from(0)).expect("delete");
            assert_value_avl_invariants(&v);
        }
        let subset = v.keep_policies(&[&[0], &[3], &[7], &[14]]).expect("keep");
        assert_value_avl_invariants(&subset);
        let rest = v.drop_policies(&[&[0], &[3], &[7], &[14]]).expect("drop");
        assert_value_avl_invariants(&rest);
        let back = subset.union_value(&rest).expect("union");
        assert_value_avl_invariants(&back);
        assert_eq!(back, v);
    }

    #[test]
    fn large_value_drops_on_2mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let mut outer = BTreeMap::new();
                for p in 0u16..200 {
                    let mut inner = BTreeMap::new();
                    for t in 0u16..100 {
                        inner.insert(t.to_be_bytes().to_vec(), 1i128);
                    }
                    outer.insert(p.to_be_bytes().to_vec(), inner);
                }
                let v = Value::from_validated_map(outer);
                assert_eq!(v.total_size(), 20_000);
                let clone = v.insert_coin(&[0, 0], &[0, 0], &IBig::from(5)).unwrap();
                drop(v);
                assert_eq!(clone.get(&[0, 0], &[0, 0]), Some(5));
                drop(clone);
            })
            .expect("spawn 2 MiB thread")
            .join()
            .expect("2 MiB stack test panicked");
    }
}
