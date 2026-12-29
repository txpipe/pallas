use thiserror::Error;
use tracing::debug;

use crate::miniprotocols::common::Point;
use crate::multiplexer;

use super::{Bitmaps, Message, State};

/// Errors produced by the Leios-fetch client agent.
#[derive(Error, Debug)]
pub enum ClientError {
    /// Tried to receive while we hold agency.
    #[error("attempted to receive message while agency is ours")]
    AgencyIsOurs,

    /// Tried to send while the peer holds agency.
    #[error("attempted to send message while agency is theirs")]
    AgencyIsTheirs,

    /// Inbound message is not valid for the current state.
    #[error("inbound message is not valid for current state")]
    InvalidInbound,

    /// Outbound message is not valid for the current state.
    #[error("outbound message is not valid for current state")]
    InvalidOutbound,

    /// Underlying multiplexer error.
    #[error("error while sending or receiving data through the multiplexer")]
    Plexer(#[source] multiplexer::Error),
}

/// Client agent for the LeiosFetch mini-protocol.
///
/// Inbound messages larger than [`MESSAGE_SIZE_LIMIT`](super::MESSAGE_SIZE_LIMIT)
/// fail with [`multiplexer::Error::Decoding`], unless
/// [`Self::disable_size_limits`] is called.
pub struct Client(State, multiplexer::ChannelBuffer);

impl Client {
    /// Create a new LeiosFetch client from a multiplexer agent channel.
    pub fn new(channel: multiplexer::AgentChannel) -> Self {
        Self(State::Idle, multiplexer::ChannelBuffer::new(channel))
    }

    /// Receive inbound messages of any size.
    ///
    /// By default a message larger than [`MESSAGE_SIZE_LIMIT`](super::MESSAGE_SIZE_LIMIT)
    /// fails with [`multiplexer::Error::Decoding`].
    pub fn disable_size_limits(&mut self) {
        self.1.set_size_limits(false);
    }

    fn size_limit(&self) -> usize {
        super::MESSAGE_SIZE_LIMIT
    }

    /// Get the current state of the client.
    pub fn state(&self) -> &State {
        &self.0
    }

    /// Check if the client is in the `Done` state.
    pub fn is_done(&self) -> bool {
        self.0 == State::Done
    }

    /// Check if the client currently holds agency.
    pub fn has_agency(&self) -> bool {
        matches!(self.state(), State::Idle)
    }

    fn assert_agency_is_ours(&self) -> Result<(), ClientError> {
        match self.state() {
            State::Idle => Ok(()),
            State::AwaitingBlock | State::AwaitingBlockTxs => Err(ClientError::AgencyIsTheirs),
            State::Done => Err(ClientError::InvalidOutbound),
        }
    }

    fn assert_agency_is_theirs(&self) -> Result<(), ClientError> {
        match self.state() {
            State::Idle => Err(ClientError::AgencyIsOurs),
            State::AwaitingBlock | State::AwaitingBlockTxs => Ok(()),
            State::Done => Err(ClientError::InvalidInbound),
        }
    }

    fn assert_outbound_state(&self, msg: &Message) -> Result<(), ClientError> {
        match (&self.0, msg) {
            (State::Idle, Message::BlockRequest(_)) => Ok(()),
            (State::Idle, Message::BlockTxsRequest(_, _)) => Ok(()),
            (State::Idle, Message::Done) => Ok(()),
            _ => Err(ClientError::InvalidOutbound),
        }
    }

    fn assert_inbound_state(&self, msg: &Message) -> Result<(), ClientError> {
        match (&self.0, msg) {
            (State::AwaitingBlock, Message::Block(_)) => Ok(()),
            (State::AwaitingBlockTxs, Message::BlockTxs(_)) => Ok(()),
            _ => Err(ClientError::InvalidInbound),
        }
    }

    /// Low-level send.
    pub async fn send_message(&mut self, msg: &Message) -> Result<(), ClientError> {
        self.assert_agency_is_ours()?;
        self.assert_outbound_state(msg)?;
        self.1
            .send_msg_chunks(msg)
            .await
            .map_err(ClientError::Plexer)?;

        Ok(())
    }

    /// Low-level receive.
    pub async fn recv_message(&mut self) -> Result<Message, ClientError> {
        self.assert_agency_is_theirs()?;
        let msg = self
            .1
            .recv_msg(Some(self.size_limit()))
            .await
            .map_err(ClientError::Plexer)?;
        self.assert_inbound_state(&msg)?;

        Ok(msg)
    }

    /// Send a `BlockRequest` for the endorser block at `point`.
    pub async fn send_block_request(&mut self, point: Point) -> Result<(), ClientError> {
        let msg = Message::BlockRequest(point);
        self.send_message(&msg).await?;
        self.0 = State::AwaitingBlock;

        Ok(())
    }

    /// Wait for the server's `Block` reply and return its raw bytes verbatim.
    pub async fn recv_block(&mut self) -> Result<Vec<u8>, ClientError> {
        match self.recv_message().await? {
            Message::Block(body) => {
                debug!("endorser block received");
                self.0 = State::Idle;
                Ok(body)
            }
            _ => Err(ClientError::InvalidInbound),
        }
    }

    /// Fetch the endorser block body at `point`, returning the bytes received
    /// inside tag 24 without re-encoding.
    pub async fn fetch_block(&mut self, point: Point) -> Result<Vec<u8>, ClientError> {
        self.send_block_request(point).await?;
        self.recv_block().await
    }

    /// Send a `BlockTxsRequest` for the transactions selected by `bitmaps`.
    pub async fn send_block_txs_request(
        &mut self,
        point: Point,
        bitmaps: Bitmaps,
    ) -> Result<(), ClientError> {
        let msg = Message::BlockTxsRequest(point, bitmaps);
        self.send_message(&msg).await?;
        self.0 = State::AwaitingBlockTxs;

        Ok(())
    }

    /// Wait for the server's `BlockTxs` reply and return each transaction's
    /// raw bytes verbatim.
    pub async fn recv_block_txs(&mut self) -> Result<Vec<Vec<u8>>, ClientError> {
        match self.recv_message().await? {
            Message::BlockTxs(txs) => {
                debug!("endorser block transactions received");
                self.0 = State::Idle;
                Ok(txs)
            }
            _ => Err(ClientError::InvalidInbound),
        }
    }

    /// Fetch the transactions selected by `bitmaps` from the endorser block at
    /// `point`, returning each transaction's bytes as received inside tag 24.
    pub async fn fetch_block_txs(
        &mut self,
        point: Point,
        bitmaps: Bitmaps,
    ) -> Result<Vec<Vec<u8>>, ClientError> {
        self.send_block_txs_request(point, bitmaps).await?;
        self.recv_block_txs().await
    }

    /// Send `Done` and transition the client to the `Done` state.
    pub async fn send_done(&mut self) -> Result<(), ClientError> {
        let msg = Message::Done;
        self.send_message(&msg).await?;
        self.0 = State::Done;

        Ok(())
    }
}
