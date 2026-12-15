// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! What a client hands the LP path to send.

use crate::client::lp::data::handler::pipeline::outbound::LpDestination;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::addressing::nodes::NodeIdentity;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use tokio::sync::mpsc;

pub(crate) type LpOutboundMessageSender = mpsc::Sender<LpOutboundMessage>;
pub(crate) type LpOutboundMessageReceiver = mpsc::Receiver<LpOutboundMessage>;

/// Who a message is for, and whether it can be answered.
#[derive(Clone, Copy, Debug)]
pub enum LpSendTo {
    /// Plain data to a recipient, which carries no sender tag and cannot be answered.
    Recipient(Recipient),

    /// Data in the conversation with a recipient, sent with this client's sender tag for it and
    /// kept supplied with reply SURBs while the conversation is active.
    Conversation(Recipient),

    /// Data to a sender tag, through the reply SURBs held for it.
    SenderTag(AnonymousSenderTag),
}

impl LpSendTo {
    /// Where the pipeline sends a message: a conversation's data goes to its recipient.
    pub(crate) fn destination(&self) -> LpDestination {
        match *self {
            LpSendTo::Recipient(recipient) | LpSendTo::Conversation(recipient) => {
                LpDestination::Recipient(Box::new(recipient))
            }
            LpSendTo::SenderTag(tag) => LpDestination::SenderTag(tag),
        }
    }
}

/// A message to send over LP, and everything about how it is sent.
///
/// Built with what the caller cares about; anything left out takes its default, which for the
/// gateway is the one this client registered with.
#[derive(Debug)]
pub struct LpOutboundMessage {
    pub(crate) data: Vec<u8>,

    pub(crate) to: LpSendTo,

    /// The gateway the message leaves through; `None` for this client's main gateway.
    pub(crate) gateway: Option<NodeIdentity>,
}

impl LpOutboundMessage {
    /// Send `data` to `recipient`, with no sender tag: it cannot be answered.
    pub fn to_recipient(recipient: Recipient, data: Vec<u8>) -> Self {
        Self::new(LpSendTo::Recipient(recipient), data)
    }

    /// Send `data` in the conversation with `recipient`, which can answer it.
    pub fn in_conversation_with(recipient: Recipient, data: Vec<u8>) -> Self {
        Self::new(LpSendTo::Conversation(recipient), data)
    }

    /// Send `data` to whoever sent a message with `tag`, through the reply SURBs held for it.
    pub fn to_sender_tag(tag: AnonymousSenderTag, data: Vec<u8>) -> Self {
        Self::new(LpSendTo::SenderTag(tag), data)
    }

    /// Leave through `gateway` rather than this client's main one.
    ///
    /// The client has to hold an LP session with it; a message for a gateway it has none with is
    /// dropped.
    #[must_use]
    pub fn via_gateway(mut self, gateway: NodeIdentity) -> Self {
        self.gateway = Some(gateway);
        self
    }

    fn new(to: LpSendTo, data: Vec<u8>) -> Self {
        LpOutboundMessage {
            data,
            to,
            gateway: None,
        }
    }
}
