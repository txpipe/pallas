//! Built-in multi-asset `value` constant and operations (CIP-153).
//!
//! Mirrors `PlutusCore.Value` and `doc/plutus-core-spec/cardano/builtins{6,7}.tex`
//! (Plutus tag `1.73.0.0`).

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt;

use dashu_int::IBig;
use pallas_codec::minicbor;
use pallas_codec::utils::KeyValuePairs;
use pallas_primitives::{BigInt, BoundedBytes, Int, PlutusData};

type TokenMap = BTreeMap<Vec<u8>, i128>;
type NestedMap = BTreeMap<Vec<u8>, TokenMap>;

/// Built-in multi-asset `value` constant (CIP-153).
///
/// Maps currency identifiers (`<= 32` bytes) to non-empty maps of token
/// identifiers (`<= 32` bytes) to non-zero signed 128-bit quantities.
#[derive(Clone, Default, Eq)]
pub struct Value {
    map: NestedMap,
    /// Inner-map length -> number of policies with that length (all positive).
    inner_sizes: BTreeMap<usize, usize>,
    total_size: usize,
    negative_count: usize,
    /// Policy -> count of negative quantities (all positive).
    negatives_by_policy: BTreeMap<Vec<u8>, usize>,
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.total_size == other.total_size && self.map == other.map
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Value").field(&self.map).finish()
    }
}

fn inc_count<K: Ord>(counts: &mut BTreeMap<K, usize>, key: K) {
    *counts.entry(key).or_insert(0) += 1;
}

fn dec_count<K, Q>(counts: &mut BTreeMap<K, usize>, key: &Q)
where
    K: Ord + Borrow<Q>,
    Q: Ord + ?Sized,
{
    if let Some(count) = counts.get_mut(key) {
        if *count <= 1 {
            counts.remove(key);
        } else {
            *count -= 1;
        }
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
        self.map.is_empty()
    }

    /// Returns the canonical nested map representation.
    pub fn as_map(&self) -> &BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>> {
        &self.map
    }

    /// Returns the total number of distinct `(currency, token)` entries.
    pub fn total_size(&self) -> usize {
        self.total_size
    }

    /// Returns the size of the largest inner token map, or `0` if empty.
    pub fn max_inner_size(&self) -> usize {
        self.inner_sizes.last_key_value().map_or(0, |(&s, _)| s)
    }

    /// Returns the number of entries with strictly negative quantities.
    pub fn negative_count(&self) -> usize {
        self.negative_count
    }

    pub(crate) fn from_validated_map(map: NestedMap) -> Self {
        debug_assert!(map.iter().all(|(c, ts)| {
            c.len() <= Self::MAX_KEY_LEN
                && !ts.is_empty()
                && ts
                    .iter()
                    .all(|(t, &q)| t.len() <= Self::MAX_KEY_LEN && q != 0)
        }));
        let (mut inner_sizes, mut total_size, mut negative_count) = (BTreeMap::new(), 0, 0);
        let mut negatives_by_policy = BTreeMap::new();
        for (c, ts) in &map {
            inc_count(&mut inner_sizes, ts.len());
            total_size += ts.len();
            let neg = ts.values().filter(|&&q| q < 0).count();
            if neg > 0 {
                negative_count += neg;
                negatives_by_policy.insert(c.clone(), neg);
            }
        }
        Self {
            map,
            inner_sizes,
            total_size,
            negative_count,
            negatives_by_policy,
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
        if currency.len() > Self::MAX_KEY_LEN || token.len() > Self::MAX_KEY_LEN {
            return Err("insertCoin: identifier exceeds 32 bytes".into());
        }
        let qty = i128::try_from(amount)
            .map_err(|_| "insertCoin: quantity out of signed 128-bit integer bounds")?;
        let mut out = self.clone();
        let inner = out.map.entry(currency.to_vec()).or_default();
        let old_size = inner.len();
        match inner.insert(token.to_vec(), qty) {
            None => {
                if old_size > 0 {
                    dec_count(&mut out.inner_sizes, &old_size);
                }
                inc_count(&mut out.inner_sizes, old_size + 1);
                out.total_size += 1;
                if qty < 0 {
                    out.negative_count += 1;
                    inc_count(&mut out.negatives_by_policy, currency.to_vec());
                }
            }
            Some(old_qty) if (old_qty < 0) != (qty < 0) => {
                if qty < 0 {
                    out.negative_count += 1;
                    inc_count(&mut out.negatives_by_policy, currency.to_vec());
                } else {
                    out.negative_count -= 1;
                    dec_count(&mut out.negatives_by_policy, currency);
                }
            }
            Some(_) => {}
        }
        Ok(out)
    }

    fn delete_coin(&self, currency: &[u8], token: &[u8]) -> Self {
        if !self
            .map
            .get(currency)
            .is_some_and(|m| m.contains_key(token))
        {
            return self.clone();
        }
        let mut out = self.clone();
        let inner = out.map.get_mut(currency).expect("checked present");
        let old_size = inner.len();
        let old_qty = inner.remove(token).expect("checked present");
        if inner.is_empty() {
            out.map.remove(currency);
        } else {
            inc_count(&mut out.inner_sizes, old_size - 1);
        }
        dec_count(&mut out.inner_sizes, &old_size);
        out.total_size -= 1;
        if old_qty < 0 {
            out.negative_count -= 1;
            dec_count(&mut out.negatives_by_policy, currency);
        }
        out
    }

    pub(crate) fn lookup_coin(&self, currency: &[u8], token: &[u8]) -> i128 {
        self.map
            .get(currency)
            .and_then(|m| m.get(token))
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn union_value(&self, other: &Self) -> Result<Self, String> {
        if self.is_empty() {
            return Ok(other.clone());
        }
        if other.is_empty() {
            return Ok(self.clone());
        }
        let (base, add) = if other.total_size > self.total_size {
            (other, self)
        } else {
            (self, other)
        };
        let mut merged = base.map.clone();
        for (c, add_inner) in &add.map {
            let base_inner = merged.entry(c.clone()).or_default();
            for (t, &delta) in add_inner {
                if let Some(cur) = base_inner.get_mut(t) {
                    let sum = cur
                        .checked_add(delta)
                        .ok_or("unionValue: quantity out of signed 128-bit integer bounds")?;
                    if sum == 0 {
                        base_inner.remove(t);
                    } else {
                        *cur = sum;
                    }
                } else {
                    base_inner.insert(t.clone(), delta);
                }
            }
            if base_inner.is_empty() {
                merged.remove(c);
            }
        }
        Ok(Self::from_validated_map(merged))
    }

    pub(crate) fn contains(&self, other: &Self) -> Result<bool, String> {
        if self.negative_count > 0 || other.negative_count > 0 {
            return Err("valueContains: value contains negative amounts".into());
        }
        if self.total_size < other.total_size {
            return Ok(false);
        }
        Ok(other.map.iter().all(|(c, rhs)| {
            self.map.get(c).is_some_and(|lhs| {
                lhs.len() >= rhs.len() && rhs.iter().all(|(t, &q)| lhs.get(t) >= Some(&q))
            })
        }))
    }

    pub(crate) fn to_data(&self) -> Result<PlutusData, String> {
        if self.total_size > Self::VALUE_DATA_MAX_SIZE {
            return Err(format!(
                "valueData: maximum input size ({}) exceeded",
                Self::VALUE_DATA_MAX_SIZE
            ));
        }
        let to_bytes = |b: &Vec<u8>| PlutusData::BoundedBytes(BoundedBytes::from(b.clone()));
        let outer = self
            .map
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
        let mut outer = BTreeMap::new();
        let mut prev_c: Option<&[u8]> = None;
        for (c_data, ts_data) in data_map_entries(data, "unValueData: expected outer Map")? {
            let PlutusData::BoundedBytes(c) = c_data else {
                return Err("unValueData: expected currency identifier as bytes".into());
            };
            if c.len() > Self::MAX_KEY_LEN || prev_c.is_some_and(|p| p >= c.as_slice()) {
                return Err("unValueData: invalid or unordered currency identifier".into());
            }
            prev_c = Some(c.as_slice());

            let ts = data_map_entries(ts_data, "unValueData: expected inner Map")?;
            if ts.is_empty() {
                return Err("unValueData: empty inner map".into());
            }
            let mut inner = BTreeMap::new();
            let mut prev_t: Option<&[u8]> = None;
            for (t_data, q_data) in ts {
                let PlutusData::BoundedBytes(t) = t_data else {
                    return Err("unValueData: expected token identifier as bytes".into());
                };
                if t.len() > Self::MAX_KEY_LEN || prev_t.is_some_and(|p| p >= t.as_slice()) {
                    return Err("unValueData: invalid or unordered token identifier".into());
                }
                prev_t = Some(t.as_slice());
                let PlutusData::BigInt(bi) = q_data else {
                    return Err("unValueData: expected integer quantity".into());
                };
                let q = plutus_bigint_to_i128(bi)
                    .filter(|&q| q != 0)
                    .ok_or("unValueData: invalid or zero quantity")?;
                inner.insert(t.as_slice().to_vec(), q);
            }
            outer.insert(c.as_slice().to_vec(), inner);
        }
        Ok(Self::from_validated_map(outer))
    }

    pub(crate) fn scale(&self, scalar: &IBig) -> Result<Self, String> {
        if scalar.is_zero() || self.is_empty() {
            return Ok(Self::empty());
        }
        // `2^127 * (-1) = i128::MIN` is the only valid product outside `i128` scalar range.
        let factor = i128::try_from(scalar).ok();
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

        let mut map = BTreeMap::new();
        for (c, ts) in &self.map {
            let mut inner = BTreeMap::new();
            for (t, &q) in ts {
                inner.insert(t.clone(), scale_qty(q)?);
            }
            map.insert(c.clone(), inner);
        }
        let (negative_count, negatives_by_policy) = if factor.is_some_and(|s| s < 0) {
            let flipped = self
                .map
                .iter()
                .filter_map(|(c, inner)| {
                    let new_neg =
                        inner.len() - self.negatives_by_policy.get(c).copied().unwrap_or(0);
                    (new_neg > 0).then(|| (c.clone(), new_neg))
                })
                .collect();
            (self.total_size - self.negative_count, flipped)
        } else {
            (self.negative_count, self.negatives_by_policy.clone())
        };
        Ok(Self {
            map,
            inner_sizes: self.inner_sizes.clone(),
            total_size: self.total_size,
            negative_count,
            negatives_by_policy,
        })
    }

    pub(crate) fn policies(&self) -> impl Iterator<Item = &[u8]> {
        self.map.keys().map(Vec::as_slice)
    }

    pub(crate) fn keep_policies(&self, policies: &[&[u8]]) -> Result<Self, String> {
        if policies.len() > Self::POLICY_FILTER_MAX_IDS {
            return Err("keepPolicies: maximum number of policy ids (256) exceeded".into());
        }
        let mut out = Self::empty();
        for &p in policies {
            if p.len() > Self::MAX_KEY_LEN || out.map.contains_key(p) {
                continue;
            }
            if let Some(inner) = self.map.get(p) {
                out.map.insert(p.to_vec(), inner.clone());
                inc_count(&mut out.inner_sizes, inner.len());
                out.total_size += inner.len();
                if let Some(&neg) = self.negatives_by_policy.get(p) {
                    out.negative_count += neg;
                    out.negatives_by_policy.insert(p.to_vec(), neg);
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn drop_policies(&self, policies: &[&[u8]]) -> Result<Self, String> {
        if policies.len() > Self::POLICY_FILTER_MAX_IDS {
            return Err("dropPolicies: maximum number of policy ids (256) exceeded".into());
        }
        let mut out = self.clone();
        for &p in policies {
            if p.len() > Self::MAX_KEY_LEN {
                continue;
            }
            if let Some(inner) = out.map.remove(p) {
                dec_count(&mut out.inner_sizes, &inner.len());
                out.total_size -= inner.len();
                if let Some(neg) = out.negatives_by_policy.remove(p) {
                    out.negative_count -= neg;
                }
            }
        }
        Ok(out)
    }
}
