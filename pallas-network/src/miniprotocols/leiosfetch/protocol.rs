use std::collections::BTreeMap;

use crate::miniprotocols::Point;

/// Largest inbound Leios-fetch message accepted on this channel, in bytes.
///
/// The specification sets no limit yet; this one holds the transactions of an
/// endorser block at the largest total size CIP-0164 analyses (12 MB), with
/// room to spare.
pub const MESSAGE_SIZE_LIMIT: usize = 16_777_216;

/// A transaction-subset selector for Leios-fetch block-txs requests.
///
/// Each key indexes a 64-transaction window (window `n` covers txs
/// `64*n .. 64*n+63`); each set bit in the `u64` value selects a transaction
/// within that window, most-significant bit first (tx 0 → bit 63).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bitmaps(pub BTreeMap<u16, u64>);

impl Bitmaps {
    /// Selects the first `count` transactions of an endorser block (`0..count`).
    ///
    /// Transactions are addressed in 64-tx windows, most-significant bit first.
    /// `count == 0` produces an empty map.
    pub fn all(count: usize) -> Self {
        let mut m = BTreeMap::new();
        let mut remaining = count;
        let mut window = 0u16;
        while remaining > 0 {
            let bits = remaining.min(64);
            // Top `bits` bits set (MSB-first: tx 0 of the window is bit 63).
            let mask = if bits == 64 {
                u64::MAX
            } else {
                !((1u64 << (64 - bits)) - 1)
            };
            m.insert(window, mask);
            remaining -= bits;
            window += 1;
        }
        Bitmaps(m)
    }

    /// Selects the transactions at the given sequence indices within an endorser
    /// block, using the same MSB-first 64-tx window convention as [`Bitmaps::all`].
    pub fn from_indices(indices: impl IntoIterator<Item = usize>) -> Self {
        let mut m = BTreeMap::new();
        for offset in indices {
            let window = (offset / 64) as u16;
            let bit = 63 - (offset % 64);
            *m.entry(window).or_insert(0) |= 1u64 << bit;
        }
        Bitmaps(m)
    }
}

/// Leios-fetch state-machine state.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum State {
    /// Idle: client has agency and may issue a request or terminate.
    Idle,
    /// Server has agency and will deliver the requested endorser block body.
    AwaitingBlock,
    /// Server has agency and will deliver the requested transactions.
    AwaitingBlockTxs,
    /// Protocol is terminated.
    Done,
}

/// Leios-fetch protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Client → server: terminate the protocol.
    Done,
    /// Client → server: request a complete endorser block body.
    BlockRequest(Point),
    /// Server → client: endorser block body bytes exactly as received inside tag 24.
    Block(Vec<u8>),
    /// Client → server: request a subset of an endorser block's transactions.
    BlockTxsRequest(Point, Bitmaps),
    /// Server → client: requested transaction bodies, each as exact bytes from tag 24.
    BlockTxs(Vec<Vec<u8>>),
}
