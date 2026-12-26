/// Emits the parts of `Mapper<C>` that v1beta and the schemas after it share.
macro_rules! impl_cardano_mapper_since_v1beta {
    () => {
        /// The u5c member of an information action, which this schema holds as an empty message.
        fn information_action() -> u5c::governance_action::GovernanceAction {
            u5c::governance_action::GovernanceAction::InfoAction(u5c::InfoAction {})
        }

        impl<C: $crate::LedgerContext> Mapper<C> {
            fn map_native_script_pubkey(bytes: Vec<u8>) -> u5c::native_script::NativeScript {
                u5c::native_script::NativeScript::ScriptPubkeyHash(bytes.into())
            }

            /// Maps the datum of an output, or an empty message when the output has none.
            pub fn map_tx_datum(
                &self,
                x: &pallas_traverse::MultiEraOutput,
                tx: Option<&pallas_traverse::MultiEraTx>,
            ) -> u5c::Datum {
                self.map_tx_datum_opt(x, tx).unwrap_or_default()
            }

            /// Maps the datum of an output, or `None` when the output has none.
            pub fn map_tx_datum_opt(
                &self,
                x: &pallas_traverse::MultiEraOutput,
                tx: Option<&pallas_traverse::MultiEraTx>,
            ) -> Option<u5c::Datum> {
                use pallas_primitives::babbage;
                use pallas_traverse::OriginalHash;

                Some(match x.datum()? {
                    babbage::DatumOption::Data(x) => u5c::Datum {
                        hash: x.original_hash().to_vec().into(),
                        payload: self.map_plutus_datum(&x.0).into(),
                        original_cbor: Some(x.raw_cbor().to_vec().into()),
                    },
                    babbage::DatumOption::Hash(x) => {
                        let witnessed = tx.and_then(|tx| tx.find_plutus_data(&x));

                        u5c::Datum {
                            hash: x.to_vec().into(),
                            payload: witnessed.map(|d| self.map_plutus_datum(d)),
                            original_cbor: witnessed
                                .and_then(|d| witnessed_datum_cbor(d.raw_cbor()))
                                .map(Into::into),
                        }
                    }
                })
            }

            pub fn map_tx_output(
                &self,
                x: &pallas_traverse::MultiEraOutput,
                tx: Option<&pallas_traverse::MultiEraTx>,
            ) -> u5c::TxOutput {
                u5c::TxOutput {
                    address: x.address().map(|a| a.to_vec()).unwrap_or_default().into(),
                    coin: u64_to_bigint(x.value().coin()),
                    // TODO: this is wrong, we're crating a new item for each asset even if they share
                    // the same policy id. We need to adjust Pallas' interface to make this mapping more
                    // ergonomic.
                    assets: x
                        .value()
                        .assets()
                        .iter()
                        .map(|x| self.map_policy_assets(x))
                        .collect(),
                    datum: if self.omit_absent_datums {
                        self.map_tx_datum_opt(x, tx)
                    } else {
                        Some(self.map_tx_datum(x, tx))
                    },
                    script: self.map_output_script(x),
                    original_cbor: Some(x.encode().into()),
                }
            }

            pub fn map_asset(&self, x: &pallas_traverse::MultiEraAsset) -> u5c::Asset {
                let quantity = if let Some(v) = x.output_coin() {
                    u64_to_bigint(v)
                } else if let Some(v) = x.mint_coin() {
                    i64_to_bigint(v)
                } else {
                    None
                };
                u5c::Asset {
                    name: x.name().to_vec().into(),
                    quantity,
                }
            }

            pub fn map_policy_assets(
                &self,
                x: &pallas_traverse::MultiEraPolicyAssets,
            ) -> u5c::Multiasset {
                u5c::Multiasset {
                    policy_id: x.policy().to_vec().into(),
                    assets: x.assets().iter().map(|x| self.map_asset(x)).collect(),
                }
            }

            pub fn map_bootstrap_witness(
                &self,
                x: &pallas_primitives::alonzo::BootstrapWitness,
            ) -> u5c::BootstrapWitness {
                u5c::BootstrapWitness {
                    vkey: x.public_key.to_vec().into(),
                    signature: x.signature.to_vec().into(),
                    chain_code: x.chain_code.to_vec().into(),
                    attributes: x.attributes.to_vec().into(),
                }
            }

            pub fn map_vote(&self, x: &pallas_primitives::conway::Vote) -> u5c::Vote {
                use pallas_primitives::conway;

                match x {
                    conway::Vote::No => u5c::Vote::No,
                    conway::Vote::Yes => u5c::Vote::Yes,
                    conway::Vote::Abstain => u5c::Vote::Abstain,
                }
            }

            pub fn map_voting_procedure(
                &self,
                gov_action_id: &pallas_primitives::conway::GovActionId,
                x: &pallas_primitives::conway::VotingProcedure,
            ) -> u5c::VotingProcedure {
                u5c::VotingProcedure {
                    gov_action_id: Some(u5c::GovernanceActionId {
                        transaction_id: gov_action_id.transaction_id.to_vec().into(),
                        governance_action_index: gov_action_id.action_index,
                    }),
                    vote: self.map_vote(&x.vote) as i32,
                    anchor: x.anchor.as_ref().map(|a| u5c::Anchor {
                        url: a.url.clone(),
                        content_hash: a.content_hash.to_vec().into(),
                    }),
                }
            }

            fn map_voter(
                &self,
                voter: &pallas_primitives::conway::Voter,
            ) -> u5c::voter_votes::Voter {
                use pallas_primitives::conway;

                match voter {
                    conway::Voter::ConstitutionalCommitteeKey(hash) => {
                        u5c::voter_votes::Voter::ConstitutionalCommittee(u5c::StakeCredential {
                            stake_credential: u5c::stake_credential::StakeCredential::AddrKeyHash(
                                hash.to_vec().into(),
                            )
                            .into(),
                        })
                    }
                    conway::Voter::ConstitutionalCommitteeScript(hash) => {
                        u5c::voter_votes::Voter::ConstitutionalCommittee(u5c::StakeCredential {
                            stake_credential: u5c::stake_credential::StakeCredential::ScriptHash(
                                hash.to_vec().into(),
                            )
                            .into(),
                        })
                    }
                    conway::Voter::DRepKey(hash) => {
                        u5c::voter_votes::Voter::Drep(u5c::StakeCredential {
                            stake_credential: u5c::stake_credential::StakeCredential::AddrKeyHash(
                                hash.to_vec().into(),
                            )
                            .into(),
                        })
                    }
                    conway::Voter::DRepScript(hash) => {
                        u5c::voter_votes::Voter::Drep(u5c::StakeCredential {
                            stake_credential: u5c::stake_credential::StakeCredential::ScriptHash(
                                hash.to_vec().into(),
                            )
                            .into(),
                        })
                    }
                    conway::Voter::StakePoolKey(hash) => {
                        u5c::voter_votes::Voter::Spo(hash.to_vec().into())
                    }
                }
            }

            /// Maps the per-tx voting procedures into the `votes` field.
            pub fn map_votes(&self, tx: &pallas_traverse::MultiEraTx) -> Vec<u5c::VoterVotes> {
                let Some(procedures) = tx.voting_procedures() else {
                    return Vec::new();
                };

                procedures
                    .iter()
                    .map(|(voter, ballots)| u5c::VoterVotes {
                        voter: Some(self.map_voter(voter)),
                        votes: ballots
                            .iter()
                            .map(|(gov_id, procedure)| self.map_voting_procedure(gov_id, procedure))
                            .collect(),
                    })
                    .collect()
            }
        }

        #[cfg(test)]
        mod since_v1beta_tests {
            use super::cert_tests::{
                NoLedger, key_credential, script_credential, tx_with_redeemers,
            };
            use super::*;

            use pallas_primitives::conway;
            use pretty_assertions::assert_eq;
            use std::collections::BTreeMap;

            #[test]
            fn each_conway_vote_maps_to_its_member() {
                let mapper = Mapper::new(NoLedger);

                assert_eq!(mapper.map_vote(&conway::Vote::No), u5c::Vote::No);
                assert_eq!(mapper.map_vote(&conway::Vote::Yes), u5c::Vote::Yes);
                assert_eq!(mapper.map_vote(&conway::Vote::Abstain), u5c::Vote::Abstain);
            }

            #[test]
            fn the_votes_of_each_conway_voter_map_every_field() {
                use u5c::voter_votes::Voter as V;

                let ballots = BTreeMap::from([
                    (
                        conway::GovActionId {
                            transaction_id: [0x11; 32].into(),
                            action_index: 3,
                        },
                        conway::VotingProcedure {
                            vote: conway::Vote::Yes,
                            anchor: Some(conway::Anchor {
                                url: "https://example.invalid/vote".into(),
                                content_hash: [0x55; 32].into(),
                            }),
                        },
                    ),
                    (
                        conway::GovActionId {
                            transaction_id: [0x12; 32].into(),
                            action_index: 4,
                        },
                        conway::VotingProcedure {
                            vote: conway::Vote::Abstain,
                            anchor: None,
                        },
                    ),
                ]);
                let mapped_ballots = vec![
                    u5c::VotingProcedure {
                        gov_action_id: Some(u5c::GovernanceActionId {
                            transaction_id: vec![0x11; 32].into(),
                            governance_action_index: 3,
                        }),
                        vote: u5c::Vote::Yes as i32,
                        anchor: Some(u5c::Anchor {
                            url: "https://example.invalid/vote".into(),
                            content_hash: vec![0x55; 32].into(),
                        }),
                    },
                    u5c::VotingProcedure {
                        gov_action_id: Some(u5c::GovernanceActionId {
                            transaction_id: vec![0x12; 32].into(),
                            governance_action_index: 4,
                        }),
                        vote: u5c::Vote::Abstain as i32,
                        anchor: None,
                    },
                ];

                let cases = [
                    (
                        conway::Voter::ConstitutionalCommitteeKey([0x01; 28].into()),
                        V::ConstitutionalCommittee(key_credential([0x01; 28])),
                    ),
                    (
                        conway::Voter::ConstitutionalCommitteeScript([0x02; 28].into()),
                        V::ConstitutionalCommittee(script_credential([0x02; 28])),
                    ),
                    (
                        conway::Voter::DRepKey([0x03; 28].into()),
                        V::Drep(key_credential([0x03; 28])),
                    ),
                    (
                        conway::Voter::DRepScript([0x04; 28].into()),
                        V::Drep(script_credential([0x04; 28])),
                    ),
                    (
                        conway::Voter::StakePoolKey([0x05; 28].into()),
                        V::Spo(vec![0x05; 28].into()),
                    ),
                ];

                for (voter, expected) in cases {
                    let mut tx = tx_with_redeemers(vec![]);
                    tx.transaction_body.voting_procedures =
                        Some(BTreeMap::from([(voter, ballots.clone())]));

                    let tx = pallas_traverse::MultiEraTx::from_conway(&tx);
                    let mapper = Mapper::new(NoLedger);
                    let expected = vec![u5c::VoterVotes {
                        voter: Some(expected),
                        votes: mapped_ballots.clone(),
                    }];

                    assert_eq!(mapper.map_votes(&tx), expected);
                    assert_eq!(common(&mapper.map_tx(&tx)).votes, expected);
                }
            }

            #[test]
            fn a_transaction_maps_its_bootstrap_witnesses() {
                let public_key = vec![0x11; 32];
                let signature = vec![0x22; 64];
                let chain_code = vec![0x33; 32];
                let attributes = vec![0x44, 0x45, 0x46];

                let mut raw = tx_with_redeemers(vec![]);
                raw.transaction_witness_set.bootstrap_witness = Some(
                    pallas_codec::utils::NonEmptySet::try_from(vec![
                        pallas_primitives::alonzo::BootstrapWitness {
                            public_key: public_key.clone().into(),
                            signature: signature.clone().into(),
                            chain_code: chain_code.clone().into(),
                            attributes: attributes.clone().into(),
                        },
                    ])
                    .unwrap(),
                );
                let tx = pallas_traverse::MultiEraTx::from_conway(&raw);
                let mapped = Mapper::new(NoLedger).map_tx(&tx);

                assert_eq!(
                    common(&mapped)
                        .witnesses
                        .as_ref()
                        .expect("a mapped transaction has witnesses")
                        .bootstrap_witnesses,
                    vec![u5c::BootstrapWitness {
                        vkey: public_key.into(),
                        signature: signature.into(),
                        chain_code: chain_code.into(),
                        attributes: attributes.into(),
                    }]
                );
            }
        }
    };
}

pub(crate) use impl_cardano_mapper_since_v1beta;
