// Copyright 2022-2023 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use nym_sdk::mixnet::InputMessage;
use nym_service_providers_common::RequestPath;
use nym_service_providers_common::interface::{
    ControlRequest, ControlResponse, ProviderInterfaceVersion, RequestVersion,
};
use nym_service_providers_common::lp::handler::outbound::ServiceProviderReply;
use nym_socks5_requests::{
    ConnectionId, SocketData, Socks5ProviderRequest, Socks5ProviderResponse, Socks5Request,
    Socks5RequestContent, Socks5Response, Socks5ResponseContent,
};
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::params::PacketType;
use nym_task::connections::TransmissionLane;
use std::fmt::{Debug, Formatter};

/// Generic data this service provider will send back to the mixnet via its connected native client.
/// It includes serialized socks5 proxy responses to its connected clients
/// as well as socks5 proxy requests to the stats collector.
pub(crate) struct MixnetMessage {
    pub(crate) address: MixnetAddress,
    pub(crate) data: Vec<u8>,
    pub(crate) connection_id: ConnectionId,
}

impl Debug for MixnetMessage {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} bytes to {:?} on connection_id {}",
            self.data.len(),
            self.address,
            self.connection_id
        )
    }
}

impl MixnetMessage {
    pub(crate) fn new_provider_response<A: Into<MixnetAddress>>(
        address: A,
        connection_id: ConnectionId,
        msg: Socks5ProviderResponse,
    ) -> Self {
        MixnetMessage {
            address: address.into(),
            data: msg.into_bytes(),
            connection_id,
        }
    }

    pub(crate) fn new_provider_request<A: Into<MixnetAddress>>(
        address: A,
        connection_id: ConnectionId,
        msg: Socks5ProviderRequest,
    ) -> Self {
        MixnetMessage {
            address: address.into(),
            data: msg.into_bytes(),
            connection_id,
        }
    }

    #[allow(unused)]
    pub(crate) fn new_network_data_request<A: Into<MixnetAddress>>(
        address: A,
        request_version: RequestVersion<Socks5Request>,
        connection_id: ConnectionId,
        content: Socks5RequestContent,
    ) -> Self {
        let msg = Socks5ProviderRequest::new_provider_data(
            request_version.provider_interface,
            Socks5Request::new(request_version.provider_protocol, content),
        );

        Self::new_provider_request(address, connection_id, msg)
    }

    pub(crate) fn new_network_data_response(
        address: MixnetAddress,
        request_version: RequestVersion<Socks5Request>,
        connection_id: ConnectionId,
        content: SocketData,
    ) -> Self {
        // TODO: simplify by providing better constructor for `PlaceholderResponse`
        let res = Socks5Response::new(
            request_version.provider_protocol,
            Socks5ResponseContent::NetworkData { content },
        );
        let msg =
            Socks5ProviderResponse::new_provider_data(request_version.provider_interface, res);

        Self::new_provider_response(address, connection_id, msg)
    }

    #[allow(dead_code)]
    pub(crate) fn new_control_request<A: Into<MixnetAddress>>(
        address: A,
        request_version: ProviderInterfaceVersion,
        content: ControlRequest,
    ) -> Self {
        let msg = Socks5ProviderRequest::new_control(request_version, content);
        // TODO: not sure what to think about 0 connection_id here...
        Self::new_provider_request(address, 0, msg)
    }

    #[allow(dead_code)]
    pub(crate) fn new_control_response<A: Into<MixnetAddress>>(
        address: A,
        response_version: ProviderInterfaceVersion,
        content: ControlResponse,
    ) -> Self {
        let msg = Socks5ProviderResponse::new_control(response_version, content);
        // TODO: not sure what to think about 0 connection_id here...
        Self::new_provider_response(address, 0, msg)
    }

    pub(crate) fn new_connection_error(
        address: MixnetAddress,
        request_version: RequestVersion<Socks5Request>,
        connection_id: ConnectionId,
        error_message: String,
    ) -> Self {
        // TODO: simplify by providing better constructor for `PlaceholderResponse`
        let res = Socks5Response::new_connection_error(
            request_version.provider_protocol,
            connection_id,
            error_message,
        );
        let msg =
            Socks5ProviderResponse::new_provider_data(request_version.provider_interface, res);

        Self::new_provider_response(address, connection_id, msg)
    }

    // TODO: the naming is awful, but naming things is difficult...
    pub(crate) fn new_network_data_response_content(
        address: MixnetAddress,
        request_version: RequestVersion<Socks5Request>,
        seq: u64,
        connection_id: ConnectionId,
        data: Vec<u8>,
        closed_socket: bool,
    ) -> Self {
        let response_content = SocketData::new(seq, connection_id, closed_socket, data);
        Self::new_network_data_response(address, request_version, connection_id, response_content)
    }

    #[allow(unused)]
    pub(crate) fn data_size(&self) -> usize {
        self.data.len()
    }

    /// Turn this into something sendable, on whichever transport its address names.
    pub(crate) fn into_outgoing(self, packet_type: PacketType) -> OutgoingMessage {
        let through_mixnet = |message| {
            OutgoingMessage::Mixnet(Box::new(InputMessage::MessageWrapper {
                message: Box::new(message),
                packet_type,
            }))
        };

        match self.address {
            MixnetAddress::Known(recipient) => through_mixnet(InputMessage::Regular {
                recipient: *recipient,
                data: self.data,
                lane: TransmissionLane::ConnectionId(self.connection_id),
                max_retransmissions: None,
            }),
            MixnetAddress::Anonymous(sender_tag) => through_mixnet(InputMessage::Reply {
                recipient_tag: sender_tag,
                data: self.data,
                lane: TransmissionLane::ConnectionId(self.connection_id),
                max_retransmissions: None,
            }),
            // an LP reply never goes near the mixnet client, so it never becomes an `InputMessage`
            MixnetAddress::Lewes(sender_tag) => OutgoingMessage::Lewes(ServiceProviderReply {
                data: self.data,
                to: sender_tag,
            }),
        }
    }
}

/// A reply on its way out, and the path it takes.
pub(crate) enum OutgoingMessage {
    /// Through the mixnet client.
    Mixnet(Box<InputMessage>),

    /// Straight to the gateway hosting us, over the channel between the two.
    Lewes(ServiceProviderReply),
}

/// A return address is a way to send a message back to the original sender. It can be either
/// an explicitly known Recipient, or a surb AnonymousSenderTag.
///
/// It names the *transport* as well as the peer, because those are the same question answered
/// once: a request that arrived over LP is answered over LP. Built once per connection, from the
/// request that opened it, and cloned into every response on it - so nothing downstream has to know
/// how its connection began.
#[derive(Debug, Clone)]
pub enum MixnetAddress {
    Known(Box<Recipient>),
    Anonymous(AnonymousSenderTag),

    /// Reached over LP, and answered through the reply SURBs held for the sender's tag.
    Lewes(AnonymousSenderTag),
}
impl MixnetAddress {
    /// The way back to whoever sent a request that arrived on `path`, if there is one.
    pub fn new(
        path: RequestPath,
        explicit_return_address: Option<Recipient>,
        sender_tag: Option<AnonymousSenderTag>,
    ) -> Option<Self> {
        match path {
            // if somehow we received both, always prefer the explicit address since it's way easier to use
            RequestPath::Legacy => explicit_return_address
                .map(|recipient| MixnetAddress::Known(Box::new(recipient)))
                .or(sender_tag.map(MixnetAddress::Anonymous)),
            // LP answers only through reply SURBs, so an address named in the request is not used
            RequestPath::Lp => sender_tag.map(MixnetAddress::Lewes),
        }
    }
}

impl From<Recipient> for MixnetAddress {
    fn from(recipient: Recipient) -> Self {
        MixnetAddress::Known(Box::new(recipient))
    }
}

impl From<AnonymousSenderTag> for MixnetAddress {
    fn from(sender_tag: AnonymousSenderTag) -> Self {
        MixnetAddress::Anonymous(sender_tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_crypto::asymmetric::{ed25519, x25519};
    use nym_test_utils::helpers::deterministic_rng;

    /// LP answers only through reply SURBs, so an address a request over LP names is never the way
    /// back, with or without a sender tag beside it.
    #[test]
    fn a_request_over_lp_is_answered_by_its_tag_and_never_at_a_named_address() {
        let named = named_address();
        let tag = AnonymousSenderTag::new_random(&mut deterministic_rng());

        assert!(matches!(
            MixnetAddress::new(RequestPath::Lp, Some(named), Some(tag)),
            Some(MixnetAddress::Lewes(lewes)) if lewes == tag
        ));
        assert!(MixnetAddress::new(RequestPath::Lp, Some(named), None).is_none());
    }

    /// On the classic path a named address is the way back, and the sender tag only when the
    /// request names none.
    #[test]
    fn a_legacy_request_is_answered_at_its_named_address_and_by_its_tag_only_without_one() {
        let named = named_address();
        let tag = AnonymousSenderTag::new_random(&mut deterministic_rng());

        assert!(matches!(
            MixnetAddress::new(RequestPath::Legacy, Some(named), Some(tag)),
            Some(MixnetAddress::Known(known)) if *known == named
        ));
        assert!(matches!(
            MixnetAddress::new(RequestPath::Legacy, None, Some(tag)),
            Some(MixnetAddress::Anonymous(anonymous)) if anonymous == tag
        ));
        assert!(MixnetAddress::new(RequestPath::Legacy, None, None).is_none());
    }

    /// An address a request can name.
    fn named_address() -> Recipient {
        let mut rng = deterministic_rng();
        Recipient::new(
            *ed25519::KeyPair::new(&mut rng).public_key(),
            *x25519::KeyPair::new(&mut rng).public_key(),
            *ed25519::KeyPair::new(&mut rng).public_key(),
        )
    }
}
