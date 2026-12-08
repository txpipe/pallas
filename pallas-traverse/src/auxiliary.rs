use std::borrow::Cow;
use std::ops::Deref;

use pallas_codec::minicbor::{self, Decode};
use pallas_codec::utils::KeepRaw;
use pallas_primitives::{PlutusScript, alonzo};

#[cfg(feature = "unstable")]
use pallas_primitives::dijkstra;

use crate::{MultiEraNativeScript, MultiEraTx};

/// The native scripts of an `auxiliary_data_map`.
#[derive(Decode)]
#[cbor(map, tag(259))]
struct PostAlonzoNativeScripts<S> {
    #[n(1)]
    native_scripts: Option<Vec<S>>,
}

/// The native scripts of an `auxiliary_data_array`.
#[derive(Decode)]
struct ShelleyMaNativeScripts<S> {
    #[n(1)]
    auxiliary_scripts: Option<Vec<S>>,
}

impl MultiEraTx<'_> {
    pub fn aux_plutus_v1_scripts(&self) -> &[alonzo::PlutusScript<1>] {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data()
            && let dijkstra::AuxiliaryData::PostAlonzo(x) = aux_data.deref()
            && let Some(plutus) = &x.plutus_v1_scripts
        {
            return plutus.as_ref();
        }

        if let Some(aux_data) = self.aux_data()
            && let alonzo::AuxiliaryData::PostAlonzo(x) = aux_data.deref()
            && let Some(plutus) = &x.plutus_scripts
        {
            return plutus.as_ref();
        }

        &[]
    }

    /// Returns the PlutusV2 scripts in the auxiliary data, which only a Dijkstra
    /// transaction carries, since every earlier era decodes its auxiliary data
    /// through the Alonzo type and that type has no key for them.
    pub fn aux_plutus_v2_scripts(&self) -> &[PlutusScript<2>] {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data()
            && let dijkstra::AuxiliaryData::PostAlonzo(x) = aux_data.deref()
            && let Some(plutus) = &x.plutus_v2_scripts
        {
            return plutus.as_ref();
        }

        &[]
    }

    /// Returns the PlutusV3 scripts in the auxiliary data, which only a Dijkstra
    /// transaction carries, since every earlier era decodes its auxiliary data
    /// through the Alonzo type and that type has no key for them.
    pub fn aux_plutus_v3_scripts(&self) -> &[PlutusScript<3>] {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data()
            && let dijkstra::AuxiliaryData::PostAlonzo(x) = aux_data.deref()
            && let Some(plutus) = &x.plutus_v3_scripts
        {
            return plutus.as_ref();
        }

        &[]
    }

    /// Returns the PlutusV4 scripts in the auxiliary data, or an empty slice for
    /// every era before Dijkstra, whose type is the only one modelling this key.
    pub fn aux_plutus_v4_scripts(&self) -> &[PlutusScript<4>] {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data()
            && let dijkstra::AuxiliaryData::PostAlonzo(x) = aux_data.deref()
            && let Some(plutus) = &x.plutus_v4_scripts
        {
            return plutus.as_ref();
        }

        &[]
    }

    /// Returns the decoded native scripts of the auxiliary data, none with bytes of its own.
    fn decoded_aux_native_scripts(&self) -> Vec<MultiEraNativeScript<'_>> {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data() {
            return match aux_data.deref() {
                dijkstra::AuxiliaryData::PostAlonzo(x) => x
                    .native_scripts
                    .iter()
                    .flat_map(|s| s.iter())
                    .map(MultiEraNativeScript::from_decoded_dijkstra)
                    .collect(),
                dijkstra::AuxiliaryData::ShelleyMa(x) => x
                    .auxiliary_scripts
                    .iter()
                    .flat_map(|s| s.iter())
                    .map(MultiEraNativeScript::from_decoded_dijkstra)
                    .collect(),
                dijkstra::AuxiliaryData::Shelley(_) => vec![],
            };
        }

        if let Some(aux_data) = self.aux_data() {
            return match aux_data.deref() {
                alonzo::AuxiliaryData::PostAlonzo(x) => x
                    .native_scripts
                    .iter()
                    .flat_map(|s| s.iter())
                    .map(MultiEraNativeScript::from_decoded_alonzo_compatible)
                    .collect(),
                alonzo::AuxiliaryData::ShelleyMa(x) => x
                    .auxiliary_scripts
                    .iter()
                    .flat_map(|s| s.iter())
                    .map(MultiEraNativeScript::from_decoded_alonzo_compatible)
                    .collect(),
                alonzo::AuxiliaryData::Shelley(_) => vec![],
            };
        }

        vec![]
    }

    #[deprecated(
        since = "1.6.0",
        note = "use `multi_era_aux_native_scripts_with_bytes`. This method returns scripts without the bytes they were decoded from"
    )]
    pub fn multi_era_aux_native_scripts(&self) -> Vec<MultiEraNativeScript<'_>> {
        self.decoded_aux_native_scripts()
    }

    /// Returns the native scripts of the auxiliary data, each with the bytes it
    /// was decoded from if the auxiliary data holds its own bytes and with none
    /// otherwise.
    pub fn multi_era_aux_native_scripts_with_bytes(&self) -> Vec<MultiEraNativeScript<'_>> {
        #[cfg(feature = "unstable")]
        if let Some(aux_data) = self.dijkstra_aux_data() {
            let raw = aux_data.raw_cbor();
            let scripts = match aux_data.deref() {
                dijkstra::AuxiliaryData::PostAlonzo(_) => {
                    minicbor::decode::<PostAlonzoNativeScripts<KeepRaw<_>>>(raw)
                        .map(|x| x.native_scripts)
                }
                dijkstra::AuxiliaryData::ShelleyMa(_) => {
                    minicbor::decode::<ShelleyMaNativeScripts<KeepRaw<_>>>(raw)
                        .map(|x| x.auxiliary_scripts)
                }
                dijkstra::AuxiliaryData::Shelley(_) => Ok(None),
            };

            return match scripts {
                Ok(scripts) => scripts
                    .into_iter()
                    .flatten()
                    .map(|s| MultiEraNativeScript::Dijkstra(Cow::Owned(s)))
                    .collect(),
                Err(_) => self.decoded_aux_native_scripts(),
            };
        }

        if let Some(aux_data) = self.aux_data() {
            let raw = aux_data.raw_cbor();
            let scripts = match aux_data.deref() {
                alonzo::AuxiliaryData::PostAlonzo(_) => {
                    minicbor::decode::<PostAlonzoNativeScripts<KeepRaw<_>>>(raw)
                        .map(|x| x.native_scripts)
                }
                alonzo::AuxiliaryData::ShelleyMa(_) => {
                    minicbor::decode::<ShelleyMaNativeScripts<KeepRaw<_>>>(raw)
                        .map(|x| x.auxiliary_scripts)
                }
                alonzo::AuxiliaryData::Shelley(_) => Ok(None),
            };

            return match scripts {
                Ok(scripts) => scripts
                    .into_iter()
                    .flatten()
                    .map(|s| MultiEraNativeScript::AlonzoCompatible(Cow::Owned(s)))
                    .collect(),
                Err(_) => self.decoded_aux_native_scripts(),
            };
        }

        vec![]
    }

    #[deprecated(
        since = "1.5.0",
        note = "use multi_era_aux_native_scripts_with_bytes. This method cannot represent Dijkstra scripts"
    )]
    pub fn aux_native_scripts(&self) -> &[alonzo::NativeScript] {
        if let Some(aux_data) = self.aux_data() {
            match aux_data.deref() {
                alonzo::AuxiliaryData::PostAlonzo(x) => {
                    if let Some(scripts) = &x.native_scripts {
                        return scripts.as_ref();
                    }
                }
                alonzo::AuxiliaryData::ShelleyMa(x) => {
                    if let Some(scripts) = &x.auxiliary_scripts {
                        return scripts.as_ref();
                    }
                }
                _ => (),
            }
        }

        &[]
    }
}
