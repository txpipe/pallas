use std::collections::{HashMap, VecDeque};

use pallas_validate::utils::{EraCbor, TxoRef};

const ENTRY_OVERHEAD_BYTES: usize = 64;

/// Bounded FIFO live-UTxO cache capped by approximate memory usage in bytes.
pub struct UtxoCache {
    map: HashMap<TxoRef, EraCbor>,
    order: VecDeque<TxoRef>,
    total_bytes: usize,
    max_bytes: usize,
}

impl UtxoCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            max_bytes,
        }
    }

    pub fn get(&self, key: &TxoRef) -> Option<&EraCbor> {
        self.map.get(key)
    }

    pub fn insert(&mut self, key: TxoRef, value: EraCbor) {
        if self.max_bytes == 0 {
            return;
        }
        let added = value.1.len() + ENTRY_OVERHEAD_BYTES;
        if added > self.max_bytes {
            return;
        }
        if let Some(prev) = self.map.insert(key.clone(), value) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(prev.1.len() + ENTRY_OVERHEAD_BYTES);
        }
        self.total_bytes += added;
        self.order.push_back(key);
        self.evict_if_needed();
        self.compact_if_stale();
    }

    pub fn remove(&mut self, key: &TxoRef) -> Option<EraCbor> {
        let removed = self.map.remove(key)?;
        self.total_bytes = self
            .total_bytes
            .saturating_sub(removed.1.len() + ENTRY_OVERHEAD_BYTES);
        self.compact_if_stale();
        Some(removed)
    }

    fn evict_if_needed(&mut self) {
        while self.total_bytes > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(removed.1.len() + ENTRY_OVERHEAD_BYTES);
            }
        }
    }

    fn compact_if_stale(&mut self) {
        if self.order.len() > self.map.len() * 2 + 1024 {
            let map = &self.map;
            self.order.retain(|k| map.contains_key(k));
        }
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_crypto::hash::Hash;
    use pallas_traverse::Era;

    fn txoref(b: u8, idx: u32) -> TxoRef {
        TxoRef(Hash::new([b; 32]), idx)
    }

    #[test]
    fn insert_get_remove_and_evict_by_byte_budget() {
        let entry_size = 16 + ENTRY_OVERHEAD_BYTES;
        let mut cache = UtxoCache::new(entry_size * 2);
        cache.insert(txoref(1, 0), EraCbor(Era::Conway, vec![1; 16]));
        cache.insert(txoref(2, 0), EraCbor(Era::Conway, vec![2; 16]));
        assert_eq!(cache.total_bytes(), entry_size * 2);
        assert!(cache.get(&txoref(1, 0)).is_some());

        cache.insert(txoref(3, 0), EraCbor(Era::Conway, vec![3; 16]));
        assert!(cache.get(&txoref(1, 0)).is_none());
        assert!(cache.get(&txoref(2, 0)).is_some());
        assert!(cache.get(&txoref(3, 0)).is_some());
        assert_eq!(cache.total_bytes(), entry_size * 2);

        assert!(cache.remove(&txoref(2, 0)).is_some());
        assert_eq!(cache.total_bytes(), entry_size);
    }
}
