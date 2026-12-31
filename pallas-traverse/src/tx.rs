use std::{borrow::Cow, collections::HashSet, ops::Deref};

use itertools::Itertools;
use pallas_codec::{minicbor, utils::KeepRaw};
use pallas_crypto::hash::Hash;
use pallas_primitives::{
    alonzo,
    babbage::{self, NetworkId},
    byron, conway,
};

#[cfg(feature = "dijkstra")]
use std::sync::Arc;

#[cfg(feature = "dijkstra")]
use pallas_primitives::dijkstra;

use crate::{
    Era, Error, MultiEraCert, MultiEraInput, MultiEraMeta, MultiEraOutput, MultiEraPolicyAssets,
    MultiEraProposal, MultiEraSigners, MultiEraTx, MultiEraUpdate, MultiEraWithdrawals,
    OriginalHash,
};

#[cfg(feature = "dijkstra")]
use crate::{TopLevelFacts, TopLevelPlutusData, probe};

/// The keys a transaction body may hold in each era, as the ledger's body
/// decoders define them. Conway drops the update proposal, key 6.
const SHELLEY_TX_BODY_KEYS: &[u64] = &[0, 1, 2, 3, 4, 5, 6, 7];
const ALLEGRA_TX_BODY_KEYS: &[u64] = &[0, 1, 2, 3, 4, 5, 6, 7, 8];
const MARY_TX_BODY_KEYS: &[u64] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
const ALONZO_TX_BODY_KEYS: &[u64] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 14, 15];
const BABBAGE_TX_BODY_KEYS: &[u64] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 14, 15, 16, 17, 18];
const CONWAY_TX_BODY_KEYS: &[u64] = &[
    0, 1, 2, 3, 4, 5, 7, 8, 9, 11, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
];
/// The keys of `dijkstra::TransactionBody`.
#[cfg(feature = "unstable")]
const DIJKSTRA_TX_BODY_KEYS: &[u64] = &[
    0, 1, 2, 3, 4, 5, 7, 8, 9, 11, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
];
/// The keys of `dijkstra::SubTransactionBody`.
#[cfg(feature = "unstable")]
const DIJKSTRA_SUB_TX_BODY_KEYS: &[u64] = &[
    0, 1, 3, 4, 5, 7, 8, 9, 11, 14, 15, 18, 19, 20, 21, 22, 24, 25, 26,
];

/// The keys a transaction body of `era` may hold. Byron bodies are not maps
/// and have none.
fn tx_body_keys(era: Era) -> &'static [u64] {
    match era {
        Era::Byron => &[],
        Era::Shelley => SHELLEY_TX_BODY_KEYS,
        Era::Allegra => ALLEGRA_TX_BODY_KEYS,
        Era::Mary => MARY_TX_BODY_KEYS,
        Era::Alonzo => ALONZO_TX_BODY_KEYS,
        Era::Babbage => BABBAGE_TX_BODY_KEYS,
        Era::Conway => CONWAY_TX_BODY_KEYS,
        #[cfg(feature = "unstable")]
        Era::Dijkstra => DIJKSTRA_TX_BODY_KEYS,
    }
}

/// Refuse a transaction body map, given as its CBOR, that holds a key outside
/// `allowed`, or a key twice, as the ledger's `SparseKeyed` decoding does.
fn check_body_keys(body: &[u8], allowed: &[u64]) -> Result<(), minicbor::decode::Error> {
    use minicbor::{data::Type, decode::Error as DecodeError};

    let mut d = minicbor::Decoder::new(body);
    let mut remaining = d.map()?;
    let mut seen: Vec<u64> = Vec::new();

    loop {
        match remaining {
            Some(0) => return Ok(()),
            Some(n) => remaining = Some(n - 1),
            None if d.datatype()? == Type::Break => return Ok(()),
            None => {}
        }

        let position = d.position();
        let key = d.u64()?;
        if !allowed.contains(&key) {
            return Err(
                DecodeError::message(format!("unknown transaction body key {key}")).at(position),
            );
        }
        if seen.contains(&key) {
            return Err(
                DecodeError::message(format!("repeated transaction body key {key}")).at(position),
            );
        }
        seen.push(key);
        d.skip()?;
    }
}

impl<'b> MultiEraTx<'b> {
    pub fn from_byron(tx: &'b byron::TxPayload<'b>) -> Self {
        Self::Byron(Box::new(Cow::Borrowed(tx)))
    }

    pub fn from_alonzo_compatible(tx: &'b alonzo::Tx<'b>, era: Era) -> Self {
        Self::AlonzoCompatible(Box::new(Cow::Borrowed(tx)), era)
    }

    pub fn from_babbage(tx: &'b babbage::Tx<'b>) -> Self {
        Self::Babbage(Box::new(Cow::Borrowed(tx)))
    }

    pub fn from_conway(tx: &'b conway::Tx<'b>) -> Self {
        Self::Conway(Box::new(Cow::Borrowed(tx)))
    }

    #[cfg(feature = "dijkstra")]
    pub fn from_dijkstra(tx: &'b dijkstra::Tx<'b>) -> Self {
        Self::Dijkstra(Box::new(Cow::Borrowed(tx)))
    }

    #[cfg(feature = "dijkstra")]
    pub fn from_dijkstra_sub(
        tx: &'b dijkstra::SubTransaction<'b>,
        top: &'b dijkstra::Tx<'b>,
    ) -> Self {
        let top = TopLevelFacts {
            success: MultiEraTx::from_dijkstra(top).is_valid(),
            plutus_data: TopLevelPlutusData::Borrowed(
                top.transaction_witness_set
                    .plutus_data
                    .as_ref()
                    .map(|x| x.as_ref())
                    .unwrap_or(&[]),
            ),
        };

        Self::DijkstraSub(Box::new(Cow::Borrowed(tx)), Box::new(top))
    }

    pub fn encode(&self) -> Vec<u8> {
        // to_vec is infallible
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => minicbor::to_vec(x).unwrap(),
            MultiEraTx::Babbage(x) => minicbor::to_vec(x).unwrap(),
            MultiEraTx::Byron(x) => minicbor::to_vec(x).unwrap(),
            MultiEraTx::Conway(x) => minicbor::to_vec(x).unwrap(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => minicbor::to_vec(x).unwrap(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => minicbor::to_vec(x).unwrap(),
        }
    }

    pub fn decode_for_era(era: Era, cbor: &'b [u8]) -> Result<Self, minicbor::decode::Error> {
        match era {
            Era::Byron => {
                let tx: byron::TxPayload = minicbor::decode(cbor)?;
                let tx = Box::new(Cow::Owned(tx));
                Ok(MultiEraTx::Byron(tx))
            }
            Era::Shelley | Era::Allegra | Era::Mary | Era::Alonzo => {
                let tx = minicbor::decode(cbor)?;
                let tx = Box::new(Cow::Owned(tx));
                Ok(MultiEraTx::AlonzoCompatible(tx, era))
            }
            Era::Babbage => {
                let tx = minicbor::decode(cbor)?;
                let tx = Box::new(Cow::Owned(tx));
                Ok(MultiEraTx::Babbage(tx))
            }
            Era::Conway => {
                let tx = minicbor::decode(cbor)?;
                let tx = Box::new(Cow::Owned(tx));
                Ok(MultiEraTx::Conway(tx))
            }
            // Two rules write a Dijkstra transaction. The block rule puts the
            // flag last. The mempool rule takes three elements, or four with
            // `true` third, the only value it allows.
            #[cfg(feature = "dijkstra")]
            Era::Dijkstra => match probe::tx_shape(cbor) {
                probe::TxShape::DijkstraMempool | probe::TxShape::ValidityThird => {
                    let tx: dijkstra::MempoolTransaction = minicbor::decode(cbor)?;
                    Ok(MultiEraTx::Dijkstra(Box::new(Cow::Owned(tx.into()))))
                }
                probe::TxShape::DijkstraBlock | probe::TxShape::Other => {
                    let tx: dijkstra::BlockTransaction = minicbor::decode(cbor)?;
                    Ok(MultiEraTx::Dijkstra(Box::new(Cow::Owned(tx.into()))))
                }
            },
        }
    }

    /// Try decode a transaction via every era's encoding format, starting with
    /// the most recent and returning on first success, or None if none are
    /// successful
    ///
    /// With the `dijkstra` feature, the top-level CBOR layout selects between
    /// Dijkstra and earlier eras before decoding: `[body, witnesses, aux, bool]`
    /// decodes as a Dijkstra block transaction, `[body, witnesses, aux]` as a
    /// Dijkstra mempool transaction (Shelley to Mary wrote that shape too, but
    /// pallas has no decoder for it outside Dijkstra), and `[body, witnesses,
    /// bool, aux]` goes to Conway, Babbage and Alonzo. Dijkstra's legacy
    /// mempool form `[body, witnesses, true, aux]` therefore stays with the
    /// earlier eras; use `decode_for_era` to read it as Dijkstra.
    pub fn decode(cbor: &'b [u8]) -> Result<Self, Error> {
        #[cfg(feature = "dijkstra")]
        match probe::tx_shape(cbor) {
            probe::TxShape::DijkstraBlock => {
                return match minicbor::decode::<dijkstra::BlockTransaction>(cbor) {
                    Ok(tx) => Ok(MultiEraTx::Dijkstra(Box::new(Cow::Owned(tx.into())))),
                    Err(_) => Err(Error::unknown_cbor(cbor)),
                };
            }
            probe::TxShape::DijkstraMempool => {
                return match minicbor::decode::<dijkstra::MempoolTransaction>(cbor) {
                    Ok(tx) if !tx.is_valid_supplied => {
                        Ok(MultiEraTx::Dijkstra(Box::new(Cow::Owned(tx.into()))))
                    }
                    _ => Err(Error::unknown_cbor(cbor)),
                };
            }
            probe::TxShape::ValidityThird => {}
            probe::TxShape::Other => {
                return match minicbor::decode(cbor) {
                    Ok(tx) => Ok(MultiEraTx::Byron(Box::new(Cow::Owned(tx)))),
                    Err(_) => Err(Error::unknown_cbor(cbor)),
                };
            }
        }

        if let Ok(tx) = minicbor::decode(cbor) {
            return Ok(MultiEraTx::Conway(Box::new(Cow::Owned(tx))));
        }

        if let Ok(tx) = minicbor::decode(cbor) {
            return Ok(MultiEraTx::Babbage(Box::new(Cow::Owned(tx))));
        }

        if let Ok(tx) = minicbor::decode(cbor) {
            // Shelley/Allegra/Mary/Alonzo will all decode to Alonzo
            return Ok(MultiEraTx::AlonzoCompatible(
                Box::new(Cow::Owned(tx)),
                Era::Alonzo,
            ));
        }

        if let Ok(tx) = minicbor::decode(cbor) {
            Ok(MultiEraTx::Byron(Box::new(Cow::Owned(tx))))
        } else {
            Err(Error::unknown_cbor(cbor))
        }
    }

    /// Decode like [`Self::decode_for_era`], and also refuse a transaction
    /// body that holds a key its era does not define, or a key twice, as the
    /// ledger's body decoder does.
    ///
    /// [`Self::decode_for_era`] skips an unknown body key and keeps the last
    /// value of a repeated one, so it accepts bodies the node refuses. A Byron
    /// transaction has no body map, and decodes as with
    /// [`Self::decode_for_era`].
    pub fn decode_for_era_strict(
        era: Era,
        cbor: &'b [u8],
    ) -> Result<Self, minicbor::decode::Error> {
        let tx = Self::decode_for_era(era, cbor)?;
        tx.check_body_keys()?;
        Ok(tx)
    }

    /// Decode like [`Self::decode`], and also refuse a transaction body that
    /// holds a key its era does not define, or a key twice, as the ledger's
    /// body decoder does.
    ///
    /// The eras are tried in the same order as [`Self::decode`], each with its
    /// own keys, so a Babbage transaction whose body holds a key that Conway
    /// dropped decodes as Babbage. As with [`Self::decode`], a Shelley,
    /// Allegra, Mary or Alonzo transaction decodes as Alonzo, and is checked
    /// against the Alonzo keys; [`Self::decode_for_era_strict`] checks the
    /// keys of the era it is given.
    pub fn decode_strict(cbor: &'b [u8]) -> Result<Self, Error> {
        #[cfg(feature = "unstable")]
        match probe::tx_shape(cbor) {
            probe::TxShape::DijkstraBlock => {
                return Self::decode_for_era_strict(Era::Dijkstra, cbor)
                    .map_err(Error::invalid_cbor);
            }
            probe::TxShape::DijkstraMempool
            | probe::TxShape::ValidityThird
            | probe::TxShape::Other => (),
        }

        for era in [Era::Conway, Era::Babbage, Era::Alonzo, Era::Byron] {
            if let Ok(tx) = Self::decode_for_era_strict(era, cbor) {
                return Ok(tx);
            }
        }

        // No era takes it. Name the offending key if an era takes it once the
        // keys go unchecked.
        match Self::decode(cbor)?.check_body_keys() {
            Err(err) => Err(Error::invalid_cbor(err)),
            Ok(()) => Err(Error::unknown_cbor(cbor)),
        }
    }

    /// Refuse a body that holds a key its era does not define, or a key
    /// twice. Reads the body's original bytes, which a decoded transaction
    /// keeps.
    fn check_body_keys(&self) -> Result<(), minicbor::decode::Error> {
        match self {
            MultiEraTx::Byron(_) => Ok(()),
            MultiEraTx::AlonzoCompatible(x, era) => {
                check_body_keys(x.transaction_body.raw_cbor(), tx_body_keys(*era))
            }
            MultiEraTx::Babbage(x) => {
                check_body_keys(x.transaction_body.raw_cbor(), tx_body_keys(Era::Babbage))
            }
            MultiEraTx::Conway(x) => {
                check_body_keys(x.transaction_body.raw_cbor(), tx_body_keys(Era::Conway))
            }
            #[cfg(feature = "unstable")]
            MultiEraTx::Dijkstra(x) => {
                check_body_keys(x.transaction_body.raw_cbor(), tx_body_keys(Era::Dijkstra))
            }
            #[cfg(feature = "unstable")]
            MultiEraTx::DijkstraSub(x, _) => {
                check_body_keys(x.sub_transaction_body.raw_cbor(), DIJKSTRA_SUB_TX_BODY_KEYS)
            }
        }
    }

    pub fn era(&self) -> Era {
        match self {
            MultiEraTx::AlonzoCompatible(_, era) => *era,
            MultiEraTx::Babbage(_) => Era::Babbage,
            MultiEraTx::Byron(_) => Era::Byron,
            MultiEraTx::Conway(_) => Era::Conway,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(..) | MultiEraTx::DijkstraSub(..) => Era::Dijkstra,
        }
    }

    pub fn hash(&self) -> Hash<32> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.original_hash(),
            MultiEraTx::Babbage(x) => x.transaction_body.original_hash(),
            MultiEraTx::Byron(x) => x.transaction.original_hash(),
            MultiEraTx::Conway(x) => x.transaction_body.original_hash(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.original_hash(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.original_hash(),
        }
    }

    pub fn outputs(&self) -> Vec<MultiEraOutput<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .outputs
                .iter()
                .map(|x| MultiEraOutput::from_alonzo_compatible(x, self.era()))
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .outputs
                .iter()
                .map(|keep| keep.deref())
                .map(MultiEraOutput::from_babbage)
                .collect(),
            MultiEraTx::Byron(x) => x
                .transaction
                .outputs
                .iter()
                .map(MultiEraOutput::from_byron)
                .collect(),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .outputs
                .iter()
                .map(MultiEraOutput::from_conway)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .outputs
                .iter()
                .map(MultiEraOutput::from_dijkstra)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .outputs
                .iter()
                .map(MultiEraOutput::from_dijkstra)
                .collect(),
        }
    }

    pub fn output_at(&self, index: usize) -> Option<MultiEraOutput<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .outputs
                .get(index)
                .map(|x| MultiEraOutput::from_alonzo_compatible(x, self.era())),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .outputs
                .get(index)
                .map(|keep| keep.deref())
                .map(MultiEraOutput::from_babbage),
            MultiEraTx::Byron(x) => x
                .transaction
                .outputs
                .get(index)
                .map(MultiEraOutput::from_byron),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .outputs
                .get(index)
                .map(MultiEraOutput::from_conway),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .outputs
                .get(index)
                .map(MultiEraOutput::from_dijkstra),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .outputs
                .get(index)
                .map(MultiEraOutput::from_dijkstra),
        }
    }

    /// Return the transaction inputs
    ///
    /// NOTE: It is possible for this to return duplicates before some point in the chain history. See <https://github.com/input-output-hk/cardano-ledger/commit/a342b74f5db3d3a75eae3e2abe358a169701b1e7>
    pub fn inputs(&self) -> Vec<MultiEraInput<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .inputs
                .iter()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .inputs
                .iter()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            MultiEraTx::Byron(x) => x
                .transaction
                .inputs
                .iter()
                .map(MultiEraInput::from_byron)
                .collect(),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .inputs
                .iter()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .inputs
                .iter()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .inputs
                .iter()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
        }
    }

    /// Return inputs as expected for processing
    ///
    /// To process inputs we need a set (no duplicates) and lexicographical
    /// order (hash#idx). This function will take the raw inputs and apply a
    /// sort following these requirements.
    pub fn inputs_sorted_set(&self) -> Vec<MultiEraInput<'_>> {
        let mut raw = self.inputs();
        raw.sort_by_key(|x| x.lexicographical_key());
        raw.dedup_by_key(|x| x.lexicographical_key());

        raw
    }

    pub fn mints_sorted_set(&self) -> Vec<MultiEraPolicyAssets<'_>> {
        let mut raw = self.mints();

        raw.sort_by_key(|m| *m.policy());

        raw
    }

    pub fn withdrawals_sorted_set(&self) -> Vec<(&[u8], u64)> {
        match self.withdrawals() {
            MultiEraWithdrawals::NotApplicable | MultiEraWithdrawals::Empty => {
                std::iter::empty().collect()
            }
            MultiEraWithdrawals::AlonzoCompatible(x) => x
                .iter()
                .map(|(k, v)| (k.as_slice(), *v))
                .sorted_by_key(|(k, _)| *k)
                .collect(),
            MultiEraWithdrawals::Conway(x) => x
                .iter()
                .map(|(k, v)| (k.as_slice(), *v))
                .sorted_by_key(|(k, _)| *k)
                .collect(),
        }
    }

    /// Return the transaction reference inputs
    ///
    /// NOTE: It is possible for this to return duplicates. See
    /// <https://github.com/input-output-hk/cardano-ledger/commit/a342b74f5db3d3a75eae3e2abe358a169701b1e7>
    pub fn reference_inputs(&self) -> Vec<MultiEraInput<'_>> {
        match self {
            MultiEraTx::Conway(x) => x
                .transaction_body
                .reference_inputs
                .iter()
                .flatten()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .reference_inputs
                .iter()
                .flatten()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .reference_inputs
                .iter()
                .flatten()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .reference_inputs
                .iter()
                .flatten()
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            // No era before Babbage has a reference inputs field.
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) => vec![],
        }
    }

    pub fn certs(&self) -> Vec<MultiEraCert<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .certificates
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| MultiEraCert::AlonzoCompatible(Box::new(Cow::Borrowed(c))))
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .certificates
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| MultiEraCert::AlonzoCompatible(Box::new(Cow::Borrowed(c))))
                .collect(),
            MultiEraTx::Byron(_) => vec![],
            MultiEraTx::Conway(x) => x
                .transaction_body
                .certificates
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| MultiEraCert::Conway(Box::new(Cow::Borrowed(c))))
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .certificates
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| MultiEraCert::Dijkstra(Box::new(Cow::Borrowed(c))))
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .certificates
                .iter()
                .flat_map(|c| c.iter())
                .map(|c| MultiEraCert::Dijkstra(Box::new(Cow::Borrowed(c))))
                .collect(),
        }
    }

    pub fn update(&self) -> Option<MultiEraUpdate<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .update
                .as_ref()
                .map(MultiEraUpdate::from_alonzo_compatible),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .update
                .as_ref()
                .map(MultiEraUpdate::from_babbage),
            MultiEraTx::Byron(_) => None,
            // Conway and later carry parameter changes as governance actions, not as a
            // body field.
            MultiEraTx::Conway(_) => None,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(..) | MultiEraTx::DijkstraSub(..) => None,
        }
    }

    pub fn mints(&self) -> Vec<MultiEraPolicyAssets<'_>> {
        match self {
            MultiEraTx::Byron(_) => vec![],
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .mint
                .iter()
                .flat_map(|x| x.iter())
                .map(|(k, v)| MultiEraPolicyAssets::AlonzoCompatibleMint(k, v))
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .mint
                .iter()
                .flat_map(|x| x.iter())
                .map(|(k, v)| MultiEraPolicyAssets::AlonzoCompatibleMint(k, v))
                .collect(),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .mint
                .iter()
                .flat_map(|x| x.iter())
                .map(|(k, v)| MultiEraPolicyAssets::ConwayMint(k, v))
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .mint
                .iter()
                .flat_map(|x| x.iter())
                .map(|(k, v)| MultiEraPolicyAssets::ConwayMint(k, v))
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .mint
                .iter()
                .flat_map(|x| x.iter())
                .map(|(k, v)| MultiEraPolicyAssets::ConwayMint(k, v))
                .collect(),
        }
    }

    /// Return the transaction collateral inputs
    ///
    /// NOTE: It is possible for this to return duplicates. See
    /// <https://github.com/input-output-hk/cardano-ledger/commit/a342b74f5db3d3a75eae3e2abe358a169701b1e7>
    pub fn collateral(&self) -> Vec<MultiEraInput<'_>> {
        match self {
            MultiEraTx::Byron(_) => vec![],
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .collateral
                .iter()
                .flat_map(|x| x.iter())
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .collateral
                .iter()
                .flat_map(|x| x.iter())
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .collateral
                .iter()
                .flat_map(|x| x.iter())
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .collateral
                .iter()
                .flat_map(|x| x.iter())
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            // A sub transaction body has no key 13. The enclosing body puts up
            // the collateral for the whole transaction.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => vec![],
        }
    }

    pub fn collateral_return(&self) -> Option<MultiEraOutput<'_>> {
        match self {
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .collateral_return
                .as_deref()
                .map(MultiEraOutput::from_babbage),
            MultiEraTx::Conway(x) => x
                .transaction_body
                .collateral_return
                .as_ref()
                .map(MultiEraOutput::from_conway),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .collateral_return
                .as_ref()
                .map(MultiEraOutput::from_dijkstra),
            // A sub transaction body has no key 16, since it puts up no
            // collateral to return.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => None,
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) => None,
        }
    }

    pub fn total_collateral(&self) -> Option<u64> {
        match self {
            MultiEraTx::Babbage(x) => x.transaction_body.total_collateral,
            MultiEraTx::Conway(x) => x.transaction_body.total_collateral,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.total_collateral,
            // A sub transaction body has no key 17, for the same reason it has
            // no key 13.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => None,
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) => None,
        }
    }

    pub fn gov_proposals(&self) -> Vec<MultiEraProposal<'_>> {
        match self {
            MultiEraTx::Conway(x) => x
                .transaction_body
                .proposal_procedures
                .iter()
                .flatten()
                .map(MultiEraProposal::from_conway)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .proposal_procedures
                .iter()
                .flatten()
                .map(MultiEraProposal::from_dijkstra)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .proposal_procedures
                .iter()
                .flatten()
                .map(MultiEraProposal::from_dijkstra)
                .collect(),
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) | MultiEraTx::Babbage(_) => {
                vec![]
            }
        }
    }

    /// Returns the list of inputs consumed by the Tx
    ///
    /// Helper method to abstract the logic of which inputs are consumed
    /// depending on the validity of the Tx. If the Tx is valid, this method
    /// will return the list of inputs. If the tx is invalid, it will return the
    /// collateral.
    pub fn consumes(&self) -> Vec<MultiEraInput<'_>> {
        let consumed = match self.is_valid() {
            true => self.inputs(),
            false => self.collateral(),
        };

        let mut unique_consumed = HashSet::new();

        consumed
            .into_iter()
            .filter(|i| unique_consumed.insert(i.output_ref()))
            .collect()
    }

    /// Returns a list of tuples of the outputs produced by the Tx with their
    /// indexes
    ///
    /// Helper method to abstract the logic of which outputs are produced
    /// depending on the validity of the Tx. If the Tx is valid, this method
    /// will return the list of outputs. If the Tx is invalid it will return the
    /// collateral return if one is present or an empty list if not. Note that
    /// the collateral return output index is defined as the next available
    /// index after the txouts (Babbage spec, ch 4).
    pub fn produces(&self) -> Vec<(usize, MultiEraOutput<'_>)> {
        match self.is_valid() {
            true => self.outputs().into_iter().enumerate().collect(),
            false => self
                .collateral_return()
                .into_iter()
                .map(|txo| (self.outputs().len(), txo))
                .collect(),
        }
    }

    /// Returns the *produced* output at the given index if one exists
    ///
    /// If the transaction is valid the outputs are produced, otherwise the
    /// collateral return output is produced at index |outputs.len()| if one is
    /// present. This function gets the *produced* output for an index if one
    /// exists. It behaves exactly as `outputs_at` for valid transactions, but
    /// for invalid transactions it returns None except for if the index points
    /// to the collateral-return output and one is present in the transaction,
    /// in which case it returns the collateral-return output.
    pub fn produces_at(&self, index: usize) -> Option<MultiEraOutput<'_>> {
        match self.is_valid() {
            true => self.output_at(index),
            false => {
                if index == self.outputs().len() {
                    self.collateral_return()
                } else {
                    None
                }
            }
        }
    }

    /// Returns the list of UTxO required by the Tx
    ///
    /// Helper method to yield all of the UTxO that the Tx requires in order to
    /// be fulfilled. This includes normal inputs, reference inputs and
    /// collateral, and then the inputs and reference inputs of each Dijkstra
    /// sub transaction.
    ///
    /// NOTE: It is possible for this to return duplicates, such as a spent
    /// input that is also collateral, or an input that both a sub transaction
    /// and its parent list.
    pub fn requires(&self) -> Vec<MultiEraInput<'_>> {
        [
            self.inputs(),
            self.reference_inputs(),
            self.collateral(),
            self.sub_transaction_requires(),
        ]
        .concat()
    }

    /// Inputs and reference inputs of each Dijkstra sub transaction.
    fn sub_transaction_requires(&self) -> Vec<MultiEraInput<'_>> {
        match self {
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .sub_transactions
                .iter()
                .flatten()
                .map(|sub| &sub.sub_transaction_body)
                .flat_map(|body| {
                    body.inputs
                        .iter()
                        .chain(body.reference_inputs.iter().flatten())
                })
                .map(MultiEraInput::from_alonzo_compatible)
                .collect(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => vec![],
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => vec![],
        }
    }

    pub fn withdrawals(&self) -> MultiEraWithdrawals<'_> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => match &x.transaction_body.withdrawals {
                Some(x) => MultiEraWithdrawals::AlonzoCompatible(x),
                None => MultiEraWithdrawals::Empty,
            },
            MultiEraTx::Babbage(x) => match &x.transaction_body.withdrawals {
                Some(x) => MultiEraWithdrawals::AlonzoCompatible(x),
                None => MultiEraWithdrawals::Empty,
            },
            MultiEraTx::Byron(_) => MultiEraWithdrawals::NotApplicable,
            MultiEraTx::Conway(x) => match &x.transaction_body.withdrawals {
                Some(x) => MultiEraWithdrawals::Conway(x),
                None => MultiEraWithdrawals::Empty,
            },
            // `dijkstra::Withdrawals` is a re-export of Conway's.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => match &x.transaction_body.withdrawals {
                Some(x) => MultiEraWithdrawals::Conway(x),
                None => MultiEraWithdrawals::Empty,
            },
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => match &x.sub_transaction_body.withdrawals {
                Some(x) => MultiEraWithdrawals::Conway(x),
                None => MultiEraWithdrawals::Empty,
            },
        }
    }

    pub fn fee(&self) -> Option<u64> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => Some(x.transaction_body.fee),
            MultiEraTx::Babbage(x) => Some(x.transaction_body.fee),
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => Some(x.transaction_body.fee),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => Some(x.transaction_body.fee),
            // A sub transaction body has no key 2. The enclosing body carries
            // the one fee the whole transaction pays.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => None,
        }
    }

    pub fn ttl(&self) -> Option<u64> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.ttl,
            MultiEraTx::Babbage(x) => x.transaction_body.ttl,
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => x.transaction_body.ttl,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.ttl,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.ttl,
        }
    }

    /// Returns the fee or attempts to compute it
    ///
    /// If the fee is available as part of the tx data (post-byron), this
    /// function will return the existing value. For byron txs, this method
    /// attempts to compute the value by using the linear fee policy. A Dijkstra
    /// sub transaction pays nothing of its own, so it reports zero and the fee
    /// of the transaction carrying it is the one the ledger charges.
    #[cfg(feature = "dijkstra")]
    pub fn fee_or_compute(&self) -> u64 {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.fee,
            MultiEraTx::Babbage(x) => x.transaction_body.fee,
            MultiEraTx::Byron(x) => crate::fees::compute_byron_fee(x, None),
            MultiEraTx::Conway(x) => x.transaction_body.fee,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.fee,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(..) => 0,
        }
    }

    pub(crate) fn aux_data(&self) -> Option<&KeepRaw<'_, alonzo::AuxiliaryData>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => match &x.auxiliary_data {
                pallas_codec::utils::Nullable::Some(x) => Some(x),
                pallas_codec::utils::Nullable::Null => None,
                pallas_codec::utils::Nullable::Undefined => None,
            },
            MultiEraTx::Babbage(x) => match &x.auxiliary_data {
                pallas_codec::utils::Nullable::Some(x) => Some(x),
                pallas_codec::utils::Nullable::Null => None,
                pallas_codec::utils::Nullable::Undefined => None,
            },
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => match &x.auxiliary_data {
                pallas_codec::utils::Nullable::Some(x) => Some(x),
                pallas_codec::utils::Nullable::Null => None,
                pallas_codec::utils::Nullable::Undefined => None,
            },
            // Both Dijkstra shapes carry this era's auxiliary data type, which
            // `dijkstra_aux_data` reads.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(..) | MultiEraTx::DijkstraSub(..) => None,
        }
    }

    #[cfg(feature = "dijkstra")]
    pub(crate) fn dijkstra_aux_data(&self) -> Option<&KeepRaw<'_, dijkstra::AuxiliaryData>> {
        let aux = match self {
            MultiEraTx::Dijkstra(x) => &x.auxiliary_data,
            MultiEraTx::DijkstraSub(x, _) => &x.auxiliary_data,
            _ => return None,
        };

        match aux {
            pallas_codec::utils::Nullable::Some(x) => Some(x),
            pallas_codec::utils::Nullable::Null => None,
            pallas_codec::utils::Nullable::Undefined => None,
        }
    }

    pub fn metadata(&self) -> MultiEraMeta<'_> {
        #[cfg(feature = "dijkstra")]
        if matches!(self, MultiEraTx::Dijkstra(..) | MultiEraTx::DijkstraSub(..)) {
            return match self.dijkstra_aux_data() {
                Some(x) => match x.deref() {
                    dijkstra::AuxiliaryData::Shelley(x) => MultiEraMeta::AlonzoCompatible(x),
                    dijkstra::AuxiliaryData::ShelleyMa(x) => {
                        MultiEraMeta::AlonzoCompatible(&x.transaction_metadata)
                    }
                    dijkstra::AuxiliaryData::PostAlonzo(x) => x
                        .metadata
                        .as_ref()
                        .map(MultiEraMeta::AlonzoCompatible)
                        .unwrap_or_default(),
                },
                None => MultiEraMeta::Empty,
            };
        }

        match self.aux_data() {
            Some(x) => match x.deref() {
                alonzo::AuxiliaryData::Shelley(x) => MultiEraMeta::AlonzoCompatible(x),
                alonzo::AuxiliaryData::ShelleyMa(x) => {
                    MultiEraMeta::AlonzoCompatible(&x.transaction_metadata)
                }
                alonzo::AuxiliaryData::PostAlonzo(x) => x
                    .metadata
                    .as_ref()
                    .map(MultiEraMeta::AlonzoCompatible)
                    .unwrap_or_default(),
            },
            None => MultiEraMeta::Empty,
        }
    }

    pub fn required_signers(&self) -> MultiEraSigners<'_> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .required_signers
                .as_ref()
                .map(MultiEraSigners::AlonzoCompatible)
                .unwrap_or_default(),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .required_signers
                .as_ref()
                .map(MultiEraSigners::AlonzoCompatible)
                .unwrap_or_default(),
            MultiEraTx::Byron(_) => MultiEraSigners::NotApplicable,
            MultiEraTx::Conway(x) => x
                .transaction_body
                .required_signers
                .as_ref()
                .map(|x| MultiEraSigners::AlonzoCompatible(x.deref()))
                .unwrap_or_default(),
            // Dijkstra's key 14 is `guards`, either a set of key hashes or a set of
            // credentials, and the `AlonzoCompatible` variant holds key hashes alone.
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .guards
                .as_ref()
                .map(MultiEraSigners::Dijkstra)
                .unwrap_or_default(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .guards
                .as_ref()
                .map(MultiEraSigners::Dijkstra)
                .unwrap_or_default(),
        }
    }

    pub fn validity_start(&self) -> Option<u64> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.validity_interval_start,
            MultiEraTx::Babbage(x) => x.transaction_body.validity_interval_start,
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => x.transaction_body.validity_interval_start,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.validity_interval_start,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.validity_interval_start,
        }
    }

    pub fn network_id(&self) -> Option<NetworkId> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.network_id,
            MultiEraTx::Babbage(x) => x.transaction_body.network_id,
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => x.transaction_body.network_id,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.network_id,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.network_id,
        }
    }

    /// Returns whether the transaction has auxiliary data.
    pub fn has_aux_data(&self) -> bool {
        #[cfg(feature = "dijkstra")]
        if matches!(self, MultiEraTx::Dijkstra(..) | MultiEraTx::DijkstraSub(..)) {
            return self.dijkstra_aux_data().is_some();
        }

        self.aux_data().is_some()
    }

    /// Returns the auxiliary data hash at body key 7.
    pub fn auxiliary_data_hash(&self) -> Option<&[u8]> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x
                .transaction_body
                .auxiliary_data_hash
                .as_ref()
                .map(|x| x.as_slice()),
            MultiEraTx::Babbage(x) => x
                .transaction_body
                .auxiliary_data_hash
                .as_ref()
                .map(|x| x.as_slice()),
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => x
                .transaction_body
                .auxiliary_data_hash
                .as_ref()
                .map(|x| x.as_slice()),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .auxiliary_data_hash
                .as_ref()
                .map(|x| x.as_slice()),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x
                .sub_transaction_body
                .auxiliary_data_hash
                .as_ref()
                .map(|x| x.as_slice()),
        }
    }

    /// Returns the script data hash at body key 11.
    pub fn script_data_hash(&self) -> Option<&Hash<32>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.transaction_body.script_data_hash.as_ref(),
            MultiEraTx::Babbage(x) => x.transaction_body.script_data_hash.as_ref(),
            MultiEraTx::Byron(_) => None,
            MultiEraTx::Conway(x) => x.transaction_body.script_data_hash.as_ref(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.script_data_hash.as_ref(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.script_data_hash.as_ref(),
        }
    }

    /// Returns the current treasury value at body key 21.
    pub fn treasury_value(&self) -> Option<u64> {
        match self {
            MultiEraTx::Conway(x) => x.transaction_body.treasury_value,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.treasury_value,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.treasury_value,
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) | MultiEraTx::Babbage(_) => {
                None
            }
        }
    }

    /// Returns the treasury donation at body key 22.
    pub fn donation(&self) -> Option<u64> {
        match self {
            MultiEraTx::Conway(x) => x.transaction_body.donation.as_ref().map(u64::from),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.donation.as_ref().map(u64::from),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => {
                x.sub_transaction_body.donation.as_ref().map(u64::from)
            }
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) | MultiEraTx::Babbage(_) => {
                None
            }
        }
    }

    /// Returns the producer's verdict on the transaction, which for a sub
    /// transaction is the verdict on the transaction whose body lists it. A
    /// Dijkstra transaction read in the mempool form carries no verdict and is
    /// reported valid.
    pub fn is_valid(&self) -> bool {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => x.success,
            MultiEraTx::Babbage(x) => x.success,
            MultiEraTx::Byron(_) => true,
            MultiEraTx::Conway(x) => x.success,
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => match x.form {
                dijkstra::TxForm::Block { success } => success,
                // TODO: a Dijkstra mempool transaction is reported valid,
                // which may be wrong. The node admits a phase 2 invalid
                // transaction from a remote peer with its flag set to false,
                // so its collateral is collected, but CIP-0167 removed the
                // flag from the mempool encoding, so LocalTxMonitor serves
                // such a transaction without its verdict. Valid is the
                // ledger's reading of a flagless transaction and the only
                // answer the bytes allow. The verdict shows up once the
                // transaction is in an endorser block or a ranking block.
                // Drop this assumption if N2C ever exposes the node's
                // verdict on mempool transactions; nothing plans it yet.
                dijkstra::TxForm::Mempool => true,
            },
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(_, top) => top.success,
        }
    }

    /// Returns the voting procedures at body key 19, whose type Conway and
    /// Dijkstra share, so one return type serves both eras.
    pub fn voting_procedures(&self) -> Option<&conway::VotingProcedures> {
        match self {
            MultiEraTx::Conway(x) => x.transaction_body.voting_procedures.as_ref(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::Dijkstra(x) => x.transaction_body.voting_procedures.as_ref(),
            #[cfg(feature = "dijkstra")]
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.voting_procedures.as_ref(),
            MultiEraTx::Byron(_) | MultiEraTx::AlonzoCompatible(..) | MultiEraTx::Babbage(_) => {
                None
            }
        }
    }

    /// Returns the guards required of the top level transaction at body key 24.
    #[cfg(feature = "dijkstra")]
    pub fn required_top_level_guards(&self) -> Option<&dijkstra::RequiredTopLevelGuards> {
        match self {
            MultiEraTx::Dijkstra(x) => x.transaction_body.required_top_level_guards.as_ref(),
            MultiEraTx::DijkstraSub(x, _) => {
                x.sub_transaction_body.required_top_level_guards.as_ref()
            }
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => None,
        }
    }

    /// Returns the deposits into reward accounts at body key 25.
    #[cfg(feature = "dijkstra")]
    pub fn direct_deposits(&self) -> Option<&dijkstra::DirectDeposits> {
        match self {
            MultiEraTx::Dijkstra(x) => x.transaction_body.direct_deposits.as_ref(),
            MultiEraTx::DijkstraSub(x, _) => x.sub_transaction_body.direct_deposits.as_ref(),
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => None,
        }
    }

    /// Returns the reward account balance intervals at body key 26.
    #[cfg(feature = "dijkstra")]
    pub fn account_balance_intervals(&self) -> Option<&dijkstra::AccountBalanceIntervals> {
        match self {
            MultiEraTx::Dijkstra(x) => x.transaction_body.account_balance_intervals.as_ref(),
            MultiEraTx::DijkstraSub(x, _) => {
                x.sub_transaction_body.account_balance_intervals.as_ref()
            }
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => None,
        }
    }

    /// Returns the starting reward account balance intervals at body key 27.
    #[cfg(feature = "dijkstra")]
    pub fn starting_account_balance_intervals(
        &self,
    ) -> Option<&dijkstra::StartingAccountBalanceIntervals> {
        match self {
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .starting_account_balance_intervals
                .as_ref(),
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_)
            | MultiEraTx::DijkstraSub(..) => None,
        }
    }

    /// Returns the sub transactions at body key 23, each read as a transaction
    /// of its own. Empty for every era before Dijkstra, none of which has the
    /// field, and empty for a sub transaction, whose own body has no key 23.
    #[cfg(feature = "dijkstra")]
    pub fn sub_transactions(&self) -> Vec<MultiEraTx<'_>> {
        match self {
            MultiEraTx::Dijkstra(x) => x
                .transaction_body
                .sub_transactions
                .iter()
                .flat_map(|subs| subs.iter())
                .map(|sub| MultiEraTx::from_dijkstra_sub(sub, x))
                .collect(),
            // The rule admits no nesting, so a sub transaction carries none.
            MultiEraTx::DijkstraSub(..) => vec![],
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => vec![],
        }
    }

    /// Consumes the transaction and returns the sub transactions at body key
    /// 23, each read as a transaction of its own. Empty for eras before
    /// Dijkstra and for a sub transaction.
    #[cfg(feature = "dijkstra")]
    pub fn into_sub_transactions(self) -> Vec<MultiEraTx<'b>> {
        let success = self.is_valid();
        match self {
            MultiEraTx::Dijkstra(x) => match *x {
                Cow::Borrowed(top) => top
                    .transaction_body
                    .sub_transactions
                    .iter()
                    .flat_map(|subs| subs.iter())
                    .map(|sub| MultiEraTx::from_dijkstra_sub(sub, top))
                    .collect(),
                Cow::Owned(top) => {
                    let Some(subs) = top.transaction_body.unwrap().sub_transactions else {
                        return vec![];
                    };
                    let plutus_data = match top.transaction_witness_set.unwrap().plutus_data {
                        Some(data) => {
                            TopLevelPlutusData::Shared(Arc::from(data.unwrap().into_vec()))
                        }
                        None => TopLevelPlutusData::Borrowed(&[]),
                    };
                    subs.into_vec()
                        .into_iter()
                        .map(|sub| {
                            let top = TopLevelFacts {
                                success,
                                plutus_data: plutus_data.clone(),
                            };
                            MultiEraTx::DijkstraSub(Box::new(Cow::Owned(sub)), Box::new(top))
                        })
                        .collect()
                }
            },
            MultiEraTx::DijkstraSub(..) => vec![],
            MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_) => vec![],
        }
    }

    pub fn as_babbage(&self) -> Option<&babbage::Tx<'_>> {
        match self {
            MultiEraTx::Babbage(x) => Some(x),
            _ => None,
        }
    }

    pub fn as_alonzo(&self) -> Option<&alonzo::Tx<'_>> {
        match self {
            MultiEraTx::AlonzoCompatible(x, _) => Some(x),
            _ => None,
        }
    }

    pub fn as_byron(&self) -> Option<&byron::TxPayload<'_>> {
        match self {
            MultiEraTx::Byron(x) => Some(x),
            _ => None,
        }
    }

    pub fn as_conway(&self) -> Option<&conway::Tx<'_>> {
        match self {
            MultiEraTx::Conway(x) => Some(x),
            _ => None,
        }
    }

    #[cfg(feature = "dijkstra")]
    pub fn as_dijkstra(&self) -> Option<&dijkstra::Tx<'_>> {
        match self {
            MultiEraTx::Dijkstra(x) => Some(x),
            _ => None,
        }
    }

    /// A Dijkstra sub transaction reports the Dijkstra era but is not a
    /// `dijkstra::Tx`, so `as_dijkstra` returns nothing for one and this
    /// method is how a caller reaches it.
    #[cfg(feature = "dijkstra")]
    pub fn as_dijkstra_sub(&self) -> Option<&dijkstra::SubTransaction<'_>> {
        match self {
            MultiEraTx::DijkstraSub(x, _) => Some(x),
            _ => None,
        }
    }
}

#[cfg(all(test, feature = "dijkstra"))]
mod tests {
    use super::*;
    use crate::{MultiEraBlock, testing};
    use pallas_crypto::hash::Hasher;

    fn fixture_tx(block_str: &str) -> Vec<u8> {
        let cbor = hex::decode(block_str).unwrap();
        let block = MultiEraBlock::decode(&cbor).unwrap();
        block.txs().first().unwrap().encode()
    }

    #[test]
    fn a_dijkstra_mempool_transaction_decodes() {
        let cbor = testing::dijkstra_mempool_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
        );

        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the three element form must decode");

        assert_eq!(tx.era(), Era::Dijkstra);
        assert!(
            tx.is_valid(),
            "a submitted transaction asserts its validity"
        );
        assert_eq!(tx.inputs().len(), 1);
        assert_eq!(tx.fee(), Some(1_000));
    }

    #[test]
    fn a_dijkstra_block_transaction_still_decodes_and_keeps_its_flag() {
        for valid in [true, false] {
            let cbor = testing::dijkstra_block_tx(
                &testing::minimal_body(),
                &testing::empty_witness_set(),
                None,
                valid,
            );

            let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
                .expect("the four element form must decode");

            assert_eq!(tx.era(), Era::Dijkstra);
            assert_eq!(
                tx.is_valid(),
                valid,
                "the producer's verdict must be read, not assumed"
            );
        }
    }

    #[test]
    fn every_transaction_lands_in_the_era_its_shape_names() {
        let block = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        assert_eq!(MultiEraTx::decode(&block).unwrap().era(), Era::Dijkstra);

        let mempool = testing::dijkstra_mempool_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
        );
        assert_eq!(MultiEraTx::decode(&mempool).unwrap().era(), Era::Dijkstra);
        assert_eq!(
            MultiEraTx::decode_for_era(Era::Dijkstra, &mempool)
                .unwrap()
                .era(),
            Era::Dijkstra
        );

        let conway = testing::conway_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        assert_eq!(MultiEraTx::decode(&conway).unwrap().era(), Era::Conway);

        assert_eq!(
            MultiEraTx::decode(&fixture_tx(include_str!("../../test_data/dijkstra3.block")))
                .unwrap()
                .era(),
            Era::Dijkstra
        );
        assert_eq!(
            MultiEraTx::decode(&fixture_tx(include_str!("../../test_data/conway1.block")))
                .unwrap()
                .era(),
            Era::Conway
        );
    }

    #[test]
    fn the_block_form_decodes_for_its_own_era_alone() {
        let dijkstra = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        assert!(
            MultiEraTx::decode_for_era(Era::Conway, &dijkstra).is_err(),
            "a Dijkstra block transaction must not decode as Conway"
        );

        let valid = testing::conway_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        assert!(
            MultiEraTx::decode_for_era(Era::Dijkstra, &valid).is_ok(),
            "the flag-third form with `true` is a legal Dijkstra mempool transaction"
        );

        let invalid = testing::conway_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            false,
        );
        assert!(
            MultiEraTx::decode_for_era(Era::Dijkstra, &invalid).is_err(),
            "the mempool rule allows no verdict but `true`"
        );
    }

    #[test]
    fn a_transaction_with_no_voting_procedures_says_so() {
        let cbor = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        assert!(tx.voting_procedures().is_none());
    }

    #[test]
    fn a_transaction_without_account_fields_reports_none() {
        let dijkstra = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let conway = testing::conway_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );

        for (era, cbor) in [(Era::Dijkstra, dijkstra), (Era::Conway, conway)] {
            let tx = MultiEraTx::decode_for_era(era, &cbor).unwrap();
            assert_eq!(
                (tx.direct_deposits(), tx.account_balance_intervals()),
                (None, None),
                "a {era:?} body without keys 25 and 26 reports neither"
            );
            assert_eq!(
                tx.starting_account_balance_intervals(),
                None,
                "a {era:?} body without key 27 reports no starting balance intervals"
            );
        }
    }

    #[test]
    fn only_the_top_level_body_reports_starting_balance_intervals() {
        let sub = testing::sub_body_with_account_fields(&[0xe2; 29], 12);
        let cbor = testing::dijkstra_block_tx(
            &testing::body_with_starting_balance_interval(&[0xe1; 29], 27, &[&sub]),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();

        assert_eq!(
            tx.starting_account_balance_intervals().cloned(),
            Some(dijkstra::StartingAccountBalanceIntervals::from([(
                [0xe1; 29].to_vec().into(),
                dijkstra::AccountBalanceInterval::Exact(27),
            )])),
            "the transaction reports key 27 of its own body"
        );

        let subs = tx.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");
        assert_eq!(
            sub.starting_account_balance_intervals(),
            None,
            "a sub transaction body has no key 27, so the sub transaction reports none"
        );
    }

    #[test]
    fn each_transaction_reports_the_account_fields_of_its_own_body() {
        let sub = testing::sub_body_with_account_fields(&[0xe2; 29], 12);
        let cbor = testing::dijkstra_block_tx(
            &testing::body_with_account_fields(&[0xe1; 29], 7, &[&sub]),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        let subs = tx.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");

        let read = |tx: &MultiEraTx| {
            (
                tx.direct_deposits().cloned(),
                tx.account_balance_intervals().cloned(),
            )
        };
        let written = |account: [u8; 29], coin: u64| {
            (
                Some(dijkstra::DirectDeposits::from([(
                    account.to_vec().into(),
                    coin,
                )])),
                Some(dijkstra::AccountBalanceIntervals::from([(
                    account.to_vec().into(),
                    dijkstra::AccountBalanceInterval::Exact(coin),
                )])),
            )
        };

        assert_eq!(
            read(&tx),
            written([0xe1; 29], 7),
            "the transaction reports keys 25 and 26 of its own body"
        );
        assert_eq!(
            read(sub),
            written([0xe2; 29], 12),
            "the sub transaction reports keys 25 and 26 of the sub body, not of the body carrying it"
        );
    }

    #[test]
    fn each_transaction_reports_the_required_top_level_guards_of_its_own_body() {
        let cbor = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        assert_eq!(
            tx.required_top_level_guards(),
            None,
            "a body without key 24 reports no guards"
        );

        let sub_with_guard =
            testing::sub_body_with_required_top_level_guard((1, &[0xa2; 28]), Some(42));
        let sub_without_guard = testing::sub_body_with_account_fields(&[0xe2; 29], 12);
        let cbor = testing::dijkstra_block_tx(
            &testing::body_with_required_top_level_guard(
                (0, &[0xa1; 28]),
                None,
                &[&sub_with_guard, &sub_without_guard],
            ),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        assert_eq!(
            tx.required_top_level_guards().cloned(),
            Some(dijkstra::RequiredTopLevelGuards::from([(
                dijkstra::StakeCredential::AddrKeyhash(Hash::new([0xa1; 28])),
                pallas_codec::utils::Nullable::Null,
            )])),
            "the transaction reports key 24 of its own body"
        );

        let subs = tx.sub_transactions();
        assert_eq!(subs.len(), 2, "body key 23 holds two sub transactions");
        assert_eq!(
            subs[0].required_top_level_guards().cloned(),
            Some(dijkstra::RequiredTopLevelGuards::from([(
                dijkstra::StakeCredential::ScriptHash(Hash::new([0xa2; 28])),
                pallas_codec::utils::Nullable::Some(dijkstra::PlutusData::BigInt(
                    pallas_primitives::BigInt::Int(42.into())
                )),
            )])),
            "the sub transaction reports key 24 of the sub body, not of the body carrying it"
        );
        assert_eq!(
            subs[1].required_top_level_guards(),
            None,
            "a sub body without key 24 reports no guards"
        );
    }

    /// Keys 7, 11, 21 and 22 of a transaction and whether it has auxiliary data.
    type HashesAndTreasury = (
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        Option<u64>,
        Option<u64>,
        bool,
    );

    /// Reads keys 7, 11, 21 and 22 and the auxiliary data presence of a transaction.
    fn read_hashes_and_treasury(tx: &MultiEraTx) -> HashesAndTreasury {
        (
            tx.auxiliary_data_hash().map(|x| x.to_vec()),
            tx.script_data_hash().map(|x| x.to_vec()),
            tx.treasury_value(),
            tx.donation(),
            tx.has_aux_data(),
        )
    }

    #[test]
    fn a_transaction_without_hashes_or_treasury_fields_reports_none() {
        let dijkstra = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let conway = testing::conway_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );

        for (era, cbor) in [(Era::Dijkstra, dijkstra), (Era::Conway, conway)] {
            let tx = MultiEraTx::decode_for_era(era, &cbor).unwrap();
            assert_eq!(
                read_hashes_and_treasury(&tx),
                (None, None, None, None, false),
                "a {era:?} body without keys 7, 11, 21 and 22 and with nil auxiliary data reports none of them"
            );
        }
    }

    #[test]
    fn each_transaction_reports_the_hashes_and_treasury_fields_of_its_own_body() {
        let aux = testing::post_alonzo_aux_data(&testing::native_script_pubkey(1), None);
        let sub = testing::sub_body_with_hashes_and_treasury(5);
        let dijkstra = testing::dijkstra_block_tx(
            &testing::body_with_hashes_and_treasury(3, &[&sub]),
            &testing::empty_witness_set(),
            Some(&aux),
            true,
        );
        let conway = testing::conway_tx(
            &testing::body_with_hashes_and_treasury(4, &[]),
            &testing::empty_witness_set(),
            Some(&aux),
            true,
        );

        let written = |fill: u8, aux: bool| {
            let (aux_hash, script_hash, treasury, donation) = testing::hashes_and_treasury(fill);
            (
                Some(aux_hash.to_vec()),
                Some(script_hash.to_vec()),
                Some(treasury),
                Some(donation),
                aux,
            )
        };

        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &dijkstra).unwrap();
        assert_eq!(
            read_hashes_and_treasury(&tx),
            written(3, true),
            "a Dijkstra transaction reports keys 7, 11, 21 and 22 of its own body and its auxiliary data"
        );

        let subs = tx.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");
        assert_eq!(
            read_hashes_and_treasury(sub),
            written(5, false),
            "the sub transaction reports keys 7, 11, 21 and 22 of the sub body, and its own nil auxiliary data"
        );

        let tx = MultiEraTx::decode_for_era(Era::Conway, &conway).unwrap();
        assert_eq!(
            read_hashes_and_treasury(&tx),
            written(4, true),
            "a Conway transaction reports keys 7, 11, 21 and 22 of its body and its auxiliary data"
        );
    }

    #[test]
    fn an_alonzo_and_a_babbage_transaction_report_the_hashes_of_their_body() {
        let hash = |x: &str| Some(hex::decode(x).unwrap());
        let cases = [
            (
                include_str!("../../test_data/alonzo2.tx"),
                Era::Alonzo,
                (
                    None,
                    hash("9667ea60b8359b52724b91d312372d7b711143895c8221e8b42684aa349d73ad"),
                    None,
                    None,
                    false,
                ),
            ),
            (
                include_str!("../../test_data/babbage5.tx"),
                Era::Babbage,
                (
                    hash("ce6e3db1fe7397d6b3a423ada6ae73cbb5eb080436a61123cfa8b65f81b3b84d"),
                    hash("5e005a7d39c61cf611c45b00bc8ba1a19b8a12263a5e0a4f3c153e54344e805d"),
                    None,
                    None,
                    true,
                ),
            ),
        ];

        for (tx_str, era, expected) in cases {
            let cbor = hex::decode(tx_str.trim()).expect("invalid hex");
            let tx = MultiEraTx::decode_for_era(era, &cbor).unwrap();
            assert_eq!(
                read_hashes_and_treasury(&tx),
                expected,
                "the {era:?} transaction reports keys 7 and 11 of its body, and has no key 21 or 22"
            );
        }
    }

    fn dijkstra_block_bytes() -> Vec<u8> {
        hex::decode(include_str!("../../test_data/dijkstra3.block")).expect("invalid hex")
    }

    #[test]
    fn an_earlier_era_transaction_answers_as_it_did_before() {
        for (tx_str, era) in [
            (include_str!("../../test_data/byron1.tx"), Era::Byron),
            (include_str!("../../test_data/alonzo1.tx"), Era::Conway),
            (include_str!("../../test_data/babbage2.tx"), Era::Conway),
            (include_str!("../../test_data/conway1.tx"), Era::Conway),
        ] {
            let bytes = hex::decode(tx_str).expect("invalid hex");

            assert_eq!(
                MultiEraTx::decode(&bytes).expect("invalid cbor").era(),
                era,
                "{}",
                &tx_str[..16]
            );
        }
    }

    /// Rebuild a four element fixture into the ledger's pre Alonzo three
    /// element form, leaving the body and the witness set bytes untouched.
    fn three_element_form(tx_str: &str) -> Vec<u8> {
        let bytes = hex::decode(tx_str).expect("invalid hex");
        let tx: alonzo::Tx = minicbor::decode(&bytes).expect("a four element transaction");

        let mut three = vec![0x83];
        three.extend_from_slice(tx.transaction_body.raw_cbor());
        three.extend_from_slice(tx.transaction_witness_set.raw_cbor());

        match &tx.auxiliary_data {
            pallas_codec::utils::Nullable::Some(aux) => three.extend_from_slice(aux.raw_cbor()),
            _ => three.push(0xf6),
        }

        three
    }

    /// Shelley, Allegra and Mary write `[body, witness_set, auxiliary_data/
    /// nil]`, which is Dijkstra's three element mempool rule byte for byte.
    /// No earlier era decodes that form, so the era agnostic entry point reads
    /// it as Dijkstra.
    #[test]
    fn a_three_element_transaction_is_read_as_dijkstra() {
        for tx_str in [
            include_str!("../../test_data/mary1.tx"),
            include_str!("../../test_data/shelley1.tx"),
        ] {
            let four = hex::decode(tx_str).expect("invalid hex");
            assert_eq!(four[0], 0x84, "the fixture is the four element form");
            assert_eq!(
                MultiEraTx::decode(&four).expect("invalid cbor").era(),
                Era::Conway,
                "the fixture itself still decodes"
            );

            let three = three_element_form(tx_str);
            assert_eq!(three[0], 0x83, "the rebuild is three elements");

            for other in [
                Era::Byron,
                Era::Shelley,
                Era::Allegra,
                Era::Mary,
                Era::Alonzo,
                Era::Babbage,
                Era::Conway,
            ] {
                assert!(
                    MultiEraTx::decode_for_era(other, &three).is_err(),
                    "{other:?} reads the three element form: {}",
                    &tx_str[..16]
                );
            }

            assert_eq!(
                MultiEraTx::decode(&three).expect("invalid cbor").era(),
                Era::Dijkstra,
                "{}",
                &tx_str[..16]
            );

            let named = MultiEraTx::decode_for_era(Era::Dijkstra, &three)
                .expect("a caller that names the era still gets the mempool form");
            assert_eq!(named.era(), Era::Dijkstra);
        }
    }

    #[test]
    fn the_four_element_mempool_form_decodes_for_the_dijkstra_era() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = block
            .as_dijkstra()
            .expect("a Dijkstra block")
            .block_body
            .transactions
            .first()
            .expect("dijkstra3 carries a transaction")
            .clone();

        let mut mempool = source.to_mempool_transaction();
        mempool.is_valid_supplied = true;
        let four = minicbor::to_vec(&mempool).expect("to_vec is infallible");
        assert_eq!(four[0], 0x84, "the tolerated mempool form is four elements");

        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &four)
            .expect("the four element mempool form is legal Dijkstra");
        assert_eq!(tx.era(), Era::Dijkstra);
        assert!(tx.is_valid());
        assert_eq!(tx.hash(), source.transaction_body.original_hash());

        let three = minicbor::to_vec(source.to_mempool_transaction()).expect("infallible");
        assert_eq!(three[0], 0x83, "a mempool transaction is three elements");
        let three = MultiEraTx::decode_for_era(Era::Dijkstra, &three)
            .expect("the three element mempool form is legal Dijkstra");
        assert_eq!(three.hash(), tx.hash());

        // The rule allows `true` and nothing else in that position.
        let flag_at = 1
            + source.transaction_body.raw_cbor().len()
            + source.transaction_witness_set.raw_cbor().len();
        let mut with_false = four.clone();
        assert_eq!(with_false[flag_at], 0xf5);
        with_false[flag_at] = 0xf4;
        assert!(MultiEraTx::decode_for_era(Era::Dijkstra, &with_false).is_err());
    }

    fn first_dijkstra_block_transaction<'b>(
        block: &'b MultiEraBlock<'b>,
    ) -> dijkstra::BlockTransaction<'b> {
        block
            .as_dijkstra()
            .expect("a Dijkstra block")
            .block_body
            .transactions
            .first()
            .expect("dijkstra3 carries a transaction")
            .clone()
    }

    #[test]
    fn a_mempool_transaction_encodes_back_to_the_bytes_it_was_read_from() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = first_dijkstra_block_transaction(&block);
        let wire = minicbor::to_vec(source.to_mempool_transaction()).expect("infallible");

        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &wire)
            .expect("the mempool form is legal Dijkstra");

        assert_eq!(tx.encode(), wire);
    }

    /// Mempool form fixtures, and the block forms built from them by writing a
    /// flag last, read through both entry points.
    #[test]
    fn a_transaction_encodes_back_in_the_form_it_was_read_in() {
        for tx_str in [
            include_str!("../../test_data/dijkstra-sub-batch.tx"),
            include_str!("../../test_data/dijkstra-sub-output-top-datum.tx"),
        ] {
            let mempool = hex::decode(tx_str.trim()).expect("invalid hex");
            assert_eq!(mempool[0], 0x83, "the fixture is the mempool form");
            let block = |flag: u8| [&[0x84][..], &mempool[1..], &[flag]].concat();

            let hash = MultiEraTx::decode_for_era(Era::Dijkstra, &mempool)
                .expect("the mempool form is legal Dijkstra")
                .hash();

            for (form, wire, valid) in [
                ("mempool", mempool.clone(), true),
                ("valid block", block(0xf5), true),
                ("invalid block", block(0xf4), false),
            ] {
                for tx in [
                    MultiEraTx::decode_for_era(Era::Dijkstra, &wire).expect(form),
                    MultiEraTx::decode(&wire).expect(form),
                ] {
                    assert_eq!(tx.era(), Era::Dijkstra, "{form}");
                    assert_eq!(tx.encode(), wire, "{form}");
                    assert_eq!(tx.is_valid(), valid, "{form}");
                    assert_eq!(tx.hash(), hash, "{form}");
                }
            }
        }
    }

    /// No Dijkstra fixture read above has auxiliary data, so without this a form
    /// that dropped it on the way out would go unnoticed.
    #[test]
    fn a_transaction_with_auxiliary_data_encodes_back_in_the_form_it_was_read_in() {
        let (body, witnesses) = (testing::minimal_body(), testing::empty_witness_set());
        let aux = testing::post_alonzo_aux_data(&testing::native_script_pubkey(1), None);

        for (form, wire) in [
            (
                "mempool",
                testing::dijkstra_mempool_tx(&body, &witnesses, Some(&aux)),
            ),
            (
                "valid block",
                testing::dijkstra_block_tx(&body, &witnesses, Some(&aux), true),
            ),
            (
                "invalid block",
                testing::dijkstra_block_tx(&body, &witnesses, Some(&aux), false),
            ),
        ] {
            for tx in [
                MultiEraTx::decode_for_era(Era::Dijkstra, &wire).expect(form),
                MultiEraTx::decode(&wire).expect(form),
            ] {
                assert_eq!(tx.era(), Era::Dijkstra, "{form}");
                assert!(tx.has_aux_data(), "{form}");
                assert_eq!(tx.encode(), wire, "{form}");
            }
        }
    }

    #[test]
    fn a_legacy_flagged_mempool_transaction_encodes_without_its_flag_as_the_node_does() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = first_dijkstra_block_transaction(&block);
        let without_flag = minicbor::to_vec(source.to_mempool_transaction()).expect("infallible");
        let mut legacy = source.to_mempool_transaction();
        legacy.is_valid_supplied = true;
        let with_flag = minicbor::to_vec(&legacy).expect("infallible");

        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &with_flag)
            .expect("the legacy mempool form is legal Dijkstra");

        assert_eq!(tx.encode(), without_flag);
    }

    #[test]
    fn a_block_transaction_still_encodes_in_block_form() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = first_dijkstra_block_transaction(&block);
        let txs = block.txs();
        let from_block = txs.first().expect("dijkstra3 carries a transaction");

        let encoded = from_block.encode();

        assert_eq!(encoded, minicbor::to_vec(&source).expect("infallible"));
    }

    #[test]
    fn both_forms_of_one_transaction_share_hash_validity_and_size() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let txs = block.txs();
        let from_block = txs.first().expect("dijkstra3 carries a transaction");
        let source = first_dijkstra_block_transaction(&block);

        let three = minicbor::to_vec(source.to_mempool_transaction()).expect("infallible");
        let from_mempool = MultiEraTx::decode_for_era(Era::Dijkstra, &three)
            .expect("the three element mempool form is legal Dijkstra");

        assert_eq!(from_mempool.hash(), from_block.hash());
        assert!(from_mempool.is_valid());
        assert_eq!(from_mempool.size(), from_block.size());
    }

    #[test]
    fn an_indefinite_block_form_decodes_for_the_dijkstra_era_with_its_flag() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = first_dijkstra_block_transaction(&block);
        let body = source.transaction_body.raw_cbor();
        let witnesses = source.transaction_witness_set.raw_cbor();
        let aux: &[u8] = match &source.auxiliary_data {
            pallas_codec::utils::Nullable::Some(aux) => aux.raw_cbor(),
            _ => &[0xf6],
        };

        for (flag, valid) in [(0xf5, true), (0xf4, false)] {
            let items = [body, witnesses, aux, &[flag]].concat();
            let indefinite = [&[0x9f][..], &items, &[0xff]].concat();

            let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &indefinite)
                .expect("an indefinite length block form is legal Dijkstra");

            assert_eq!(tx.hash(), source.transaction_body.original_hash());
            assert_eq!(tx.is_valid(), valid);
        }
    }

    #[test]
    fn a_value_neither_dijkstra_form_describes_is_rejected() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = first_dijkstra_block_transaction(&block);
        let body = source.transaction_body.raw_cbor();
        let witnesses = source.transaction_witness_set.raw_cbor();
        let aux: &[u8] = match &source.auxiliary_data {
            pallas_codec::utils::Nullable::Some(aux) => aux.raw_cbor(),
            _ => &[0xf6],
        };
        let not_a_flag: &[u8] = &[0x01];

        for (label, items) in [
            ("no element", vec![]),
            ("two elements", vec![body, witnesses]),
            (
                "a third element that is a flag",
                vec![body, witnesses, &[0xf5]],
            ),
            (
                "a fourth element that is no flag",
                vec![body, witnesses, aux, not_a_flag],
            ),
            ("a false third flag", vec![body, witnesses, &[0xf4], aux]),
        ] {
            let definite = [&[0x80 + items.len() as u8][..], &items.concat()].concat();
            let indefinite = [&[0x9f][..], &items.concat(), &[0xff]].concat();

            for bytes in [definite, indefinite] {
                assert!(
                    MultiEraTx::decode_for_era(Era::Dijkstra, &bytes).is_err(),
                    "{label}: {}",
                    hex::encode(&bytes)
                );
            }
        }

        let items = [body, witnesses, aux].concat();
        for (label, bytes) in [
            ("a map rather than an array", [&[0xa3][..], &items].concat()),
            ("truncated after the array head", vec![0x83]),
            ("truncated after the body", [&[0x83][..], body].concat()),
            (
                "an indefinite array with no break",
                [&[0x9f][..], &items].concat(),
            ),
        ] {
            assert!(
                MultiEraTx::decode_for_era(Era::Dijkstra, &bytes).is_err(),
                "{label}: {}",
                hex::encode(&bytes)
            );
        }
    }

    #[test]
    fn an_indefinite_mempool_form_decodes_for_the_dijkstra_era() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let source = block
            .as_dijkstra()
            .expect("a Dijkstra block")
            .block_body
            .transactions
            .first()
            .expect("dijkstra3 carries a transaction")
            .clone();

        let definite = minicbor::to_vec(source.to_mempool_transaction()).expect("infallible");
        let definite = MultiEraTx::decode_for_era(Era::Dijkstra, &definite)
            .expect("the three element mempool form is legal Dijkstra");
        let MultiEraTx::Dijkstra(definite_tx) = &definite else {
            panic!("a Dijkstra transaction");
        };

        let body = source.transaction_body.raw_cbor();
        let witnesses = source.transaction_witness_set.raw_cbor();
        let aux: &[u8] = match &source.auxiliary_data {
            pallas_codec::utils::Nullable::Some(aux) => aux.raw_cbor(),
            _ => &[0xf6],
        };

        for items in [
            vec![body, witnesses, aux],
            vec![body, witnesses, &[0xf5], aux],
        ] {
            let indefinite = [&[0x9f][..], &items.concat(), &[0xff]].concat();

            let decoded = MultiEraTx::decode_for_era(Era::Dijkstra, &indefinite)
                .expect("an indefinite length mempool form is legal Dijkstra");
            assert_eq!(decoded.hash(), definite.hash());

            let MultiEraTx::Dijkstra(tx) = &decoded else {
                panic!("a Dijkstra transaction");
            };
            assert_eq!(tx.transaction_body, definite_tx.transaction_body);
            assert_eq!(
                tx.transaction_witness_set,
                definite_tx.transaction_witness_set
            );
            assert_eq!(tx.auxiliary_data, definite_tx.auxiliary_data);
            assert!(decoded.is_valid());
        }
    }

    /// Rebuild a one byte header definite array as an indefinite array of the same items.
    fn indefinite_form(definite: &[u8]) -> Vec<u8> {
        assert!(
            (0x80..=0x97).contains(&definite[0]),
            "a definite array with a one byte header"
        );

        [&[0x9f][..], &definite[1..], &[0xff]].concat()
    }

    #[test]
    fn an_indefinite_earlier_era_transaction_decodes_as_its_definite_form() {
        for tx_str in [
            include_str!("../../test_data/alonzo1.tx"),
            include_str!("../../test_data/babbage2.tx"),
            include_str!("../../test_data/conway1.tx"),
            include_str!("../../test_data/mary1.tx"),
            include_str!("../../test_data/shelley1.tx"),
        ] {
            let bytes = hex::decode(tx_str).expect("invalid hex");
            assert_eq!(bytes[0], 0x84, "the fixture is the four element form");
            let definite = MultiEraTx::decode(&bytes).expect("invalid cbor");

            let indefinite = indefinite_form(&bytes);
            let decoded = MultiEraTx::decode(&indefinite)
                .unwrap_or_else(|e| panic!("{}: {e}", &tx_str[..16]));

            assert_eq!(decoded.era(), Era::Conway, "{}", &tx_str[..16]);
            assert_eq!(decoded.era(), definite.era(), "{}", &tx_str[..16]);
            assert_eq!(decoded.hash(), definite.hash(), "{}", &tx_str[..16]);
        }
    }

    #[test]
    fn an_indefinite_three_element_transaction_is_read_like_the_definite_one() {
        for tx_str in [
            include_str!("../../test_data/mary1.tx"),
            include_str!("../../test_data/shelley1.tx"),
        ] {
            let three = three_element_form(tx_str);
            let indefinite = indefinite_form(&three);

            let named = MultiEraTx::decode_for_era(Era::Dijkstra, &indefinite)
                .expect("the bytes are a legal mempool form");
            let definite_named =
                MultiEraTx::decode_for_era(Era::Dijkstra, &three).expect("invalid cbor");
            assert_eq!(named.hash(), definite_named.hash(), "{}", &tx_str[..16]);

            let definite = MultiEraTx::decode(&three).expect("invalid cbor");
            let decoded = MultiEraTx::decode(&indefinite).expect("invalid cbor");
            assert_eq!(decoded.era(), Era::Dijkstra, "{}", &tx_str[..16]);
            assert_eq!(decoded.hash(), definite.hash(), "{}", &tx_str[..16]);
        }
    }

    #[test]
    fn an_indefinite_block_form_decodes_through_the_era_agnostic_entry_point() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let from_block = block.txs();
        let from_block = from_block.first().expect("dijkstra3 carries a transaction");

        let definite = from_block.encode();
        let indefinite = indefinite_form(&definite);

        let definite = MultiEraTx::decode(&definite).expect("the definite block form decodes");
        let tx = MultiEraTx::decode(&indefinite).expect("the indefinite block form decodes");

        assert_eq!(tx.era(), Era::Dijkstra);
        assert_eq!(tx.era(), definite.era());
        assert_eq!(tx.hash(), definite.hash());
        assert_eq!(tx.hash(), from_block.hash());
        assert!(tx.is_valid());
    }

    #[cfg(debug_assertions)]
    fn drain_tx_plutus_data(tx: MultiEraTx<'_>) {
        use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
        use pallas_primitives::PlutusData;

        let mut stack = Vec::new();
        match tx {
            MultiEraTx::Conway(cow) => {
                if let Cow::Owned(tx) = *cow
                    && let Some(datums) = tx.transaction_witness_set.unwrap().plutus_data
                {
                    for datum in datums.unwrap().to_vec() {
                        stack.push(datum.unwrap());
                    }
                }
            }
            MultiEraTx::Dijkstra(cow) => {
                if let Cow::Owned(tx) = *cow
                    && let Some(datums) = tx.transaction_witness_set.unwrap().plutus_data
                {
                    for datum in datums.unwrap().into_vec() {
                        stack.push(datum.unwrap());
                    }
                }
            }
            _ => {}
        }
        while let Some(node) = stack.pop() {
            match node {
                PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                    stack.extend(xs);
                }
                PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                    for (k, v) in kvs {
                        stack.push(k);
                        stack.push(v);
                    }
                }
                PlutusData::Constr(c) => match c.fields {
                    MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => stack.extend(xs),
                },
                PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
            }
        }
    }

    fn deep_plutus_data_cbor(depth: usize, indefinite: bool) -> Vec<u8> {
        if indefinite {
            let mut out = Vec::with_capacity(depth * 2 + 1);
            out.resize(depth, 0x9f);
            out.push(0x00);
            out.resize(depth * 2 + 1, 0xff);
            out
        } else {
            let mut out = Vec::with_capacity(depth + 1);
            out.resize(depth, 0x81);
            out.push(0x00);
            out
        }
    }

    #[test]
    fn deep_witness_plutus_data_decodes_in_either_era_family_on_a_2mib_stack() {
        let body = testing::minimal_body();
        let aux = testing::post_alonzo_aux_data(&testing::native_script_pubkey(1), None);
        let expected_hash = Hasher::<256>::hash(&body);

        for (nesting, indefinite_datum) in [("definite", false), ("indefinite", true)] {
            let datum = deep_plutus_data_cbor(8_000, indefinite_datum);
            let witnesses = testing::witness_set_with_plutus_data(&[&datum]);

            let conway_valid = testing::conway_tx(&body, &witnesses, Some(&aux), true);
            let conway_invalid = testing::conway_tx(&body, &witnesses, None, false);
            let dijkstra_block_valid =
                testing::dijkstra_block_tx(&body, &witnesses, Some(&aux), true);
            let dijkstra_block_invalid = testing::dijkstra_block_tx(&body, &witnesses, None, false);
            let dijkstra_mempool = testing::dijkstra_mempool_tx(&body, &witnesses, Some(&aux));

            let cases = [
                (
                    "conway valid",
                    conway_valid.clone(),
                    Era::Conway,
                    true,
                    conway_valid.clone(),
                ),
                (
                    "conway valid indefinite",
                    indefinite_form(&conway_valid),
                    Era::Conway,
                    true,
                    conway_valid.clone(),
                ),
                (
                    "conway invalid",
                    conway_invalid.clone(),
                    Era::Conway,
                    false,
                    conway_invalid,
                ),
                (
                    "dijkstra block valid",
                    dijkstra_block_valid.clone(),
                    Era::Dijkstra,
                    true,
                    dijkstra_block_valid.clone(),
                ),
                (
                    "dijkstra block valid indefinite",
                    indefinite_form(&dijkstra_block_valid),
                    Era::Dijkstra,
                    true,
                    dijkstra_block_valid.clone(),
                ),
                (
                    "dijkstra block invalid",
                    dijkstra_block_invalid.clone(),
                    Era::Dijkstra,
                    false,
                    dijkstra_block_invalid,
                ),
                (
                    "dijkstra mempool",
                    dijkstra_mempool.clone(),
                    Era::Dijkstra,
                    true,
                    dijkstra_mempool.clone(),
                ),
                (
                    "dijkstra mempool indefinite",
                    indefinite_form(&dijkstra_mempool),
                    Era::Dijkstra,
                    true,
                    dijkstra_mempool.clone(),
                ),
            ];

            for (label, cbor, expected_era, expected_valid, expected_wire) in cases {
                std::thread::Builder::new()
                    .stack_size(2 * 1024 * 1024)
                    .spawn(move || {
                        let tx = MultiEraTx::decode(&cbor)
                            .unwrap_or_else(|e| panic!("{nesting} {label}: {e}"));
                        assert_eq!(tx.era(), expected_era, "{nesting} {label}");
                        assert_eq!(tx.is_valid(), expected_valid, "{nesting} {label}");
                        assert_eq!(tx.hash(), expected_hash, "{nesting} {label}");
                        assert_eq!(tx.plutus_data().len(), 1, "{nesting} {label}");
                        assert_eq!(tx.encode(), expected_wire, "{nesting} {label}");
                        #[cfg(debug_assertions)]
                        drain_tx_plutus_data(tx);
                    })
                    .expect("spawn 2 MiB thread")
                    .join()
                    .unwrap_or_else(|_| panic!("{nesting} {label} panicked on 2 MiB stack"));
            }

            // Explicit Era::Dijkstra entry point must also avoid speculative
            // decoding on deep mempool and legacy flagged mempool forms.
            for (label, cbor, expected_wire) in [
                (
                    "decode_for_era dijkstra block",
                    dijkstra_block_valid.clone(),
                    dijkstra_block_valid,
                ),
                (
                    "decode_for_era dijkstra mempool",
                    dijkstra_mempool.clone(),
                    dijkstra_mempool.clone(),
                ),
                (
                    "decode_for_era dijkstra legacy flagged",
                    conway_valid,
                    dijkstra_mempool,
                ),
            ] {
                std::thread::Builder::new()
                    .stack_size(2 * 1024 * 1024)
                    .spawn(move || {
                        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
                            .unwrap_or_else(|e| panic!("{nesting} {label}: {e}"));
                        assert_eq!(tx.era(), Era::Dijkstra, "{nesting} {label}");
                        assert!(tx.is_valid(), "{nesting} {label}");
                        assert_eq!(tx.hash(), expected_hash, "{nesting} {label}");
                        assert_eq!(tx.plutus_data().len(), 1, "{nesting} {label}");
                        assert_eq!(tx.encode(), expected_wire, "{nesting} {label}");
                        #[cfg(debug_assertions)]
                        drain_tx_plutus_data(tx);
                    })
                    .expect("spawn 2 MiB thread")
                    .join()
                    .unwrap_or_else(|_| panic!("{nesting} {label} panicked on 2 MiB stack"));
            }
        }
    }

    type Accessor = fn(&MultiEraTx);

    const LISTED_ACCESSORS: [(&str, Accessor); 22] = [
        ("outputs", |tx| {
            let _ = tx.outputs();
        }),
        ("output_at", |tx| {
            let _ = tx.output_at(0);
        }),
        ("inputs", |tx| {
            let _ = tx.inputs();
        }),
        ("certs", |tx| {
            let _ = tx.certs();
        }),
        ("mints", |tx| {
            let _ = tx.mints();
        }),
        ("collateral", |tx| {
            let _ = tx.collateral();
        }),
        ("collateral_return", |tx| {
            let _ = tx.collateral_return();
        }),
        ("gov_proposals", |tx| {
            let _ = tx.gov_proposals();
        }),
        ("withdrawals", |tx| {
            let _ = tx.withdrawals();
        }),
        ("aux_data", |tx| {
            let _ = tx.aux_data();
        }),
        ("metadata", |tx| {
            let _ = tx.metadata();
        }),
        ("required_signers", |tx| {
            let _ = tx.required_signers();
        }),
        ("aux_plutus_v1_scripts", |tx| {
            let _ = tx.aux_plutus_v1_scripts();
        }),
        ("multi_era_aux_native_scripts_with_bytes", |tx| {
            let _ = tx.multi_era_aux_native_scripts_with_bytes();
        }),
        ("vkey_witnesses", |tx| {
            let _ = tx.vkey_witnesses();
        }),
        ("multi_era_native_scripts", |tx| {
            let _ = tx.multi_era_native_scripts();
        }),
        ("bootstrap_witnesses", |tx| {
            let _ = tx.bootstrap_witnesses();
        }),
        ("plutus_v1_scripts", |tx| {
            let _ = tx.plutus_v1_scripts();
        }),
        ("plutus_data", |tx| {
            let _ = tx.plutus_data();
        }),
        ("redeemers", |tx| {
            let _ = tx.redeemers();
        }),
        ("plutus_v2_scripts", |tx| {
            let _ = tx.plutus_v2_scripts();
        }),
        ("plutus_v3_scripts", |tx| {
            let _ = tx.plutus_v3_scripts();
        }),
    ];

    #[test]
    fn the_listed_accessors_answer_a_dijkstra_transaction() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let txs = block.txs();
        let tx = txs.first().expect("dijkstra3 carries a transaction");

        for (name, call) in LISTED_ACCESSORS {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(tx)));

            assert!(
                outcome.is_ok(),
                "{name} refused to answer a Dijkstra transaction"
            );
        }
    }

    #[test]
    fn the_two_fallible_decoders_have_a_dijkstra_arm() {
        let cbor = dijkstra_block_bytes();
        let block = MultiEraBlock::decode(&cbor).expect("invalid cbor");
        let txs = block.txs();
        let outputs = txs[0].outputs();
        let bytes = outputs.first().expect("a Dijkstra output").encode();

        let output = crate::MultiEraOutput::decode(Era::Dijkstra, &bytes)
            .expect("a Dijkstra output must decode for its own era");
        assert_eq!(output.era(), Era::Dijkstra);
        assert_eq!(output.encode(), bytes);

        MultiEraUpdate::decode_for_era(Era::Dijkstra, &[0x80])
            .expect_err("an empty array is not an update");
    }

    fn chain_sub_transaction_tx() -> Vec<u8> {
        hex::decode(include_str!("../../test_data/dijkstra-subtx.tx").trim()).expect("invalid hex")
    }

    #[test]
    fn a_chain_transaction_carries_one_sub_transaction() {
        let cbor = chain_sub_transaction_tx();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the chain transaction must decode for its own era");

        assert_eq!(tx.era(), Era::Dijkstra);
        assert_eq!(
            tx.hash().to_string(),
            "74e2116ca6e0c809f156aa062a9d4ee8b156322618846f1bdea5d9ad7a206a12",
            "the hash must be blake2b-256 over the body the chain carried"
        );

        let subs = tx.sub_transactions();
        assert_eq!(
            subs.len(),
            1,
            "this transaction's body key 23 holds one sub transaction"
        );

        let empty = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let empty = MultiEraTx::decode_for_era(Era::Dijkstra, &empty).unwrap();
        assert!(
            empty.sub_transactions().is_empty(),
            "a body without key 23 must report no sub transaction"
        );
    }

    #[test]
    fn a_transaction_that_is_no_sub_transaction_reports_no_top_level_datum() {
        let cbor = hex::decode(include_str!("../../test_data/datum-only.tx")).unwrap();
        let tx = MultiEraTx::decode_for_era(Era::Conway, &cbor).unwrap();
        let hashes = |data: &[KeepRaw<'_, pallas_primitives::PlutusData>]| {
            data.iter()
                .map(|x| x.original_hash().to_string())
                .collect::<Vec<_>>()
        };

        assert_eq!(
            hashes(tx.plutus_data()),
            ["9e1199a988ba72ffd6e9c269cadb3b53b5f360ff99f112d9b2ee30c4d74ad88b"]
        );
        assert_eq!(hashes(tx.top_level_plutus_data()), Vec::<String>::new());
    }

    #[test]
    fn each_sub_transaction_copies_the_verdict_of_its_top_level_transaction() {
        let mempool = hex::decode(include_str!("../../test_data/dijkstra-sub-batch.tx")).unwrap();

        // The four element form is the three element form with its array
        // head raised by one and the validity flag written last.
        for (flag, success) in [(0xf5, true), (0xf4, false)] {
            let mut cbor = mempool.clone();
            assert_eq!(cbor[0], 0x83);
            cbor[0] = 0x84;
            cbor.push(flag);
            let top = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
            assert_eq!(
                top.hash().to_string(),
                "984e5de3a64b4ccfa6fc720efdc1a2c496ef0a8b593cf3bf23df4a395755a82c"
            );
            assert_eq!(top.is_valid(), success);
            assert!(top.plutus_data().is_empty());

            let subs = top.sub_transactions();
            let hashes = subs
                .iter()
                .map(|x| x.hash().to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                hashes,
                [
                    "daa4f9bc268e895400c2f4edcef8e137efcf283062ff538412077613865758de",
                    "94016a2d8436ce4c43fea0f58ddf225343ce56b0f06531ef2d0b8b06d7585477",
                    "1701ab1f1abac7f789cb8f9bda8d7d554393edbc597c3811a9129894d89f1643",
                    "d51fcf49a2cd80e49aa71db047b8d6d80a252bfc2bc196d941ec4eedfeaeecbd",
                    "cb5757e09fe4e9fb349556c68db30abc24056a95b4ac4ac972b2c950822897b0",
                ]
            );
            for sub in &subs {
                assert_eq!(sub.is_valid(), success, "{}", sub.hash());
                assert!(sub.top_level_plutus_data().is_empty(), "{}", sub.hash());
            }
        }
    }

    #[test]
    fn a_sub_transaction_reads_the_datums_of_its_top_level_transaction() {
        let mempool = hex::decode(include_str!(
            "../../test_data/dijkstra-sub-output-top-datum.tx"
        ))
        .unwrap();
        assert_eq!(mempool[0], 0x83);
        let mut block = mempool.clone();
        block[0] = 0x84;
        block.push(0xf5);

        for (form, cbor) in [("mempool", mempool), ("block", block)] {
            let top = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
            assert_eq!(
                top.hash().to_string(),
                "73d919b0eaa7e106454451d8cafe6c494cf835f717004d7170d112d71aa43e17"
            );
            let subs = top.sub_transactions();
            assert_eq!(subs.len(), 1);
            let sub = &subs[0];
            assert_eq!(
                sub.hash().to_string(),
                "1d249f2fe86ccf907db1ef5d1ff1b1b125e16d5a3ccd36a12a0c4406cd6fd255"
            );
            assert!(sub.plutus_data().is_empty(), "{form}");
            let top_level = sub
                .top_level_plutus_data()
                .iter()
                .map(|x| x.original_hash().to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                top_level,
                ["45262f40ee42b0f71855608c466ff80dec3728859a2de93ef71e56d9105510a6"],
                "{form}"
            );

            let hash = "45262f40ee42b0f71855608c466ff80dec3728859a2de93ef71e56d9105510a6"
                .parse()
                .unwrap();
            let found = sub.find_plutus_data(&hash).map(|x| x.original_hash());
            assert_eq!(found, Some(hash), "{form}");
        }
    }

    #[test]
    fn a_sub_transaction_of_a_mempool_transaction_is_valid_and_reads_its_datums() {
        let datum: &[u8] = &[0x01];
        let sub = testing::sub_body_with_hashes_and_treasury(5);
        let cbor = testing::dijkstra_mempool_tx(
            &testing::body_with_witnessed_sub_transactions(&[(
                &sub,
                &testing::empty_witness_set(),
            )]),
            &testing::witness_set_with_plutus_data(&[datum]),
            None,
        );

        let top = MultiEraTx::decode(&cbor).expect("the mempool form decodes");
        let subs = top.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");

        assert!(sub.is_valid());
        let data: Vec<_> = sub
            .top_level_plutus_data()
            .iter()
            .map(|x| x.raw_cbor())
            .collect();
        assert_eq!(data, [datum]);
    }

    #[test]
    fn a_sub_transaction_reads_each_top_level_datum_in_order_apart_from_its_own() {
        let (first, second, own): (&[u8], &[u8], &[u8]) = (&[0x01], &[0x02], &[0x03]);
        let sub = testing::sub_body_with_hashes_and_treasury(5);
        let sub_witness_set = testing::witness_set_with_plutus_data(&[own]);
        let cbor = testing::dijkstra_block_tx(
            &testing::body_with_witnessed_sub_transactions(&[(&sub, &sub_witness_set)]),
            &testing::witness_set_with_plutus_data(&[first, second]),
            None,
            true,
        );
        let raw = |data: &[KeepRaw<'_, pallas_primitives::PlutusData>]| {
            data.iter()
                .map(|x| x.raw_cbor().to_vec())
                .collect::<Vec<_>>()
        };

        let top = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        assert_eq!(raw(top.plutus_data()), [first, second]);
        assert!(top.top_level_plutus_data().is_empty());

        let subs = top.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");
        assert_eq!(raw(sub.top_level_plutus_data()), [first, second]);
        assert!(
            std::ptr::eq(
                sub.top_level_plutus_data().as_ptr(),
                top.plutus_data().as_ptr()
            ),
            "a sub transaction must borrow the top level datums, not copy them"
        );
        assert_eq!(raw(sub.plutus_data()), [own]);
    }

    #[test]
    fn a_datum_lookup_falls_back_to_the_top_level_transaction_only_from_a_sub_transaction() {
        let (top_datum, own, absent): (&[u8], &[u8], &[u8]) = (&[0x01], &[0x02], &[0x03]);
        // The integer 4 in two bytes: its hash is that of the bytes on the wire.
        let top_second: &[u8] = &[0x18, 0x04];
        let sub = testing::sub_body_with_hashes_and_treasury(5);
        let sub_witness_set = testing::witness_set_with_plutus_data(&[own]);
        let cbor = testing::dijkstra_block_tx(
            &testing::body_with_witnessed_sub_transactions(&[(&sub, &sub_witness_set)]),
            &testing::witness_set_with_plutus_data(&[top_datum, top_second]),
            None,
            true,
        );
        let find = |tx: &MultiEraTx<'_>, datum: &[u8]| {
            tx.find_plutus_data(&Hasher::<256>::hash(datum))
                .map(|x| x.raw_cbor().to_vec())
        };

        let top = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        let subs = top.sub_transactions();
        let sub = subs.first().expect("body key 23 holds one sub transaction");

        assert_eq!(find(sub, own).as_deref(), Some(own));
        assert_eq!(find(sub, top_datum).as_deref(), Some(top_datum));
        assert_eq!(find(sub, top_second).as_deref(), Some(top_second));
        assert_eq!(find(sub, absent), None);

        assert_eq!(find(&top, top_datum).as_deref(), Some(top_datum));
        assert_eq!(find(&top, own), None);
    }

    /// The same accessors answer the sub transaction and the transaction
    /// carrying it, and each reads its own body. Every field the sub body
    /// lacks is asserted beside the outer body's value for it, so an accessor
    /// that had stopped answering altogether would fail the outer assertion
    /// rather than pass the inner one.
    #[test]
    fn a_sub_transaction_answers_the_accessors_from_its_own_body() {
        let cbor = chain_sub_transaction_tx();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the chain transaction must decode for its own era");

        let subs = tx.sub_transactions();
        assert_eq!(subs.len(), 1, "body key 23 holds one sub transaction");
        let sub = subs.first().expect("one sub transaction");

        assert_eq!(sub.era(), Era::Dijkstra);

        let inputs: Vec<String> = sub
            .inputs()
            .iter()
            .map(|i| format!("{}#{}", i.hash(), i.index()))
            .collect();
        assert_eq!(
            inputs,
            vec!["2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171#0".to_string()],
            "the sub body's key 0 names the one input it spends"
        );

        let outputs: Vec<u64> = sub.outputs().iter().map(|o| o.value().coin()).collect();
        assert_eq!(
            outputs,
            vec![3_000_000],
            "the sub body's key 1 names the one output it produces"
        );

        let references: Vec<String> = sub
            .reference_inputs()
            .iter()
            .map(|i| format!("{}#{}", i.hash(), i.index()))
            .collect();
        assert_eq!(
            references,
            vec!["c095234678d98a74cd1488bda1971fbd2e9c828acf57f7673c679ec601abf7a6#0".to_string()],
            "the sub body's key 18 is read, and it is not the key 18 of the outer body, which names two"
        );
        assert_eq!(
            tx.reference_inputs().len(),
            2,
            "the outer body names two, so the sub did not answer with the outer's field"
        );

        let signers = sub.required_signers();
        let hashes: Vec<String> = signers
            .collect::<Vec<&Hash<28>>>()
            .iter()
            .map(|h| h.to_string())
            .collect();
        assert_eq!(
            hashes,
            vec!["81aa16380175bef2da792c64e694d92e76f0b6c56b333499ea2662df".to_string()],
            "the sub body's key 14 reaches the multi era accessor"
        );
        assert!(
            matches!(tx.required_signers(), MultiEraSigners::Empty),
            "the outer body has no key 14, so the guards read above came from the sub body"
        );

        // Each of these three is a field the sub body has no key for. The
        // outer value asserted beside it is what the same accessor returns
        // when the field is there, so neither answer can be an accessor that
        // returns nothing to everyone.
        assert_eq!(sub.fee(), None, "a sub transaction body has no key 2");
        assert_eq!(
            tx.fee(),
            Some(700_000),
            "the outer body's key 2 is the fee the transaction pays"
        );

        assert!(
            sub.collateral().is_empty(),
            "a sub transaction body has no key 13"
        );
        assert_eq!(
            tx.collateral().len(),
            1,
            "the outer body's key 13 puts up one collateral input"
        );

        assert!(
            sub.sub_transactions().is_empty(),
            "a sub transaction body has no key 23, so the rule admits no nesting"
        );
        assert_eq!(
            tx.sub_transactions().len(),
            1,
            "the outer body's key 23 is what this test reads the sub from"
        );

        assert!(
            sub.collateral_return().is_none(),
            "a sub transaction body has no key 16"
        );
        assert_eq!(
            sub.total_collateral(),
            None,
            "a sub transaction body has no key 17"
        );
    }

    /// The hash of a sub transaction is blake2b-256 over the bytes its body
    /// arrived in. The expected value is computed here from the primitives
    /// `KeepRaw`, so the accessor is not its own oracle.
    #[test]
    fn a_sub_transaction_hashes_the_body_bytes_it_arrived_in() {
        let cbor = chain_sub_transaction_tx();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the chain transaction must decode for its own era");

        let outer = tx
            .as_dijkstra()
            .expect("the fixture is a block transaction");
        let raw = outer
            .transaction_body
            .sub_transactions
            .as_ref()
            .expect("the outer body carries key 23")
            .iter()
            .next()
            .expect("one sub transaction")
            .sub_transaction_body
            .raw_cbor();

        let expected = Hasher::<256>::hash(raw);

        let subs = tx.sub_transactions();
        let sub = subs.first().expect("one sub transaction");

        assert_eq!(
            sub.hash(),
            expected,
            "the sub transaction hashes its own body bytes"
        );
        assert_ne!(
            sub.hash(),
            tx.hash(),
            "the sub body and the outer body are different bytes, so a shared hash would mean one of them was read for the other"
        );
    }

    #[test]
    fn a_sub_transaction_reports_the_verdict_on_its_parent() {
        let cbor = chain_sub_transaction_tx();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the chain transaction must decode for its own era");
        let parent = tx
            .as_dijkstra()
            .expect("the fixture is a block transaction");

        for (success, expected) in [(true, (1, 1)), (false, (0, 0))] {
            let mut flagged = parent.clone();
            flagged.form = dijkstra::TxForm::Block { success };
            let tx = MultiEraTx::from_dijkstra(&flagged);

            let subs = tx.sub_transactions();
            assert_eq!(subs.len(), 1, "body key 23 holds one sub transaction");
            let sub = subs.first().expect("one sub transaction");

            assert_eq!(
                sub.is_valid(),
                success,
                "a sub transaction is applied only when the transaction whose body lists it is"
            );

            assert_eq!(
                (sub.consumes().len(), sub.produces().len()),
                expected,
                "a sub transaction of a phase 2 invalid transaction spends and creates nothing"
            );

            assert_eq!(
                sub.produces_at(0).is_some(),
                success,
                "a sub transaction's first output is produced only when its parent is valid"
            );
        }
    }

    #[test]
    fn requires_adds_what_each_sub_transaction_spends_and_references() {
        let cbor = chain_sub_transaction_tx();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor)
            .expect("the chain transaction must decode for its own era");
        let mut parent = tx
            .as_dijkstra()
            .expect("the fixture is a block transaction")
            .clone();

        let mut subs = parent
            .transaction_body
            .sub_transactions
            .take()
            .expect("the outer body carries key 23")
            .to_vec();
        let mut second = subs[0].clone();
        second.sub_transaction_body.inputs = vec![dijkstra::TransactionInput {
            transaction_id: "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171"
                .parse()
                .unwrap(),
            index: 1,
        }]
        .into();
        second.sub_transaction_body.reference_inputs = None;
        subs.push(second);
        parent.transaction_body.sub_transactions = Some(subs.try_into().unwrap());

        let required: Vec<String> = MultiEraTx::from_dijkstra(&parent)
            .requires()
            .iter()
            .map(|i| format!("{}#{}", i.hash(), i.index()))
            .collect();
        assert_eq!(
            required,
            [
                "737549420add1f19d144809aa02e2ae68a89b1761368e3294fbb30ee1467e3e4#12",
                "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171#0",
                "c095234678d98a74cd1488bda1971fbd2e9c828acf57f7673c679ec601abf7a6#0",
                "7727ec1dfb0f84f2ffeb51935f35850cf84cfabfca1957e8c74cf8fde871dd34#12",
                "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171#0",
                "c095234678d98a74cd1488bda1971fbd2e9c828acf57f7673c679ec601abf7a6#0",
                "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171#1",
            ],
            "the parent's inputs, reference inputs and collateral, then each sub transaction's inputs and reference inputs, with repeats kept"
        );
    }

    #[test]
    fn into_sub_transactions_outlive_the_parent() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<MultiEraTx<'_>>();

        fn decode_sub_transactions(cbor: &[u8]) -> Vec<MultiEraTx<'_>> {
            let parent = MultiEraTx::decode_for_era(Era::Dijkstra, cbor)
                .expect("a Dijkstra transaction decodes");
            parent.into_sub_transactions()
        }

        let account = [0xe1; 29];
        let sub_a = testing::sub_body_with_account_fields(&account, 100);
        let sub_b = testing::sub_body_with_account_fields(&account, 200);
        let body = testing::body_with_account_fields(&account, 50, &[&sub_a, &sub_b]);
        let witnesses = testing::empty_witness_set();
        let expected_hashes = [Hasher::<256>::hash(&sub_a), Hasher::<256>::hash(&sub_b)];

        for valid in [true, false] {
            let cbor = testing::dijkstra_block_tx(&body, &witnesses, None, valid);
            let subs = decode_sub_transactions(&cbor);
            let actual_hashes: Vec<_> = subs.iter().map(|sub| sub.hash()).collect();

            assert_eq!(actual_hashes, expected_hashes);
            for sub in &subs {
                assert_eq!(sub.is_valid(), valid);
                assert!(sub.top_level_plutus_data().is_empty());
            }
        }

        let mempool = testing::dijkstra_mempool_tx(&body, &witnesses, None);
        let subs = decode_sub_transactions(&mempool);
        let actual_hashes: Vec<_> = subs.iter().map(|sub| sub.hash()).collect();

        assert_eq!(actual_hashes, expected_hashes);
        for sub in &subs {
            assert!(sub.is_valid());
            assert!(sub.top_level_plutus_data().is_empty());
        }
    }

    #[test]
    fn into_sub_transactions_shares_top_level_datums_of_an_owned_parent() {
        let (first, second, own): (&[u8], &[u8], &[u8]) = (&[0x01], &[0x02], &[0x03]);
        let sub_a = testing::sub_body_with_hashes_and_treasury(5);
        let sub_b = testing::sub_body_with_hashes_and_treasury(6);
        let sub_a_witnesses = testing::witness_set_with_plutus_data(&[own]);
        let empty = testing::empty_witness_set();
        let body = testing::body_with_witnessed_sub_transactions(&[
            (&sub_a, &sub_a_witnesses),
            (&sub_b, &empty),
        ]);
        let top_witnesses = testing::witness_set_with_plutus_data(&[first, second]);
        let expected_hashes = [Hasher::<256>::hash(&sub_a), Hasher::<256>::hash(&sub_b)];

        let raw = |data: &[KeepRaw<'_, pallas_primitives::PlutusData>]| {
            data.iter()
                .map(|x| x.raw_cbor().to_vec())
                .collect::<Vec<_>>()
        };

        for (cbor, valid) in [
            (
                testing::dijkstra_block_tx(&body, &top_witnesses, None, true),
                true,
            ),
            (
                testing::dijkstra_block_tx(&body, &top_witnesses, None, false),
                false,
            ),
            (
                testing::dijkstra_mempool_tx(&body, &top_witnesses, None),
                true,
            ),
        ] {
            let top = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
            let expected_datums = raw(top.plutus_data());
            assert_eq!(expected_datums, [first, second]);

            let subs = top.into_sub_transactions();
            let actual_hashes: Vec<_> = subs.iter().map(|s| s.hash()).collect();
            assert_eq!(actual_hashes, expected_hashes);
            for sub in &subs {
                assert_eq!(sub.is_valid(), valid);
                assert_eq!(raw(sub.top_level_plutus_data()), expected_datums);
            }
            assert!(
                std::ptr::eq(
                    subs[0].top_level_plutus_data().as_ptr(),
                    subs[1].top_level_plutus_data().as_ptr(),
                ),
                "sub transactions of one owned parent must share one copy of the top level datums"
            );
            assert_eq!(raw(subs[0].plutus_data()), [own]);
            assert_eq!(
                subs[0]
                    .find_plutus_data(&Hasher::<256>::hash(first))
                    .map(|x| x.raw_cbor()),
                Some(first)
            );
        }
    }

    #[test]
    fn into_sub_transactions_borrows_from_a_borrowed_parent() {
        let (first, second): (&[u8], &[u8]) = (&[0x01], &[0x02]);
        let sub_a = testing::sub_body_with_hashes_and_treasury(5);
        let sub_b = testing::sub_body_with_hashes_and_treasury(6);
        let empty = testing::empty_witness_set();
        let body =
            testing::body_with_witnessed_sub_transactions(&[(&sub_a, &empty), (&sub_b, &empty)]);
        let top_witnesses = testing::witness_set_with_plutus_data(&[first, second]);
        let expected_hashes = [Hasher::<256>::hash(&sub_a), Hasher::<256>::hash(&sub_b)];

        let raw = |data: &[KeepRaw<'_, pallas_primitives::PlutusData>]| {
            data.iter()
                .map(|x| x.raw_cbor().to_vec())
                .collect::<Vec<_>>()
        };

        for (witnesses, expected_datums) in [
            (&top_witnesses, [first, second].as_slice()),
            (&empty, [].as_slice()),
        ] {
            for (cbor, valid) in [
                (
                    testing::dijkstra_block_tx(&body, witnesses, None, true),
                    true,
                ),
                (
                    testing::dijkstra_block_tx(&body, witnesses, None, false),
                    false,
                ),
                (testing::dijkstra_mempool_tx(&body, witnesses, None), true),
            ] {
                let decoded: dijkstra::Tx<'_> = minicbor::decode(&cbor).unwrap();
                let expected_subs = decoded
                    .transaction_body
                    .sub_transactions
                    .as_deref()
                    .unwrap();
                let top = MultiEraTx::from_dijkstra(&decoded);
                let top_ptr = top.plutus_data().as_ptr();

                let subs = top.into_sub_transactions();
                let actual_hashes: Vec<_> = subs.iter().map(|s| s.hash()).collect();

                assert_eq!(actual_hashes, expected_hashes);
                for (sub, expected_sub) in subs.iter().zip(expected_subs) {
                    assert_eq!(sub.is_valid(), valid);
                    assert!(
                        std::ptr::eq(sub.as_dijkstra_sub().unwrap(), expected_sub),
                        "a borrowed parent's sub transactions must borrow from the parent"
                    );
                    assert_eq!(raw(sub.top_level_plutus_data()), expected_datums);
                    if !expected_datums.is_empty() {
                        assert!(
                            std::ptr::eq(sub.top_level_plutus_data().as_ptr(), top_ptr),
                            "a borrowed parent's sub transactions must borrow the parent's top level datums"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn into_sub_transactions_returns_empty_without_sub_transactions_or_outside_dijkstra() {
        let empty_cbor = testing::dijkstra_block_tx(
            &testing::minimal_body(),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let owned_empty = MultiEraTx::decode_for_era(Era::Dijkstra, &empty_cbor).unwrap();
        assert!(owned_empty.into_sub_transactions().is_empty());

        let decoded_empty: dijkstra::Tx<'_> = minicbor::decode(&empty_cbor).unwrap();
        let borrowed_empty = MultiEraTx::from_dijkstra(&decoded_empty);
        assert!(borrowed_empty.into_sub_transactions().is_empty());

        let account = [0xe1; 29];
        let sub_body = testing::sub_body_with_account_fields(&account, 100);
        let with_sub_cbor = testing::dijkstra_block_tx(
            &testing::body_with_account_fields(&account, 50, &[&sub_body]),
            &testing::empty_witness_set(),
            None,
            true,
        );
        let subs = MultiEraTx::decode_for_era(Era::Dijkstra, &with_sub_cbor)
            .unwrap()
            .into_sub_transactions();
        assert_eq!(subs.len(), 1);
        for sub in subs {
            assert!(sub.into_sub_transactions().is_empty());
        }

        let decoded_with_sub: dijkstra::Tx<'_> = minicbor::decode(&with_sub_cbor).unwrap();
        let borrowed_subs = MultiEraTx::from_dijkstra(&decoded_with_sub).into_sub_transactions();
        assert_eq!(borrowed_subs.len(), 1);
        for sub in borrowed_subs {
            assert!(sub.into_sub_transactions().is_empty());
        }

        for (era, fixture) in [
            (Era::Byron, include_str!("../../test_data/byron1.tx")),
            (Era::Alonzo, include_str!("../../test_data/alonzo1.tx")),
            (Era::Babbage, include_str!("../../test_data/babbage2.tx")),
            (Era::Conway, include_str!("../../test_data/conway1.tx")),
        ] {
            let cbor = hex::decode(fixture.trim()).unwrap();
            let tx = MultiEraTx::decode_for_era(era, &cbor).unwrap();
            assert!(
                tx.into_sub_transactions().is_empty(),
                "{era:?} has no sub transactions"
            );
        }
    }
}
