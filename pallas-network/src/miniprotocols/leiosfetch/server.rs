use thiserror::Error;

use crate::miniprotocols::common::Point;
use crate::multiplexer;

use super::{Bitmaps, Message, State};

/// Errors produced by the Leios-fetch server agent.
#[derive(Error, Debug)]
pub enum ServerError {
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

/// Request a client just sent to the Leios-fetch server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientRequest {
    /// Client asked for an endorser block body at the given point.
    Block(Point),
    /// Client asked for bitmap-selected transactions of an endorser block.
    BlockTxs(Point, Bitmaps),
}

/// Server agent for the LeiosFetch mini-protocol.
///
/// Inbound messages larger than [`MESSAGE_SIZE_LIMIT`](super::MESSAGE_SIZE_LIMIT)
/// fail with [`multiplexer::Error::Decoding`], unless
/// [`Self::disable_size_limits`] is called.
pub struct Server(State, multiplexer::ChannelBuffer);

impl Server {
    /// Create a new LeiosFetch server from a multiplexer agent channel.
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

    /// Get the current state of the server.
    pub fn state(&self) -> &State {
        &self.0
    }

    /// Check if the server is in the `Done` state.
    pub fn is_done(&self) -> bool {
        self.0 == State::Done
    }

    /// Check if the server currently holds agency.
    pub fn has_agency(&self) -> bool {
        matches!(self.state(), State::AwaitingBlock | State::AwaitingBlockTxs)
    }

    fn assert_agency_is_ours(&self) -> Result<(), ServerError> {
        match self.state() {
            State::AwaitingBlock | State::AwaitingBlockTxs => Ok(()),
            State::Idle => Err(ServerError::AgencyIsTheirs),
            State::Done => Err(ServerError::InvalidOutbound),
        }
    }

    fn assert_agency_is_theirs(&self) -> Result<(), ServerError> {
        match self.state() {
            State::Idle => Ok(()),
            State::AwaitingBlock | State::AwaitingBlockTxs => Err(ServerError::AgencyIsOurs),
            State::Done => Err(ServerError::InvalidInbound),
        }
    }

    fn assert_outbound_state(&self, msg: &Message) -> Result<(), ServerError> {
        match (&self.0, msg) {
            (State::AwaitingBlock, Message::Block(_)) => Ok(()),
            (State::AwaitingBlockTxs, Message::BlockTxs(_)) => Ok(()),
            _ => Err(ServerError::InvalidOutbound),
        }
    }

    fn assert_inbound_state(&self, msg: &Message) -> Result<(), ServerError> {
        match (&self.0, msg) {
            (State::Idle, Message::BlockRequest(_)) => Ok(()),
            (State::Idle, Message::BlockTxsRequest(_, _)) => Ok(()),
            (State::Idle, Message::Done) => Ok(()),
            _ => Err(ServerError::InvalidInbound),
        }
    }

    /// Low-level send.
    pub async fn send_message(&mut self, msg: &Message) -> Result<(), ServerError> {
        self.assert_agency_is_ours()?;
        self.assert_outbound_state(msg)?;
        self.1
            .send_msg_chunks(msg)
            .await
            .map_err(ServerError::Plexer)?;

        Ok(())
    }

    /// Low-level receive.
    pub async fn recv_message(&mut self) -> Result<Message, ServerError> {
        self.assert_agency_is_theirs()?;
        let msg = self
            .1
            .recv_msg(Some(self.size_limit()))
            .await
            .map_err(ServerError::Plexer)?;
        self.assert_inbound_state(&msg)?;

        Ok(msg)
    }

    /// Receive a request from the client while the protocol is in `Idle`.
    ///
    /// Transitions to `AwaitingBlock` or `AwaitingBlockTxs` for requests, or
    /// returns `Ok(None)` and transitions to `Done` on `Message::Done`.
    pub async fn recv_while_idle(&mut self) -> Result<Option<ClientRequest>, ServerError> {
        match self.recv_message().await? {
            Message::BlockRequest(point) => {
                self.0 = State::AwaitingBlock;
                Ok(Some(ClientRequest::Block(point)))
            }
            Message::BlockTxsRequest(point, bitmaps) => {
                self.0 = State::AwaitingBlockTxs;
                Ok(Some(ClientRequest::BlockTxs(point, bitmaps)))
            }
            Message::Done => {
                self.0 = State::Done;
                Ok(None)
            }
            _ => Err(ServerError::InvalidInbound),
        }
    }

    /// Send an endorser block body and transition back to `Idle`.
    pub async fn send_block(&mut self, body: Vec<u8>) -> Result<(), ServerError> {
        let msg = Message::Block(body);
        self.send_message(&msg).await?;
        self.0 = State::Idle;

        Ok(())
    }

    /// Send the requested transaction bodies and transition back to `Idle`.
    pub async fn send_block_txs(&mut self, txs: Vec<Vec<u8>>) -> Result<(), ServerError> {
        let msg = Message::BlockTxs(txs);
        self.send_message(&msg).await?;
        self.0 = State::Idle;

        Ok(())
    }
}
