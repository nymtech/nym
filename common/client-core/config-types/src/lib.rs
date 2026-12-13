// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_config::defaults::NymNetworkDetails;
use nym_config::serde_helpers::{de_maybe_stringified, ser_maybe_stringified};
use nym_sphinx_addressing::Recipient;
use nym_sphinx_params::{PacketSize, PacketType};
use nym_statistics_common::types::SessionType;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::num::{NonZero, NonZeroUsize};
use std::time::Duration;
use url::Url;

#[cfg(feature = "disk-persistence")]
pub mod disk_persistence;
pub mod error;
pub mod old;

pub use error::ConfigUpgradeFailure;

// 'DEBUG'
const DEFAULT_ACK_WAIT_MULTIPLIER: f64 = 1.5;

const DEFAULT_ACK_WAIT_ADDITION: Duration = Duration::from_millis(1_500);
const DEFAULT_LOOP_COVER_STREAM_AVERAGE_DELAY: Duration = Duration::from_millis(200);
const DEFAULT_MESSAGE_STREAM_AVERAGE_DELAY: Duration = Duration::from_millis(20);
const DEFAULT_AVERAGE_PACKET_DELAY: Duration = Duration::from_millis(15);
const DEFAULT_TOPOLOGY_REFRESH_RATE: Duration = Duration::from_secs(5 * 60); // every 5min
const DEFAULT_TOPOLOGY_RESOLUTION_TIMEOUT: Duration = Duration::from_millis(5_000);

// the same values as our current (10.06.24) blacklist
const DEFAULT_MIN_MIXNODE_PERFORMANCE: u8 = 50;
const DEFAULT_MIN_GATEWAY_PERFORMANCE: u8 = 50;

const DEFAULT_MAX_STARTUP_GATEWAY_WAITING_PERIOD: Duration = Duration::from_secs(70 * 60); // 70min -> full epoch (1h) + a bit of overhead
const DEFAULT_MAX_STARTUP_TOPOLOGY_WAITING_PERIOD: Duration = Duration::from_secs(70 * 60); // 70min -> full epoch (1h) + a bit of overhead

// Set this to a high value for now, so that we don't risk sporadic timeouts that might cause
// bought bandwidth tokens to not have time to be spent; Once we remove the gateway from the
// bandwidth bridging protocol, we can come back to a smaller timeout value
const DEFAULT_GATEWAY_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

const DEFAULT_COVER_TRAFFIC_PRIMARY_SIZE_RATIO: f64 = 0.70;

// reply-surbs related:

// define when to request
// clients/client-core/src/client/replies/reply_storage/surb_storage.rs
const DEFAULT_MINIMUM_REPLY_SURB_STORAGE_THRESHOLD: usize = 10;
const DEFAULT_MAXIMUM_REPLY_SURB_STORAGE_THRESHOLD: usize = 200;
const DEFAULT_MINIMUM_REPLY_SURB_THRESHOLD_BUFFER: usize = 0;

// define how much to request at once
// clients/client-core/src/client/replies/reply_controller.rs
const DEFAULT_MINIMUM_REPLY_SURB_REQUEST_SIZE: u32 = 10;
const DEFAULT_MAXIMUM_REPLY_SURB_REQUEST_SIZE: u32 = 50;

const DEFAULT_MAXIMUM_ALLOWED_SURB_REQUEST_SIZE: u32 = 500;

const DEFAULT_MAXIMUM_REPLY_SURB_REREQUEST_WAITING_PERIOD: Duration = Duration::from_secs(10);
const DEFAULT_MAXIMUM_REPLY_SURB_DROP_WAITING_PERIOD: Duration = Duration::from_secs(5 * 60);
const DEFAULT_MAXIMUM_REPLY_SURB_REREQUESTS: usize = 5;

// 24 hours
const DEFAULT_MAXIMUM_REPLY_KEY_AGE: Duration = Duration::from_secs(24 * 60 * 60);

// lewes protocol related

const DEFAULT_LP_WORKER_THREADS: usize = 1;

/// `[::]:0` takes an ephemeral port on every interface, which is what the LP data socket wants:
/// gateways answer to whatever address a packet came from, so nothing has to know it in advance.
///
/// The socket is made dual-stack when it is bound, so IPv4 gateways are reachable through it
const DEFAULT_LP_DATA_SOCKET_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0);

/// Unspecified, so a control connection leaves from wherever the OS routes it. Nothing needs to
/// know the address in advance - a gateway answers on the connection it was given.
const DEFAULT_LP_CONTROL_SOCKET_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0);

// what a nym-node allows itself when dialling its peers - see its `LpDebug`
const DEFAULT_LP_DIAL_BACKOFF_INITIAL: Duration = Duration::from_secs(1);
const DEFAULT_LP_DIAL_BACKOFF_MAX: Duration = Duration::from_secs(60);
const DEFAULT_LP_MAX_CONCURRENT_HANDSHAKES: NonZeroUsize =
    NonZero::new(50).expect("0 in a non zero type");

// stats reporting related

/// Time interval between reporting statistics to the given provider if it exists
const STATS_REPORT_INTERVAL_SECS: Duration = Duration::from_secs(300);

use crate::error::InvalidTrafficModeFailure;

#[derive(Debug, Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub client: Client,

    #[serde(default)]
    pub debug: DebugConfig,
}

impl Config {
    pub fn new<S1, S2>(id: S1, version: S2) -> Self
    where
        S1: Into<String>,
        S2: Into<String>,
    {
        Config {
            client: Client::new_default(id, version),
            debug: Default::default(),
        }
    }

    pub fn from_client_config(client: Client, debug: DebugConfig) -> Self {
        Config { client, debug }
    }

    pub fn validate(&self) -> bool {
        self.debug.validate()
    }

    pub fn with_debug_config(mut self, debug: DebugConfig) -> Self {
        self.debug = debug;
        self
    }

    pub fn with_disabled_credentials(mut self, disabled_credentials_mode: bool) -> Self {
        self.client.disabled_credentials_mode = disabled_credentials_mode;
        self
    }

    pub fn with_custom_nyxd(mut self, urls: Vec<Url>) -> Self {
        self.client.nyxd_urls = urls;
        self
    }

    pub fn set_custom_nyxd(&mut self, nyxd_urls: Vec<Url>) {
        self.client.nyxd_urls = nyxd_urls;
    }

    pub fn with_custom_nym_apis(mut self, nym_api_urls: Vec<Url>) -> Self {
        self.client.nym_api_urls = nym_api_urls;
        self
    }

    pub fn set_custom_nym_apis(&mut self, nym_api_urls: Vec<Url>) {
        self.client.nym_api_urls = nym_api_urls;
    }

    pub fn with_high_default_traffic_volume(mut self, enabled: bool) -> Self {
        if enabled {
            self.set_high_default_traffic_volume();
        }
        self
    }

    pub fn with_packet_type(mut self, packet_type: PacketType) -> Self {
        self.debug.traffic.packet_type = packet_type;
        self
    }

    pub fn with_enabled_stats_reporting_address(mut self, address: Recipient) -> Self {
        self.debug.stats_reporting.provider_address = Some(address);
        self.debug.stats_reporting.enabled = true; //since we are overriding the address, we assume the reporting should be enabled
        self
    }

    pub fn with_forget_me(mut self, forget_me: ForgetMe) -> Self {
        self.debug.forget_me = forget_me;
        self
    }

    // TODO: this should be refactored properly
    // as of 12.09.23 the below is true (not sure how this comment will rot in the future)
    // medium_toggle:
    // - sets secondary packet size to 16kb
    // - disables poisson distribution of the main traffic stream
    // - sets the cover traffic stream to 1 packet / 5s (on average)
    // - disables per hop delay
    //
    // fastmode (to be renamed to `fast-poisson`):
    // - sets average per hop delay to 10ms
    // - sets the cover traffic stream to 1 packet / 2000s (on average); for all intents and purposes it disables the stream
    // - sets the poisson distribution of the main traffic stream to 4ms, i.e. 250 packets / s on average
    //
    // no_cover:
    // - disables poisson distribution of the main traffic stream
    // - disables the secondary cover traffic stream
    #[doc(hidden)]
    pub fn try_apply_traffic_modes(
        &mut self,
        disable_poisson_process: bool,
        medium_toggle: bool,
        fast_mode: bool,
        no_cover: bool,
    ) -> Result<(), InvalidTrafficModeFailure> {
        if disable_poisson_process {
            self.set_no_poisson_process()
        }

        if medium_toggle {
            if fast_mode {
                return Err(InvalidTrafficModeFailure::MediumToggleWithFastMode);
            }
            if no_cover {
                return Err(InvalidTrafficModeFailure::MediumToggleWithNoCover);
            }

            self.set_experimental_medium_toggle();
        }

        if fast_mode {
            self.set_high_default_traffic_volume()
        }

        if no_cover {
            self.set_no_cover_traffic();
        }

        Ok(())
    }

    // r[impl delay.named-settings]
    pub fn set_high_default_traffic_volume(&mut self) {
        self.debug.traffic.average_packet_delay = Duration::from_millis(10);
        // basically don't really send cover messages
        self.debug.cover_traffic.loop_cover_traffic_average_delay =
            Duration::from_millis(2_000_000);
        // 250 "real" messages / s
        self.debug.traffic.message_sending_average_delay = Duration::from_millis(4);
    }

    /// Enable medium mixnet traffic, for experiments only.
    /// This includes things like disabling cover traffic, no per hop delays, etc.
    #[doc(hidden)]
    pub fn set_experimental_medium_toggle(&mut self) {
        self.set_no_cover_traffic_with_keepalive();
        self.set_no_per_hop_delays();
        self.debug.traffic.secondary_packet_size = Some(PacketSize::ExtendedPacket16);
    }

    pub fn with_disabled_poisson_process(mut self, disabled: bool) -> Self {
        if disabled {
            self.set_no_poisson_process()
        }
        self
    }

    pub fn set_no_poisson_process(&mut self) {
        self.debug.traffic.disable_main_poisson_packet_distribution = true;
    }

    pub fn with_disabled_cover_traffic(mut self, disabled: bool) -> Self {
        if disabled {
            self.set_no_cover_traffic()
        }
        self
    }

    // r[impl cover.defaults-and-settings]
    pub fn set_no_cover_traffic(&mut self) {
        self.debug.cover_traffic.disable_loop_cover_traffic_stream = true;
        self.debug.traffic.disable_main_poisson_packet_distribution = true;
    }

    pub fn with_disabled_cover_traffic_with_keepalive(mut self, disabled: bool) -> Self {
        if disabled {
            self.set_no_cover_traffic_with_keepalive()
        }
        self
    }
    pub fn set_no_cover_traffic_with_keepalive(&mut self) {
        self.debug.traffic.disable_main_poisson_packet_distribution = true;
        self.debug.cover_traffic.loop_cover_traffic_average_delay = Duration::from_secs(5);
    }

    pub fn with_disabled_topology_refresh(mut self, disable_topology_refresh: bool) -> Self {
        self.debug.topology.disable_refreshing = disable_topology_refresh;
        self
    }

    pub fn with_no_per_hop_delays(mut self, no_per_hop_delays: bool) -> Self {
        if no_per_hop_delays {
            self.set_no_per_hop_delays()
        }
        self
    }

    // r[impl delay.named-settings]
    pub fn set_no_per_hop_delays(&mut self) {
        self.debug.traffic.average_packet_delay = Duration::ZERO;
        self.debug.acknowledgements.average_ack_delay = Duration::ZERO;
    }

    pub fn with_secondary_packet_size(mut self, secondary_packet_size: Option<PacketSize>) -> Self {
        self.set_secondary_packet_size(secondary_packet_size);
        self
    }

    pub fn set_secondary_packet_size(&mut self, secondary_packet_size: Option<PacketSize>) {
        self.debug.traffic.secondary_packet_size = secondary_packet_size;
    }

    pub fn set_custom_version(&mut self, version: &str) {
        self.client.version = version.to_string();
    }

    pub fn get_id(&self) -> String {
        self.client.id.clone()
    }

    pub fn get_disabled_credentials_mode(&self) -> bool {
        self.client.disabled_credentials_mode
    }

    pub fn get_validator_endpoints(&self) -> Vec<Url> {
        self.client.nyxd_urls.clone()
    }

    pub fn get_nym_api_endpoints(&self) -> Vec<Url> {
        self.client.nym_api_urls.clone()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Serialize)]
// note: the deny_unknown_fields is VITAL here to allow upgrades from v1.1.20_2
#[serde(deny_unknown_fields)]
pub struct Client {
    /// Version of the client for which this configuration was created.
    pub version: String,

    /// ID specifies the human readable ID of this particular client.
    pub id: String,

    /// Indicates whether this client is running in a disabled credentials mode, thus attempting
    /// to claim bandwidth without presenting bandwidth credentials.
    // TODO: this should be moved to `debug.gateway_connection`
    #[serde(default)]
    pub disabled_credentials_mode: bool,

    /// Addresses to nyxd validators via which the client can communicate with the chain.
    #[serde(alias = "validator_urls")]
    pub nyxd_urls: Vec<Url>,

    /// Addresses to APIs running on validator from which the client gets the view of the network.
    #[serde(alias = "validator_api_urls")]
    pub nym_api_urls: Vec<Url>,
}

impl Client {
    pub fn new_default<S1, S2>(id: S1, version: S2) -> Self
    where
        S1: Into<String>,
        S2: Into<String>,
    {
        let network = NymNetworkDetails::new_mainnet();
        let nyxd_urls = network
            .endpoints
            .iter()
            .map(|validator| validator.nyxd_url())
            .collect();
        let nym_api_urls = network
            .endpoints
            .iter()
            .filter_map(|validator| validator.api_url())
            .collect::<Vec<_>>();

        Client {
            version: version.into(),
            id: id.into(),
            disabled_credentials_mode: true,
            nyxd_urls,
            nym_api_urls,
        }
    }

    pub fn new<S: Into<String>>(
        id: S,
        version: S,
        disabled_credentials_mode: bool,
        nyxd_urls: Vec<Url>,
        nym_api_urls: Vec<Url>,
    ) -> Self {
        Client {
            version: version.into(),
            id: id.into(),
            disabled_credentials_mode,
            nyxd_urls,
            nym_api_urls,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Traffic {
    /// The parameter of Poisson distribution determining how long, on average,
    /// sent packet is going to be delayed at any given mix node.
    /// So for a packet going through three mix nodes, on average, it will take three times this value
    /// until the packet reaches its destination.
    pub average_packet_delay: Duration,

    /// The parameter of Poisson distribution determining how long, on average,
    /// it is going to take another 'real traffic stream' message to be sent.
    /// If no real packets are available and cover traffic is enabled,
    /// a loop cover message is sent instead in order to preserve the rate.
    pub message_sending_average_delay: Duration,

    /// Controls whether the main packet stream constantly produces packets according to the predefined
    /// poisson distribution.
    pub disable_main_poisson_packet_distribution: bool,

    /// Specify whether route selection should be determined by the packet header.
    pub deterministic_route_selection: bool,

    /// Specify how many times particular packet can be retransmitted
    /// None - no limit
    pub maximum_number_of_retransmissions: Option<u32>,

    /// Specifies the packet size used for sent messages.
    /// Do not override it unless you understand the consequences of that change.
    pub primary_packet_size: PacketSize,

    /// Specifies the optional auxiliary packet size for optimizing message streams.
    /// Note that its use decreases overall anonymity.
    /// Do not set it unless you understand the consequences of that change.
    pub secondary_packet_size: Option<PacketSize>,

    /// Specify whether any constructed sphinx packets should use the legacy format,
    /// where the payload keys are explicitly attached rather than using the seeds
    /// this affects any forward packets, acks and reply surbs
    /// this flag should remain disabled until sufficient number of nodes on the network has upgraded
    /// and support updated format.
    /// in the case of reply surbs, the recipient must also understand the new encoding
    pub use_legacy_sphinx_format: bool,

    pub packet_type: PacketType,

    /// Indicates whether to mix hops or not. If mix hops are enabled, traffic
    /// will be routed as usual, to the entry gateway, through three mix nodes, egressing
    /// through the exit gateway. If mix hops are disabled, traffic will be routed directly
    /// from the entry gateway to the exit gateway, bypassing the mix nodes.
    ///
    /// This overrides the `use_legacy_sphinx_format` setting as reduced mix hops
    /// requires use of the updated SURB packet format.
    pub disable_mix_hops: bool,
}

impl Traffic {
    pub fn validate(&self) -> bool {
        if let Some(secondary_packet_size) = self.secondary_packet_size {
            if secondary_packet_size == PacketSize::AckPacket
                || secondary_packet_size == self.primary_packet_size
            {
                return false;
            }
        }
        true
    }
}

impl Default for Traffic {
    // r[impl delay.per-hop-exponential]
    // r[impl cover.same-format]
    fn default() -> Self {
        Traffic {
            average_packet_delay: DEFAULT_AVERAGE_PACKET_DELAY,
            message_sending_average_delay: DEFAULT_MESSAGE_STREAM_AVERAGE_DELAY,
            disable_main_poisson_packet_distribution: false,
            deterministic_route_selection: false,
            maximum_number_of_retransmissions: None,
            primary_packet_size: PacketSize::RegularPacket,
            secondary_packet_size: None,
            packet_type: PacketType::Mix,

            // we should use the legacy format until sufficient number of nodes understand the
            // improved encoding
            use_legacy_sphinx_format: true,
            disable_mix_hops: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CoverTraffic {
    /// The parameter of Poisson distribution determining how long, on average,
    /// it is going to take for another loop cover traffic message to be sent.
    #[serde(with = "humantime_serde")]
    pub loop_cover_traffic_average_delay: Duration,

    /// Specifies the ratio of `primary_packet_size` to `secondary_packet_size` used in cover traffic.
    /// Only applicable if `secondary_packet_size` is enabled.
    pub cover_traffic_primary_size_ratio: f64,

    /// Controls whether the dedicated loop cover traffic stream should be enabled.
    /// (and sending packets, on average, every [Self::loop_cover_traffic_average_delay])
    pub disable_loop_cover_traffic_stream: bool,
}

impl Default for CoverTraffic {
    // r[impl cover.loop-exponential]
    fn default() -> Self {
        CoverTraffic {
            loop_cover_traffic_average_delay: DEFAULT_LOOP_COVER_STREAM_AVERAGE_DELAY,
            cover_traffic_primary_size_ratio: DEFAULT_COVER_TRAFFIC_PRIMARY_SIZE_RATIO,
            disable_loop_cover_traffic_stream: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct GatewayConnection {
    /// How long we're willing to wait for a response to a message sent to the gateway,
    /// before giving up on it.
    #[serde(with = "humantime_serde")]
    pub gateway_response_timeout: Duration,
}

impl Default for GatewayConnection {
    fn default() -> Self {
        GatewayConnection {
            gateway_response_timeout: DEFAULT_GATEWAY_RESPONSE_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Acknowledgements {
    /// The parameter of Poisson distribution determining how long, on average,
    /// sent acknowledgement is going to be delayed at any given mix node.
    /// So for an ack going through three mix nodes, on average, it will take three times this value
    /// until the packet reaches its destination.
    #[serde(with = "humantime_serde")]
    pub average_ack_delay: Duration,

    /// Value multiplied with the expected round trip time of an acknowledgement packet before
    /// it is assumed it was lost and retransmission of the data packet happens.
    /// In an ideal network with 0 latency, this value would have been 1.
    pub ack_wait_multiplier: f64,

    /// Value added to the expected round trip time of an acknowledgement packet before
    /// it is assumed it was lost and retransmission of the data packet happens.
    /// In an ideal network with 0 latency, this value would have been 0.
    #[serde(with = "humantime_serde")]
    pub ack_wait_addition: Duration,
}

impl Default for Acknowledgements {
    // r[impl delay.acks-replies-cover]
    fn default() -> Self {
        Acknowledgements {
            average_ack_delay: DEFAULT_AVERAGE_PACKET_DELAY,
            ack_wait_multiplier: DEFAULT_ACK_WAIT_MULTIPLIER,
            ack_wait_addition: DEFAULT_ACK_WAIT_ADDITION,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Topology {
    /// The uniform delay every which clients are querying the directory server
    /// to try to obtain a compatible network topology to send sphinx packets through.
    #[serde(with = "humantime_serde")]
    pub topology_refresh_rate: Duration,

    /// During topology refresh, test packets are sent through every single possible network
    /// path. This timeout determines waiting period until it is decided that the packet
    /// did not reach its destination.
    #[serde(with = "humantime_serde")]
    pub topology_resolution_timeout: Duration,

    /// Specifies whether the client should not refresh the network topology after obtaining
    /// the first valid instance.
    /// Supersedes `topology_refresh_rate_ms`.
    pub disable_refreshing: bool,

    /// Defines how long the client is going to wait on startup for its gateway to come online,
    /// before abandoning the procedure.
    #[serde(with = "humantime_serde")]
    pub max_startup_gateway_waiting_period: Duration,

    /// Defines how long the client is going to wait on startup for minimal topology to become online,
    /// before abandoning the procedure.
    #[serde(with = "humantime_serde")]
    pub max_startup_network_waiting_period: Duration,

    /// Specifies a minimum performance of a mixnode that is used on route construction.
    /// This setting is only applicable when `NymApi` topology is used.
    pub minimum_mixnode_performance: u8,

    /// Specifies a minimum performance of a gateway that is used on route construction.
    /// This setting is only applicable when `NymApi` topology is used.
    pub minimum_gateway_performance: u8,

    /// Specifies whether this client should attempt to retrieve all available network nodes
    /// as opposed to just active mixnodes/gateways.
    pub use_extended_topology: bool,

    /// Specifies whether this client should ignore the current epoch role of the target egress node
    /// when constructing the final hop packets.
    pub ignore_egress_epoch_role: bool,

    /// Specifies whether this client should ignore the current epoch role of the ingress node
    /// when attempting to establish new connection
    pub ignore_ingress_epoch_role: bool,
}

impl Default for Topology {
    fn default() -> Self {
        Topology {
            topology_refresh_rate: DEFAULT_TOPOLOGY_REFRESH_RATE,
            topology_resolution_timeout: DEFAULT_TOPOLOGY_RESOLUTION_TIMEOUT,
            disable_refreshing: false,
            max_startup_gateway_waiting_period: DEFAULT_MAX_STARTUP_GATEWAY_WAITING_PERIOD,
            max_startup_network_waiting_period: DEFAULT_MAX_STARTUP_TOPOLOGY_WAITING_PERIOD,
            minimum_mixnode_performance: DEFAULT_MIN_MIXNODE_PERFORMANCE,
            minimum_gateway_performance: DEFAULT_MIN_GATEWAY_PERFORMANCE,
            use_extended_topology: false,

            ignore_egress_epoch_role: true,
            ignore_ingress_epoch_role: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReplySurbs {
    /// Defines the minimum number of reply surbs the client wants to keep in its storage at all times.
    /// It can only allow to go below that value if its to request additional reply surbs.
    pub minimum_reply_surb_storage_threshold: usize,

    /// Defines the maximum number of reply surbs the client wants to keep in its storage at any times.
    pub maximum_reply_surb_storage_threshold: usize,

    /// Defines the soft threshold ontop of the minimum reply surb storage threshold for when the client
    /// should proactively request additional reply surbs.
    pub minimum_reply_surb_threshold_buffer: usize,

    /// Defines the minimum number of reply surbs the client would request.
    pub minimum_reply_surb_request_size: u32,

    /// Defines the maximum number of reply surbs the client would request.
    pub maximum_reply_surb_request_size: u32,

    /// Defines the maximum number of reply surbs a remote party is allowed to request from this client at once.
    pub maximum_allowed_reply_surb_request_size: u32,

    /// Defines maximum amount of time the client is going to wait for reply surbs before explicitly asking
    /// for more even though in theory they wouldn't need to.
    #[serde(with = "humantime_serde")]
    pub maximum_reply_surb_rerequest_waiting_period: Duration,

    /// Defines maximum amount of time the client is going to wait for reply surbs before
    /// deciding it's never going to get them and would drop all pending messages
    #[serde(with = "humantime_serde")]
    pub maximum_reply_surb_drop_waiting_period: Duration,

    /// Defines maximum number of times the client is going to re-request reply surbs
    /// for clearing pending messages before giving up after making no progress.
    pub maximum_reply_surbs_rerequests: usize,

    /// Defines maximum amount of time given reply key is going to be valid for.
    /// This is going to be superseded by key rotation once implemented.
    #[serde(with = "humantime_serde")]
    pub maximum_reply_key_age: Duration,

    /// Specifies the number of mixnet hops the packet should go through. If not specified, then
    /// the default value is used.
    pub surb_mix_hops: Option<u8>,
}

impl Default for ReplySurbs {
    fn default() -> Self {
        ReplySurbs {
            minimum_reply_surb_storage_threshold: DEFAULT_MINIMUM_REPLY_SURB_STORAGE_THRESHOLD,
            maximum_reply_surb_storage_threshold: DEFAULT_MAXIMUM_REPLY_SURB_STORAGE_THRESHOLD,
            minimum_reply_surb_threshold_buffer: DEFAULT_MINIMUM_REPLY_SURB_THRESHOLD_BUFFER,
            minimum_reply_surb_request_size: DEFAULT_MINIMUM_REPLY_SURB_REQUEST_SIZE,
            maximum_reply_surb_request_size: DEFAULT_MAXIMUM_REPLY_SURB_REQUEST_SIZE,
            maximum_allowed_reply_surb_request_size: DEFAULT_MAXIMUM_ALLOWED_SURB_REQUEST_SIZE,
            maximum_reply_surb_rerequest_waiting_period:
                DEFAULT_MAXIMUM_REPLY_SURB_REREQUEST_WAITING_PERIOD,
            maximum_reply_surb_drop_waiting_period: DEFAULT_MAXIMUM_REPLY_SURB_DROP_WAITING_PERIOD,
            maximum_reply_surbs_rerequests: DEFAULT_MAXIMUM_REPLY_SURB_REREQUESTS,
            maximum_reply_key_age: DEFAULT_MAXIMUM_REPLY_KEY_AGE,
            surb_mix_hops: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatsReporting {
    /// Is stats reporting enabled
    pub enabled: bool,

    /// Address of the stats collector. If this is none, no reporting will happen, regardless of `enabled`
    #[serde(
        serialize_with = "ser_maybe_stringified",
        deserialize_with = "de_maybe_stringified"
    )]
    pub provider_address: Option<Recipient>,

    /// With what frequence will statistics be sent
    #[serde(with = "humantime_serde")]
    pub reporting_interval: Duration,
}

impl Default for StatsReporting {
    fn default() -> Self {
        StatsReporting {
            enabled: true,
            provider_address: None,
            reporting_interval: STATS_REPORT_INTERVAL_SECS,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DebugConfig {
    /// Defines all configuration options related to traffic streams.
    pub traffic: Traffic,

    /// Defines all configuration options related to cover traffic stream(s).
    pub cover_traffic: CoverTraffic,

    /// Defines all configuration options related to the gateway connection.
    pub gateway_connection: GatewayConnection,

    /// Defines all configuration options related to acknowledgements, such as delays or wait timeouts.
    pub acknowledgements: Acknowledgements,

    /// Defines all configuration options related topology, such as refresh rates or timeouts.
    pub topology: Topology,

    /// Defines all configuration options related to reply SURBs.
    pub reply_surbs: ReplySurbs,
    /// Defines all configuration options related to stats reporting.
    pub stats_reporting: StatsReporting,
    /// Defines all configuration options related to the forget me flag.
    pub forget_me: ForgetMe,
    /// Defines all configuration options related to the remember me flag.
    pub remember_me: RememberMe,

    /// Defines all configuration options related to the Lewes Protocol.
    pub lewes_protocol: LewesProtocol,
}

impl DebugConfig {
    pub fn validate(&self) -> bool {
        // no other sections have explicit requirements (yet)
        self.traffic.validate()
    }
}

// it could be derived, sure, but I'd rather have an explicit implementation in case we had to change
// something manually at some point
#[allow(clippy::derivable_impls)]
impl Default for DebugConfig {
    fn default() -> Self {
        DebugConfig {
            traffic: Default::default(),
            cover_traffic: Default::default(),
            gateway_connection: Default::default(),
            acknowledgements: Default::default(),
            topology: Default::default(),
            reply_surbs: Default::default(),
            stats_reporting: Default::default(),
            forget_me: Default::default(),
            remember_me: Default::default(),
            lewes_protocol: Default::default(),
        }
    }
}

/// Configuration of the client's Lewes Protocol data plane.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LewesProtocol {
    /// How many blocking threads take packets through the wrapping and unwrapping pipelines.
    ///
    /// The count applies to each direction, so this many are spawned for inbound and as many again
    /// for outbound.
    pub worker_threads: usize,

    /// Where the data socket binds. Unspecified with port 0 lets the OS choose both.
    pub data_socket_addr: SocketAddr,

    /// Where control connections are made from. Unspecified leaves the choice to the OS.
    pub control_socket_addr: SocketAddr,

    /// How long to wait before dialling a gateway again after one failed attempt.
    ///
    /// Doubles per consecutive failure up to [`Self::dial_backoff_max`], with jitter, so a network
    /// that comes back does not meet every client at once.
    #[serde(with = "humantime_serde")]
    pub dial_backoff_initial: Duration,

    /// The ceiling on that wait.
    #[serde(with = "humantime_serde")]
    pub dial_backoff_max: Duration,

    /// How many handshakes may be in flight at once, across every gateway.
    ///
    /// A handshake is post-quantum and not cheap; this is what stops a client that suddenly wants
    /// many gateways from starting all of them at the same moment.
    pub max_concurrent_handshakes: NonZeroUsize,
}

impl Default for LewesProtocol {
    fn default() -> Self {
        LewesProtocol {
            worker_threads: DEFAULT_LP_WORKER_THREADS,
            data_socket_addr: DEFAULT_LP_DATA_SOCKET_ADDR,
            control_socket_addr: DEFAULT_LP_CONTROL_SOCKET_ADDR,
            dial_backoff_initial: DEFAULT_LP_DIAL_BACKOFF_INITIAL,
            dial_backoff_max: DEFAULT_LP_DIAL_BACKOFF_MAX,
            max_concurrent_handshakes: DEFAULT_LP_MAX_CONCURRENT_HANDSHAKES,
        }
    }
}

#[derive(Clone, Default, Debug, Deserialize, PartialEq, Serialize, Copy)]
pub struct ForgetMe {
    client: bool,
    stats: bool,
}

impl From<bool> for ForgetMe {
    fn from(value: bool) -> Self {
        if value {
            Self::new_all()
        } else {
            Self::new_none()
        }
    }
}

impl ForgetMe {
    pub fn new_all() -> Self {
        Self {
            client: true,
            stats: true,
        }
    }

    pub fn new_client() -> Self {
        Self {
            client: true,
            stats: false,
        }
    }

    pub fn new_stats() -> Self {
        Self {
            client: false,
            stats: true,
        }
    }

    pub fn new(client: bool, stats: bool) -> Self {
        Self { client, stats }
    }

    pub fn any(&self) -> bool {
        self.client || self.stats
    }

    pub fn client(&self) -> bool {
        self.client
    }

    pub fn stats(&self) -> bool {
        self.stats
    }

    pub fn new_none() -> Self {
        Self {
            client: false,
            stats: false,
        }
    }
}

#[derive(Clone, Default, Debug, Deserialize, PartialEq, Serialize, Copy)]
pub struct RememberMe {
    /// Signal that this client should be accounted for in the stats
    stats: bool,

    /// Type of the session to remember, if it should be remembered
    session_type: SessionType,
}

impl RememberMe {
    pub fn new_vpn() -> Self {
        Self {
            stats: true,
            session_type: SessionType::Vpn,
        }
    }

    pub fn new_mixnet() -> Self {
        Self {
            stats: true,
            session_type: SessionType::Mixnet,
        }
    }

    pub fn new_native() -> Self {
        Self {
            stats: true,
            session_type: SessionType::Native,
        }
    }

    pub fn new(stats: bool, session_type: SessionType) -> Self {
        Self {
            stats,
            session_type,
        }
    }

    pub fn new_none() -> Self {
        Self {
            stats: false,
            session_type: SessionType::Unknown,
        }
    }

    pub fn session_type(&self) -> SessionType {
        self.session_type
    }

    pub fn stats(&self) -> bool {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify cover.defaults-and-settings]
    // r[verify delay.per-hop-exponential]
    // r[verify cover.loop-exponential]
    // r[verify cover.main-stream-slots]
    // r[verify cover.same-format]
    #[test]
    fn traffic_defaults() {
        let traffic = Traffic::default();
        assert_eq!(traffic.average_packet_delay, Duration::from_millis(15));
        assert_eq!(
            traffic.message_sending_average_delay,
            Duration::from_millis(20)
        );
        assert!(!traffic.disable_main_poisson_packet_distribution);
        assert_eq!(traffic.primary_packet_size, PacketSize::RegularPacket);
        assert!(traffic.secondary_packet_size.is_none());

        let cover = CoverTraffic::default();
        assert_eq!(
            cover.loop_cover_traffic_average_delay,
            Duration::from_millis(200)
        );
        assert!(!cover.disable_loop_cover_traffic_stream);

        assert_eq!(
            Acknowledgements::default().average_ack_delay,
            Duration::from_millis(15)
        );
    }

    // r[verify cover.defaults-and-settings]
    #[test]
    fn no_cover_traffic_turns_both_streams_off() {
        let mut config = Config::new("test", "0.0.0");
        config.set_no_cover_traffic();
        assert!(config.debug.cover_traffic.disable_loop_cover_traffic_stream);
        assert!(
            config
                .debug
                .traffic
                .disable_main_poisson_packet_distribution
        );
    }

    // r[verify delay.named-settings]
    #[test]
    fn named_settings_set_the_delays() {
        let mut config = Config::new("test", "0.0.0");
        config.set_no_per_hop_delays();
        assert!(config.debug.traffic.average_packet_delay.is_zero());
        assert!(config.debug.acknowledgements.average_ack_delay.is_zero());

        let mut config = Config::new("test", "0.0.0");
        config.set_high_default_traffic_volume();
        assert_eq!(
            config.debug.traffic.average_packet_delay,
            Duration::from_millis(10)
        );
        assert_eq!(
            config.debug.acknowledgements.average_ack_delay,
            Duration::from_millis(15)
        );

        let mut config = Config::new("test", "0.0.0");
        config.set_experimental_medium_toggle();
        assert!(config.debug.traffic.average_packet_delay.is_zero());
        assert!(config.debug.acknowledgements.average_ack_delay.is_zero());
    }

    // r[verify cover.defaults-and-settings]
    #[test]
    fn keepalive_settings_turn_the_main_stream_off_and_slow_the_loop() {
        for set in [
            Config::set_no_cover_traffic_with_keepalive,
            Config::set_experimental_medium_toggle,
        ] {
            let mut config = Config::new("test", "0.0.0");
            set(&mut config);
            assert!(
                config
                    .debug
                    .traffic
                    .disable_main_poisson_packet_distribution
            );
            assert!(!config.debug.cover_traffic.disable_loop_cover_traffic_stream);
            assert_eq!(
                config.debug.cover_traffic.loop_cover_traffic_average_delay,
                Duration::from_secs(5)
            );
        }
    }
}
