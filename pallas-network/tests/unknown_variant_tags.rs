//! A local state query type with a variant tag this crate doesn't know fails to
//! decode instead of panicking. The bytes come from the node, in query results,
//! or from a local client, in the queries a pallas-based server reads.
use std::collections::BTreeSet;

use pallas_codec::minicbor;
use pallas_network::miniprotocols::localstate::queries_v16::{
    self, BlockQuery, CommitteeAuthorization, DRep, FuturePParams, GovAction, LedgerQuery,
    NextEpochChange, Request, TaggedSet,
};

/// `[tag]`, the shape every one of these types starts with.
fn tagged(tag: u8) -> [u8; 2] {
    [0x81, tag]
}

fn assert_unknown_tag_is_an_error<T>(name: &str, first_unknown: u8)
where
    T: for<'b> minicbor::Decode<'b, ()> + std::fmt::Debug,
{
    for tag in [first_unknown, 0x17] {
        let result = minicbor::decode::<T>(&tagged(tag));
        assert!(result.is_err(), "{name} [{tag}] decoded as {result:?}");
    }
}

#[test]
fn drep_with_an_unknown_tag_is_an_error() {
    assert_eq!(
        minicbor::decode::<DRep>(&tagged(3)).unwrap(),
        DRep::AlwaysNoConfidence
    );
    assert_unknown_tag_is_an_error::<DRep>("DRep", 4);
}

#[test]
fn committee_authorization_with_an_unknown_tag_is_an_error() {
    assert_unknown_tag_is_an_error::<CommitteeAuthorization>("CommitteeAuthorization", 2);
}

#[test]
fn future_pparams_with_an_unknown_tag_is_an_error() {
    assert!(matches!(
        minicbor::decode::<FuturePParams>(&tagged(0)).unwrap(),
        FuturePParams::NoPParamsUpdate
    ));
    assert_unknown_tag_is_an_error::<FuturePParams>("FuturePParams", 3);
}

#[test]
fn gov_action_with_an_unknown_tag_is_an_error() {
    assert!(matches!(
        minicbor::decode::<GovAction>(&tagged(6)).unwrap(),
        GovAction::InfoAction
    ));
    assert_unknown_tag_is_an_error::<GovAction>("GovAction", 7);
}

#[test]
fn next_epoch_change_with_an_unknown_tag_is_an_error() {
    assert!(matches!(
        minicbor::decode::<NextEpochChange>(&tagged(3)).unwrap(),
        NextEpochChange::ToBeExpired
    ));
    assert_unknown_tag_is_an_error::<NextEpochChange>("NextEpochChange", 5);
}

/// A server decodes a client's `GetDRepStakeDistr` as a `Request`, so a DRep
/// with an unknown tag in its set is the client's input.
#[test]
fn a_query_with_an_unknown_drep_tag_is_an_error() {
    let query = Request::LedgerQuery(LedgerQuery::BlockQuery(
        6,
        BlockQuery::GetDRepStakeDistr(TaggedSet::from(BTreeSet::from([DRep::AlwaysAbstain]))),
    ));
    let mut bytes = minicbor::to_vec(&query).unwrap();
    assert!(minicbor::decode::<Request>(&bytes).is_ok());

    // `DRep::AlwaysAbstain` is `[2]`, the last two bytes.
    let n = bytes.len();
    assert_eq!(bytes[n - 2..], tagged(2));
    bytes[n - 1] = 4;

    assert!(minicbor::decode::<Request>(&bytes).is_err());
}

/// End to end: a node answering `get_drep_stake_distr` with an unknown DRep tag
/// makes the query fail with `InvalidCbor`.
#[cfg(unix)]
#[tokio::test]
async fn a_query_result_with_an_unknown_drep_tag_is_invalid_cbor() {
    use pallas_network::miniprotocols::{PROTOCOL_N2C_STATE_QUERY, localstate};
    use pallas_network::multiplexer::{Bearer, Plexer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn segment(payload: &[u8]) -> Vec<u8> {
        let mut segment = vec![0, 0, 0, 0];
        segment.extend((PROTOCOL_N2C_STATE_QUERY | 0x8000).to_be_bytes());
        segment.extend((payload.len() as u16).to_be_bytes());
        segment.extend(payload);
        segment
    }

    let (ours, mut node) = tokio::net::UnixStream::pair().unwrap();
    let mut plexer = Plexer::new(Bearer::Unix(ours));
    let channel = plexer.subscribe_client(PROTOCOL_N2C_STATE_QUERY);
    let plexer = plexer.spawn();
    let mut client = localstate::Client::new(channel);

    let node = tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        // MsgAcquire, answered with MsgAcquired.
        let _ = node.read(&mut buf).await.unwrap();
        node.write_all(&segment(&[0x81, 0x01])).await.unwrap();
        // MsgQuery, answered with MsgResult `[4, [{[4]: 1}]]`: the era wrapper
        // around a map whose only DRep has an unknown tag.
        let _ = node.read(&mut buf).await.unwrap();
        node.write_all(&segment(&[0x82, 0x04, 0x81, 0xa1, 0x81, 0x04, 0x01]))
            .await
            .unwrap();
        node
    });

    client.acquire(None).await.unwrap();

    let result = tokio::spawn(async move {
        queries_v16::get_drep_stake_distr(
            &mut client,
            6,
            TaggedSet::from(BTreeSet::from([DRep::AlwaysAbstain])),
        )
        .await
        .map(|_| ())
    })
    .await;

    let _node = node.await.unwrap();
    plexer.abort().await;

    match result {
        Ok(Err(localstate::ClientError::InvalidCbor(_))) => {}
        Ok(other) => panic!("expected InvalidCbor, got {other:?}"),
        Err(join) => panic!("the query panicked: {join}"),
    }
}
