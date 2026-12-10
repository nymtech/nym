// Copyright 2022-2023 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::{connection_state::BuilderState, AddressFamily, Config};
use crate::mixnet::native_client::{LegacyClient, MixnetClientInner};
use crate::mixnet::{MixnetClient, Recipient};
use crate::GatewayTransceiver;
use crate::NymNetworkDetails;
use crate::{Error, Result};
use log::{debug, warn};
use nym_client_core::client::base_client::lp_client::LpBaseClientBuilder;
use nym_client_core::client::base_client::storage::gateways_storage::GatewayRegistration;
use nym_client_core::client::base_client::storage::helpers::{
    get_active_gateway_identity, get_all_registered_identities, has_gateway_details,
    load_active_gateway_details, set_active_gateway,
};
use nym_client_core::client::base_client::storage::{
    Ephemeral, GatewaysDetailsStore, MixnetClientStorage,
};
use nym_client_core::client::base_client::BaseClientBuilder;
use nym_client_core::client::base_client::{BaseClient, EventSender, GatewayListenerRules};
use nym_client_core::client::key_manager::persistence::{KeyStore, KeyStoreError};
use nym_client_core::config::{DebugConfig, ForgetMe, RememberMe, StatsReporting};
use nym_client_core::error::ClientCoreError;
use nym_client_core::init::helpers::gateways_for_init;
use nym_client_core::init::types::{listener_options, GatewaySelectionSpecification, GatewaySetup};
use nym_client_core::init::{refresh_gateway_published_data, setup_gateway};
use nym_sphinx::addressing::nodes::NodeIdentity;
use nym_task::ShutdownTracker;
use nym_topology::provider_trait::TopologyProvider;
use nym_topology::RoutingNode;
use nym_validator_client::UserAgent;
use std::path::Path;
use std::path::PathBuf;
use url::Url;

#[cfg(feature = "credentials")]
use crate::bandwidth::{BandwidthAcquireClient, BandwidthImporter};
#[cfg(feature = "credentials")]
use nym_bandwidth_controller::BandwidthTicketProvider;
#[cfg(feature = "credentials")]
use nym_credentials_interface::TicketType;
#[cfg(feature = "credentials")]
use nym_validator_client::nyxd;

#[cfg(feature = "fs-storage")]
use super::StoragePaths;
#[cfg(feature = "fs-storage")]
use nym_client_core::client::base_client::storage::OnDiskPersistent;

#[cfg(feature = "socks5")]
use crate::mixnet::socks5_client::Socks5MixnetClient;
#[cfg(feature = "socks5")]
use nym_socks5_client_core::config::Socks5;

#[cfg(unix)]
use std::sync::Arc;

/// The number of reply SURBs to include in a message by default.
pub(crate) const DEFAULT_NUMBER_OF_SURBS: u32 = 10;

/// Configures and builds a [`MixnetClient`].
///
/// Use [`new_ephemeral`](Self::new_ephemeral) for in-memory keys (discarded on disconnect),
/// or `new_with_default_storage` for persistent identity that survives restarts.
///
/// # Example
///
/// ```no_run
/// use nym_sdk::mixnet::MixnetClientBuilder;
///
/// # #[tokio::main]
/// # async fn main() {
/// let client = MixnetClientBuilder::new_ephemeral()
///     .build()
///     .unwrap()
///     .connect_to_mixnet()
///     .await
///     .unwrap();
/// # }
/// ```
#[derive(Default)]
pub struct MixnetClientBuilder<S: MixnetClientStorage = Ephemeral> {
    config: Config,
    #[cfg(feature = "socks5")]
    socks5_config: Option<Socks5>,

    wait_for_gateway: bool,
    wait_for_initial_topology: bool,
    custom_topology_provider: Option<Box<dyn TopologyProvider + Send + Sync>>,
    nym_api_client: Option<nym_http_api_client::Client>,
    custom_gateway_transceiver: Option<Box<dyn GatewayTransceiver + Send + Sync>>,
    #[cfg(feature = "credentials")]
    custom_bandwidth_provider: Option<Box<dyn BandwidthTicketProvider>>,
    custom_shutdown: Option<ShutdownTracker>,
    event_tx: Option<EventSender>,
    force_tls: bool,
    no_hostname: bool,
    user_agent: Option<UserAgent>,
    #[cfg(unix)]
    connection_fd_callback: Option<Arc<dyn Fn(std::os::fd::RawFd) + Send + Sync>>,

    // TODO: incorporate it properly into `MixnetClientStorage` (I will need it in wasm anyway)
    gateway_endpoint_config_path: Option<PathBuf>,

    storage: S,
    forget_me: ForgetMe,
    remember_me: RememberMe,
    stream_idle_timeout: Option<std::time::Duration>,
    lp_enabled: bool,
    refresh_gateway_keys: bool,
}

impl MixnetClientBuilder<Ephemeral> {
    /// Creates a client builder with ephemeral storage.
    #[must_use]
    pub fn new_ephemeral() -> Self {
        MixnetClientBuilder {
            ..Default::default()
        }
    }

    /// Create a client builder with default values.
    #[must_use]
    pub fn new() -> Self {
        Self::new_ephemeral()
    }
}

#[cfg(feature = "fs-storage")]
impl MixnetClientBuilder<OnDiskPersistent> {
    pub async fn new_with_default_storage(storage_paths: StoragePaths) -> Result<Self> {
        Ok(MixnetClientBuilder {
            config: Default::default(),
            #[cfg(feature = "socks5")]
            socks5_config: None,
            wait_for_gateway: false,
            wait_for_initial_topology: false,
            custom_topology_provider: None,
            nym_api_client: None,
            #[cfg(feature = "credentials")]
            custom_bandwidth_provider: None,
            storage: storage_paths
                .initialise_default_persistent_storage()
                .await?,
            gateway_endpoint_config_path: None,
            custom_shutdown: None,
            event_tx: None,
            custom_gateway_transceiver: None,
            force_tls: false,
            no_hostname: false,
            user_agent: None,
            #[cfg(unix)]
            connection_fd_callback: None,
            forget_me: Default::default(),
            remember_me: Default::default(),
            stream_idle_timeout: None,
            lp_enabled: false,
            refresh_gateway_keys: false,
        })
    }
}

impl<S> MixnetClientBuilder<S>
where
    S: MixnetClientStorage + Clone + 'static,
{
    /// Creates a client builder with the provided client storage implementation.
    #[must_use]
    pub fn new_with_storage(storage: S) -> MixnetClientBuilder<S> {
        MixnetClientBuilder {
            config: Default::default(),
            #[cfg(feature = "socks5")]
            socks5_config: None,
            wait_for_gateway: false,
            wait_for_initial_topology: false,
            custom_topology_provider: None,
            nym_api_client: None,
            custom_gateway_transceiver: None,
            #[cfg(feature = "credentials")]
            custom_bandwidth_provider: None,
            custom_shutdown: None,
            event_tx: None,
            force_tls: false,
            no_hostname: false,
            user_agent: None,
            #[cfg(unix)]
            connection_fd_callback: None,
            gateway_endpoint_config_path: None,
            storage,
            forget_me: Default::default(),
            remember_me: Default::default(),
            stream_idle_timeout: None,
            lp_enabled: false,
            refresh_gateway_keys: false,
        }
    }

    /// Change the underlying storage implementation.
    #[must_use]
    pub fn set_storage<T: MixnetClientStorage>(self, storage: T) -> MixnetClientBuilder<T> {
        MixnetClientBuilder {
            config: self.config,
            #[cfg(feature = "socks5")]
            socks5_config: self.socks5_config,
            wait_for_gateway: self.wait_for_gateway,
            wait_for_initial_topology: self.wait_for_initial_topology,
            custom_topology_provider: self.custom_topology_provider,
            nym_api_client: self.nym_api_client,
            custom_gateway_transceiver: self.custom_gateway_transceiver,
            #[cfg(feature = "credentials")]
            custom_bandwidth_provider: self.custom_bandwidth_provider,
            custom_shutdown: self.custom_shutdown,
            event_tx: self.event_tx,
            force_tls: self.force_tls,
            no_hostname: self.no_hostname,
            user_agent: self.user_agent,
            #[cfg(unix)]
            connection_fd_callback: self.connection_fd_callback,
            gateway_endpoint_config_path: self.gateway_endpoint_config_path,
            storage,
            forget_me: self.forget_me,
            remember_me: self.remember_me,
            stream_idle_timeout: self.stream_idle_timeout,
            lp_enabled: self.lp_enabled,
            refresh_gateway_keys: self.refresh_gateway_keys,
        }
    }

    /// Change the underlying storage of this builder to use default implementation of on-disk disk_persistence.
    #[cfg(feature = "fs-storage")]
    #[must_use]
    pub fn set_default_storage(
        self,
        storage: OnDiskPersistent,
    ) -> MixnetClientBuilder<OnDiskPersistent> {
        self.set_storage(storage)
    }

    #[must_use]
    pub fn with_forget_me(mut self, forget_me: ForgetMe) -> Self {
        self.forget_me = forget_me;
        self
    }

    #[must_use]
    pub fn with_remember_me(mut self, remember_me: RememberMe) -> Self {
        self.remember_me = remember_me;
        self
    }

    /// Set the idle timeout for streams. Streams with no activity for this
    /// duration are automatically cleaned up by the router.
    /// Defaults to 30 minutes if not set.
    #[must_use]
    pub fn with_stream_idle_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.stream_idle_timeout = Some(timeout);
        self
    }

    /// Reach the network over the Lewes Protocol rather than the gateway's websocket.
    ///
    /// Off by default. A client over LP has no stream mode, no SOCKS5 mode, no topology or lane
    /// controls and no stats reporting; their accessors panic on it.
    #[must_use]
    pub fn with_lp(mut self, lp_enabled: bool) -> Self {
        self.lp_enabled = lp_enabled;
        self
    }

    /// Register again with the stored gateway under a new identity when connecting, instead of
    /// loading its registration.
    ///
    /// Off by default; with no stored registration for the gateway it changes nothing. The old
    /// identity's bandwidth is forfeited and the client's address changes. If the new registration
    /// fails, the connect fails and the old registration stays stored. Once it succeeds it is
    /// stored before the client authenticates with it, so a connect that fails after that point,
    /// for instance for lack of bandwidth, still leaves the client on the new identity, and a
    /// retry with the flag set registers yet another one. The gateway drops the old
    /// identity only if the previous session disconnected with
    /// [`with_forget_me`](Self::with_forget_me) set. Over LP it changes nothing, as an LP client
    /// already uses a new identity at every start.
    #[must_use]
    pub fn refresh_gateway_keys(mut self, refresh_gateway_keys: bool) -> Self {
        self.refresh_gateway_keys = refresh_gateway_keys;
        self
    }

    /// Request a specific gateway instead of a random one.
    #[must_use]
    pub fn request_gateway(mut self, user_chosen_gateway: String) -> Self {
        self.config.user_chosen_gateway = Some(user_chosen_gateway);
        self
    }

    #[must_use]
    pub fn with_extended_topology(mut self, use_extended_topology: bool) -> Self {
        self.config.debug_config.topology.use_extended_topology = use_extended_topology;
        self
    }

    #[must_use]
    pub fn with_ignore_epoch_roles(mut self, ignore_epoch_roles: bool) -> Self {
        self.config.debug_config.topology.ignore_egress_epoch_role = ignore_epoch_roles;
        self
    }

    /// Use a specific network instead of the default (mainnet) one.
    #[must_use]
    pub fn network_details(mut self, network_details: NymNetworkDetails) -> Self {
        self.config.network_details = network_details;
        self
    }

    /// Attempt to only choose a gateway that supports wss protocol.
    #[must_use]
    pub fn force_tls(mut self, must_use_tls: bool) -> Self {
        self.force_tls = must_use_tls;
        self
    }

    /// Dial the gateway by its announced IP addresses only, without its hostname listeners.
    #[must_use]
    pub fn no_hostname(mut self, no_hostname: bool) -> Self {
        self.no_hostname = no_hostname;
        self
    }

    /// The IP address families the client dials on its gateway. The default is IPv4 only;
    /// `Ipv4AndIpv6` tries IPv6 first. Set it after [`Self::debug_config`], which replaces the
    /// whole debug configuration.
    #[must_use]
    pub fn address_family(mut self, address_family: AddressFamily) -> Self {
        self.config.debug_config.gateway_connection.address_family = address_family;
        self
    }

    /// Enable paid ecash bandwidth credentials mode.
    ///
    /// Needs the `credentials` feature: without it, building the client returns
    /// [`Error::Unsupported`].
    #[must_use]
    pub fn enable_credentials_mode(mut self) -> Self {
        self.config.enabled_credentials_mode = true;
        self
    }

    /// Enable paid ecash bandwidth credentials mode.
    ///
    /// Needs the `credentials` feature when `credentials_mode` is `true`: without it, building
    /// the client returns [`Error::Unsupported`].
    #[must_use]
    pub fn credentials_mode(mut self, credentials_mode: bool) -> Self {
        self.config.enabled_credentials_mode = credentials_mode;
        self
    }

    /// Use a custom debugging configuration.
    #[must_use]
    pub fn debug_config(mut self, debug_config: DebugConfig) -> Self {
        self.config.debug_config = debug_config;
        self
    }

    /// Configure the SOCKS5 mode.
    #[cfg(feature = "socks5")]
    #[must_use]
    pub fn socks5_config(mut self, socks5_config: Socks5) -> Self {
        self.socks5_config = Some(socks5_config);
        self
    }

    /// Use a custom topology provider.
    #[must_use]
    pub fn custom_topology_provider(
        mut self,
        topology_provider: Box<dyn TopologyProvider + Send + Sync>,
    ) -> Self {
        self.custom_topology_provider = Some(topology_provider);
        self
    }

    /// Use a nym-api client shared with the caller instead of building one from the network details.
    /// It does not apply when the client connects over LP, which builds its own nym-api client.
    /// Discovering gateways for a fresh client still uses the configured nym-api urls.
    #[must_use]
    pub fn with_nym_api_client(mut self, nym_api_client: nym_http_api_client::Client) -> Self {
        self.nym_api_client = Some(nym_api_client);
        self
    }

    /// Use an externally managed shutdown mechanism.
    #[must_use]
    pub fn custom_shutdown(mut self, shutdown: ShutdownTracker) -> Self {
        self.custom_shutdown = Some(shutdown);
        self
    }

    /// Use an externally managed shutdown mechanism.
    #[must_use]
    pub fn event_tx(mut self, event_tx: EventSender) -> Self {
        self.event_tx = Some(event_tx);
        self
    }

    /// Attempt to wait for the selected gateway (if applicable) to come online if it's currently not bonded.
    #[must_use]
    pub fn with_wait_for_gateway(mut self, wait_for_gateway: bool) -> Self {
        self.wait_for_gateway = wait_for_gateway;
        self
    }

    /// Attempt to wait for initial network topology to become online before finalizing client setup
    /// this is useful during network bootstrapping phases
    #[must_use]
    pub fn with_wait_for_initial_topology(mut self, wait_for_initial_topology: bool) -> Self {
        self.wait_for_initial_topology = wait_for_initial_topology;
        self
    }

    #[must_use]
    pub fn with_user_agent(mut self, user_agent: UserAgent) -> Self {
        self.user_agent = Some(user_agent);
        self
    }

    #[must_use]
    pub fn with_statistics_reporting(mut self, config: StatsReporting) -> Self {
        self.config.debug_config.stats_reporting = config;
        self
    }

    #[cfg(unix)]
    #[must_use]
    pub fn with_connection_fd_callback(
        mut self,
        connection_fd_callback: Arc<dyn Fn(std::os::fd::RawFd) + Send + Sync>,
    ) -> Self {
        self.connection_fd_callback = Some(connection_fd_callback);
        self
    }

    /// Use custom mixnet sender that might not be the default websocket gateway connection.
    /// only for advanced use
    #[must_use]
    pub fn custom_gateway_transceiver(
        mut self,
        gateway_transceiver: Box<dyn GatewayTransceiver + Send + Sync>,
    ) -> Self {
        self.custom_gateway_transceiver = Some(gateway_transceiver);
        self
    }

    /// Use an externally managed bandwidth controller instead of having the client spin up its own.
    /// only for advanced use
    #[cfg(feature = "credentials")]
    #[must_use]
    pub fn with_custom_bandwidth_provider(
        mut self,
        bandwidth_provider: Box<dyn BandwidthTicketProvider>,
    ) -> Self {
        self.custom_bandwidth_provider = Some(bandwidth_provider);
        self
    }

    /// Use specified file for storing gateway configuration.
    pub fn gateway_endpoint_config_path<P: AsRef<Path>>(mut self, path: P) -> Self {
        self.gateway_endpoint_config_path = Some(path.as_ref().to_owned());
        self
    }

    /// Construct a [`DisconnectedMixnetClient`] from the setup specified.
    #[allow(clippy::result_large_err)]
    pub fn build(self) -> Result<DisconnectedMixnetClient<S>> {
        let mut client = DisconnectedMixnetClient::new(self.config, self.storage, self.event_tx)?;

        #[cfg(feature = "socks5")]
        {
            client.socks5_config = self.socks5_config;
        }
        client.custom_gateway_transceiver = self.custom_gateway_transceiver;
        #[cfg(feature = "credentials")]
        {
            client.custom_bandwidth_provider = self.custom_bandwidth_provider;
        }
        client.custom_topology_provider = self.custom_topology_provider;
        client.nym_api_client = self.nym_api_client;
        client.custom_shutdown = self.custom_shutdown;
        client.wait_for_gateway = self.wait_for_gateway;
        client.wait_for_initial_topology = self.wait_for_initial_topology;
        client.force_tls = self.force_tls;
        client.no_hostname = self.no_hostname;
        client.user_agent = self.user_agent;
        #[cfg(unix)]
        if self.connection_fd_callback.is_some() {
            client.connection_fd_callback = self.connection_fd_callback;
        }
        client.forget_me = self.forget_me;
        client.remember_me = self.remember_me;
        client.stream_idle_timeout = self.stream_idle_timeout;
        client.lp_enabled = self.lp_enabled;
        client.refresh_gateway_keys = self.refresh_gateway_keys;
        Ok(client)
    }
}

/// Represents a client that is not yet connected to the mixnet.
///
/// Represents a client that is not yet connected to the mixnet. You typically create one when you
/// want to have a separate configuration and connection phase. Once the mixnet client builder is
/// configured, call [`connect_to_mixnet()`](Self::connect_to_mixnet) or
/// [`connect_to_mixnet_via_socks5()`](Self::connect_to_mixnet_via_socks5) to transition to a connected
/// client.
pub struct DisconnectedMixnetClient<S>
where
    S: MixnetClientStorage + Clone,
{
    /// Client configuration
    config: Config,

    /// Socks5 configuration
    #[cfg(feature = "socks5")]
    socks5_config: Option<Socks5>,

    /// The client can be in one of multiple states, depending on how it is created and if it's
    /// connected to the mixnet.
    state: BuilderState,

    /// Underlying storage of this client.
    storage: S,

    /// In the case of enabled credentials, a client instance responsible for querying the state of the
    /// dkg and coconut contracts
    dkg_query_client: Option<DkgClient>,

    /// Alternative provider of network topology used for constructing sphinx packets.
    custom_topology_provider: Option<Box<dyn TopologyProvider + Send + Sync>>,

    /// nym-api client shared with the caller.
    nym_api_client: Option<nym_http_api_client::Client>,

    /// advanced usage of custom gateways
    custom_gateway_transceiver: Option<Box<dyn GatewayTransceiver + Send + Sync>>,

    /// advanced usage of an externally managed bandwidth controller
    #[cfg(feature = "credentials")]
    custom_bandwidth_provider: Option<Box<dyn BandwidthTicketProvider>>,

    /// Attempt to wait for the selected gateway (if applicable) to come online if it's currently not bonded.
    wait_for_gateway: bool,

    /// Attempt to wait for initial network topology to become online before finalizing client setup
    /// this is useful during network bootstrapping phases
    wait_for_initial_topology: bool,

    /// Force the client to connect using wss protocol with the gateway.
    force_tls: bool,

    /// Dial the gateway by its announced IP addresses only, without its hostname listeners.
    no_hostname: bool,

    /// Allows passing an externally controlled shutdown handle.
    custom_shutdown: Option<ShutdownTracker>,

    /// Sender of mixnet client events to the SDK caller
    event_tx: Option<EventSender>,

    user_agent: Option<UserAgent>,

    /// Callback on the websocket fd as soon as the connection has been established
    #[cfg(unix)]
    connection_fd_callback: Option<Arc<dyn Fn(std::os::fd::RawFd) + Send + Sync>>,

    forget_me: ForgetMe,

    remember_me: RememberMe,

    stream_idle_timeout: Option<std::time::Duration>,

    /// Reach the network over the Lewes Protocol rather than the gateway's websocket.
    lp_enabled: bool,

    /// Register again under a new identity instead of loading the stored registration.
    refresh_gateway_keys: bool,
}

impl<S> DisconnectedMixnetClient<S>
where
    S: MixnetClientStorage + Clone + 'static,
{
    /// Create a new mixnet client in a disconnected state. The default configuration,
    /// creates a new mainnet client with ephemeral keys stored in RAM, which will be discarded at
    /// application close.
    ///
    /// Callers have the option of supplying further parameters to:
    /// - store persistent identities at a location on-disk, if desired;
    /// - use SOCKS5 mode
    #[allow(clippy::result_large_err)]
    fn new(
        config: Config,
        storage: S,
        event_tx: Option<EventSender>,
    ) -> Result<DisconnectedMixnetClient<S>> {
        // don't create dkg client for the bandwidth controller if credentials are disabled
        let dkg_query_client = if config.enabled_credentials_mode {
            Some(connect_dkg_query_client(&config)?)
        } else {
            None
        };

        let forget_me = config.debug_config.forget_me;
        let remember_me = config.debug_config.remember_me;

        Ok(DisconnectedMixnetClient {
            config,
            #[cfg(feature = "socks5")]
            socks5_config: None,
            state: BuilderState::New,
            dkg_query_client,
            storage,
            custom_topology_provider: None,
            nym_api_client: None,
            custom_gateway_transceiver: None,
            #[cfg(feature = "credentials")]
            custom_bandwidth_provider: None,
            wait_for_gateway: false,
            wait_for_initial_topology: false,
            force_tls: false,
            no_hostname: false,
            custom_shutdown: None,
            event_tx,
            user_agent: None,
            #[cfg(unix)]
            connection_fd_callback: None,
            forget_me,
            remember_me,
            stream_idle_timeout: None,
            lp_enabled: false,
            refresh_gateway_keys: false,
        })
    }

    fn get_api_endpoints(&self) -> Vec<Url> {
        self.config
            .network_details
            .endpoints
            .iter()
            .filter_map(|details| details.api_url.as_ref())
            .filter_map(|s| Url::parse(s).ok())
            .collect()
    }

    fn get_nyxd_endpoints(&self) -> Vec<Url> {
        self.config
            .network_details
            .endpoints
            .iter()
            .map(|details| details.nyxd_url.as_ref())
            .filter_map(|s| Url::parse(s).ok())
            .collect()
    }

    pub async fn setup_client_keys(&self) -> Result<()> {
        // `ThreadRng` is not `Send`, and this rng is used after the `.await` below
        let mut rng = nym_crypto::rng::os_rng();
        let key_store = self.storage.key_store();

        // generate keys only when none are stored; any other load failure means existing keys
        // could not be read and must not be overwritten
        match key_store.load_keys().await {
            Ok(_) => {}
            Err(err) if err.keys_missing() => {
                debug!("Generating new client keys");
                nym_client_core::init::generate_new_client_keys(&mut rng, key_store).await?;
            }
            Err(err) => {
                return Err(Error::KeyStorageError {
                    source: Box::new(err),
                });
            }
        }

        Ok(())
    }

    async fn print_all_registered_gateway_identities(&self) {
        match get_all_registered_identities(self.storage.gateway_details_store()).await {
            Err(err) => {
                warn!("failed to query for all registered gateways: {err}")
            }
            Ok(all_ids) => {
                if !all_ids.is_empty() {
                    debug!("this client is already registered with the following gateways:");
                    for id in all_ids {
                        debug!("{id}")
                    }
                }
            }
        }
    }

    async fn print_selected_gateway(&self) {
        match self.storage.gateway_details_store().active_gateway().await {
            Err(err) => {
                warn!("failed to query for the current active gateway: {err}")
            }
            Ok(active) => {
                if let Some(active) = active.registration {
                    let id = active.details.gateway_id();
                    debug!("currently selected gateway: {id}");
                }
            }
        }
    }

    async fn set_active_gateway_if_previously_registered(
        &self,
        user_chosen_gateway: &str,
    ) -> Result<bool> {
        let storage = self.storage.gateway_details_store();
        // Strictly speaking, `set_active_gateway` does this check internally as well, but since the
        // error is boxed away and we're using a generic storage, it's not so easy to match on it.
        // This function is at least less likely to fail on something unrelated to the existence of
        // the gateway in the set of registered gateways
        if has_gateway_details(storage, user_chosen_gateway).await? {
            set_active_gateway(storage, user_chosen_gateway).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Attempt to retrieve list of all gateways available for registration
    async fn available_gateways(&mut self) -> Result<Vec<RoutingNode>, ClientCoreError> {
        if let Some(ref mut custom_provider) = self.custom_topology_provider {
            if let Some(topology) = custom_provider.get_new_topology().await {
                // Use entry_capable_nodes() instead of entry_gateways() to include
                // all entry-capable nodes, not just actively assigned ones
                return Ok(topology.entry_capable_nodes().cloned().collect());
            }
        }

        let nym_api_endpoints = self.get_api_endpoints();
        let topology_cfg = &self.config.debug_config.topology;
        let user_agent = self.user_agent.clone();

        gateways_for_init(
            &nym_api_endpoints,
            user_agent,
            topology_cfg.minimum_gateway_performance,
            topology_cfg.ignore_ingress_epoch_role,
            None,
        )
        .await
    }

    async fn new_gateway_setup(&mut self) -> Result<GatewaySetup, ClientCoreError> {
        let selection_spec = GatewaySelectionSpecification::new(
            self.config.user_chosen_gateway.clone(),
            None,
            self.force_tls,
            self.no_hostname,
            self.config.debug_config.gateway_connection.address_family,
        );

        let available_gateways = self.available_gateways().await?;
        for node in available_gateways.iter() {
            debug!(
                "node_id={}, identity_key={}",
                node.node_id,
                node.identity_key.to_base58_string()
            );
        }

        Ok(GatewaySetup::New {
            specification: selection_spec,
            available_gateways,
            listener_connect_timeout: self
                .config
                .debug_config
                .gateway_connection
                .listener_connect_timeout,
            #[cfg(unix)]
            connection_fd_callback: self.connection_fd_callback.clone(),
        })
    }

    /// Setup for the active gateway's stored registration: loaded, or refreshed when asked.
    async fn stored_gateway_setup(&mut self) -> Result<GatewaySetup, ClientCoreError> {
        if !self.refresh_gateway_keys {
            return Ok(GatewaySetup::MustLoad { gateway_id: None });
        }

        // a refresh dials the stored listeners, so expired ones are replaced before it, not after
        let registration = load_active_gateway_details(self.storage.gateway_details_store())
            .await?
            .registration
            .ok_or(ClientCoreError::NoActiveGatewaySet)?;
        if registration.details.published_data_expired() {
            self.refresh_gateway_published_data(registration).await?;
        }

        Ok(GatewaySetup::RefreshKeys {
            gateway_id: None,
            listener_options: listener_options(
                self.force_tls,
                self.no_hostname,
                self.config.debug_config.gateway_connection.address_family,
            ),
            listener_connect_timeout: self
                .config
                .debug_config
                .gateway_connection
                .listener_connect_timeout,
            #[cfg(unix)]
            connection_fd_callback: self.connection_fd_callback.clone(),
        })
    }

    async fn refresh_gateway_published_data(
        &mut self,
        gateway_registration: GatewayRegistration,
    ) -> Result<(), ClientCoreError> {
        let available_gateways = self.available_gateways().await?;
        refresh_gateway_published_data(
            self.storage.gateway_details_store(),
            gateway_registration,
            available_gateways,
            self.force_tls,
            self.no_hostname,
            self.config.debug_config.gateway_connection.address_family,
        )
        .await
    }

    /// Register with a gateway. If a gateway is provided in the config then that will try to be
    /// used. If none is specified, a gateway at random will be picked. The used gateway is saved
    /// as the active gateway.
    ///
    /// # Errors
    ///
    /// This function will return an error if you try to re-register when in an already registered
    /// state.
    pub async fn setup_gateway(&mut self) -> Result<()> {
        if !matches!(self.state, BuilderState::New) {
            return Err(Error::ReregisteringGatewayNotSupported);
        }

        self.print_all_registered_gateway_identities().await;
        self.print_selected_gateway().await;

        // Try to set active gateway to the same as the user chosen one, if it's in the set of
        // gateways that is already registered.
        if let Some(ref user_chosen_gateway) = self.config.user_chosen_gateway {
            if self
                .set_active_gateway_if_previously_registered(user_chosen_gateway)
                .await?
            {
                debug!("user chosen gateway is already registered, set as active");
            }
        }

        let active_gateway =
            get_active_gateway_identity(self.storage.gateway_details_store()).await?;

        // Determine the gateway setup based on the currently active gateway and the user-chosen
        // gateway.
        let gateway_setup = match (self.config.user_chosen_gateway.as_ref(), active_gateway) {
            // When a user-chosen gateway exists and matches the active one.
            (Some(user_chosen_gateway), Some(active_gateway))
                if &active_gateway.to_base58_string() == user_chosen_gateway =>
            {
                self.stored_gateway_setup().await?
            }
            // When a user-chosen gateway exists but there's no active gateway, or it doesn't match the active one.
            (Some(_), _) => self.new_gateway_setup().await?,
            // When no user-chosen gateway exists but there's an active gateway.
            (None, Some(_)) => self.stored_gateway_setup().await?,
            // When there's no user-chosen gateway and no active gateway.
            (None, None) => self.new_gateway_setup().await?,
        };

        // this will perform necessary key and details load and optional store
        let init_results = setup_gateway(
            gateway_setup,
            self.storage.key_store(),
            self.storage.gateway_details_store(),
        )
        .await?;

        // update gateway setup if needed
        if init_results.exipred_details() {
            self.refresh_gateway_published_data(init_results.gateway_registration.clone())
                .await?;
        }

        set_active_gateway(
            self.storage.gateway_details_store(),
            &init_results.gateway_id().to_base58_string(),
        )
        .await?;

        self.state = BuilderState::Registered {};
        Ok(())
    }

    /// Creates an associated [`BandwidthAcquireClient`] that can be used to acquire bandwidth
    /// credentials of particular type for this client to consume.
    ///
    /// Its ecash keypair is derived from `mnemonic`, so it works before the client's keys exist.
    #[cfg(feature = "credentials")]
    pub async fn create_bandwidth_client(
        &self,
        mnemonic: String,
        ticketbook_type: TicketType,
    ) -> Result<BandwidthAcquireClient<S::CredentialStore>> {
        if !self.config.enabled_credentials_mode {
            return Err(Error::DisabledCredentialsMode);
        }

        BandwidthAcquireClient::new(
            self.config.network_details.clone(),
            mnemonic,
            self.storage.credential_store().clone(),
            ticketbook_type,
        )
        .await
    }

    #[cfg(feature = "credentials")]
    pub fn begin_bandwidth_import(&self) -> BandwidthImporter<'_, S::CredentialStore> {
        BandwidthImporter::new(self.storage.credential_store())
    }

    /// Build and start a client over LP.
    ///
    /// No websocket and no stored gateway details: the gateway is the requested one, or a random
    /// one from the LP topology, and the client handshakes and registers with it over LP itself.
    async fn connect_to_lp(mut self) -> Result<MixnetClient> {
        if !matches!(self.state, BuilderState::New) {
            return Err(Error::ReregisteringGatewayNotSupported);
        }

        let requested_gateway = self
            .config
            .user_chosen_gateway
            .as_deref()
            .map(NodeIdentity::from_base58_string)
            .transpose()
            .map_err(ClientCoreError::UnableToCreatePublicKeyFromGatewayId)?;

        let base_config = self
            .config
            .as_base_client_config(self.get_nyxd_endpoints(), self.get_api_endpoints());

        let mut lp_builder: LpBaseClientBuilder<_, _> =
            LpBaseClientBuilder::new(base_config, self.storage, self.dkg_query_client)
                .with_nym_api_urls(self.config.network_details.nym_api_urls());

        if let Some(gateway) = requested_gateway {
            lp_builder = lp_builder.with_gateway(gateway);
        }

        if let Some(user_agent) = self.user_agent {
            lp_builder = lp_builder.with_user_agent(user_agent);
        }

        if let Some(shutdown_tracker) = self.custom_shutdown {
            lp_builder = lp_builder.with_shutdown(shutdown_tracker);
        }

        #[cfg(feature = "credentials")]
        if let Some(bandwidth_provider) = self.custom_bandwidth_provider {
            lp_builder = lp_builder.with_custom_bandwidth_provider(bandwidth_provider);
        }

        let lp_client = lp_builder.start().await?;
        self.state = BuilderState::Registered {};

        let nym_address = lp_client.address();
        let shutdown_handle = lp_client.shutdown_handle().clone();

        let mut client = MixnetClient::new(
            nym_address,
            MixnetClientInner::Lp(Box::new(lp_client)),
            shutdown_handle,
            None,
            self.forget_me,
            self.remember_me,
        );
        if let Some(timeout) = self.stream_idle_timeout {
            client.stream_idle_timeout = timeout;
        }
        Ok(client)
    }

    async fn connect_to_mixnet_common(mut self) -> Result<(BaseClient, Recipient)> {
        self.setup_client_keys().await?;
        self.setup_gateway().await?;

        let nyxd_endpoints = self.get_nyxd_endpoints();
        let nym_api_endpoints = self.get_api_endpoints();

        // a temporary workaround
        let base_config = self
            .config
            .as_base_client_config(nyxd_endpoints, nym_api_endpoints.clone());

        tracing::debug!(
            "SDK: Passing nym_api_urls to BaseClientBuilder (has {} nym_api_urls)",
            self.config.network_details.nym_api_urls().len()
        );

        let mut base_builder: BaseClientBuilder<_, _> =
            BaseClientBuilder::new(base_config, self.storage, self.dkg_query_client)
                .with_wait_for_gateway(self.wait_for_gateway)
                .with_wait_for_initial_topology(self.wait_for_initial_topology)
                .with_forget_me(&self.forget_me)
                .with_remember_me(&self.remember_me)
                .with_nym_api_urls(self.config.network_details.nym_api_urls())
                .with_gateway_listener_rules(GatewayListenerRules {
                    force_tls: self.force_tls,
                    no_hostname: self.no_hostname,
                });

        if let Some(user_agent) = self.user_agent {
            base_builder = base_builder.with_user_agent(user_agent);
        }

        if let Some(topology_provider) = self.custom_topology_provider {
            base_builder = base_builder.with_topology_provider(topology_provider);
        }

        if let Some(nym_api_client) = self.nym_api_client {
            base_builder = base_builder.with_nym_api_client(nym_api_client);
        }

        // Use custom shutdown if provided, otherwise the sdk one will be used later down the line
        if let Some(shutdown_tracker) = self.custom_shutdown {
            base_builder = base_builder.with_shutdown(shutdown_tracker);
        }

        if let Some(event_tx) = self.event_tx {
            base_builder = base_builder.with_event_tx(event_tx);
        }

        if let Some(gateway_transceiver) = self.custom_gateway_transceiver {
            base_builder = base_builder.with_gateway_transceiver(gateway_transceiver);
        }

        #[cfg(feature = "credentials")]
        if let Some(bandwidth_provider) = self.custom_bandwidth_provider {
            base_builder = base_builder.with_custom_bandwidth_provider(bandwidth_provider);
        }

        #[cfg(unix)]
        if let Some(connection_fd_callback) = self.connection_fd_callback {
            base_builder = base_builder.with_connection_fd_callback(connection_fd_callback);
        }

        let started_client = base_builder.start_base().await?;
        self.state = BuilderState::Registered {};
        let nym_address = started_client.address;

        Ok((started_client, nym_address))
    }

    /// Connect the client to the mixnet via SOCKS5. A SOCKS5 configuration must be specified
    /// before attempting to connect.
    ///
    /// - If the client is already registered with a gateway, use that gateway.
    /// - If no gateway is registered, but there is an existing configuration and key, use that.
    /// - If no gateway is registered, and there is no pre-existing configuration or key, try to
    ///   register a new gateway.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use nym_sdk::mixnet;
    ///
    /// #[tokio::main]
    /// async fn main() {
    ///     let receiving_client = mixnet::MixnetClient::connect_new().await.unwrap();
    ///     let socks5_config = mixnet::Socks5::new(receiving_client.nym_address().to_string());
    ///     let client = mixnet::MixnetClientBuilder::new_ephemeral()
    ///         .socks5_config(socks5_config)
    ///         .build()
    ///         .unwrap();
    ///     let client = client.connect_to_mixnet_via_socks5().await.unwrap();
    /// }
    /// ```
    #[cfg(feature = "socks5")]
    pub async fn connect_to_mixnet_via_socks5(self) -> Result<Socks5MixnetClient> {
        if self.lp_enabled {
            return Err(Error::Socks5OverLp);
        }
        let socks5_config = self
            .socks5_config
            .clone()
            .ok_or(Error::Socks5Config { set: false })?;
        let debug_config = self.config.debug_config;
        let packet_type = self.config.debug_config.traffic.packet_type;
        let (mut started_client, nym_address) = self.connect_to_mixnet_common().await?;

        let client_input = started_client.client_input.register_producer();
        let client_output = started_client.client_output.register_consumer();
        let client_state = started_client.client_state;

        nym_socks5_client_core::NymClient::<S>::start_socks5_listener(
            &socks5_config,
            debug_config,
            client_input,
            client_output,
            client_state.clone(),
            nym_address,
            started_client.shutdown_handle.clone(),
            packet_type,
        );

        Ok(Socks5MixnetClient {
            nym_address,
            client_state,
            task_handle: started_client.shutdown_handle,
            socks5_config,
        })
    }

    /// Connect the client to the mixnet.
    ///
    /// - If the client is already registered with a gateway, use that gateway.
    /// - If no gateway is registered, but there is an existing configuration and key, use that.
    /// - If no gateway is registered, and there is no pre-existing configuration or key, try to
    ///   register a new gateway.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use nym_sdk::mixnet;
    ///
    /// #[tokio::main]
    /// async fn main() {
    ///     let client = mixnet::MixnetClientBuilder::new_ephemeral()
    ///         .build()
    ///         .unwrap();
    ///     let client = client.connect_to_mixnet().await.unwrap();
    /// }
    /// ```
    pub async fn connect_to_mixnet(self) -> Result<MixnetClient> {
        #[cfg(feature = "socks5")]
        if self.socks5_config.is_some() {
            return Err(Error::Socks5Config { set: true });
        }
        if self.lp_enabled {
            return self.connect_to_lp().await;
        }
        let stream_idle_timeout = self.stream_idle_timeout;
        let (mut started_client, nym_address) = self.connect_to_mixnet_common().await?;
        let client_input = started_client.client_input.register_producer();
        let mut client_output = started_client.client_output.register_consumer();
        let client_state: nym_client_core::client::base_client::ClientState =
            started_client.client_state;
        let stats_events_reporter = started_client.stats_reporter;

        let reconstructed_receiver = client_output.register_receiver()?;

        let mut client = MixnetClient::new(
            nym_address,
            MixnetClientInner::Legacy(LegacyClient {
                client_input,
                client_output,
                client_state,
                reconstructed_receiver: Some(reconstructed_receiver),
                stats_events_reporter,
            }),
            started_client.shutdown_handle,
            None,
            started_client.forget_me,
            started_client.remember_me,
        );
        if let Some(timeout) = stream_idle_timeout {
            client.stream_idle_timeout = timeout;
        }
        Ok(client)
    }
}

#[derive(Debug, Clone)]
pub enum IncludedSurbs {
    Amount(u32),
    ExposeSelfAddress,
}

impl Default for IncludedSurbs {
    fn default() -> Self {
        Self::Amount(DEFAULT_NUMBER_OF_SURBS)
    }
}

impl IncludedSurbs {
    pub fn new(reply_surbs: u32) -> Self {
        Self::Amount(reply_surbs)
    }

    pub fn none() -> Self {
        Self::Amount(0)
    }

    pub fn expose_self_address() -> Self {
        Self::ExposeSelfAddress
    }
}

/// Queries the DKG and ecash contracts for the bandwidth controller in credentials mode.
#[cfg(feature = "credentials")]
type DkgClient = nym_validator_client::QueryHttpRpcNyxdClient;

// Never constructed: without `credentials` the client is always `None`, so any type that
// implements the client-core trait without the tendermint-rpc HTTP client will do.
#[cfg(not(feature = "credentials"))]
type DkgClient = nym_validator_client::QueryReqwestRpcNyxdClient;

#[cfg(feature = "credentials")]
fn connect_dkg_query_client(config: &Config) -> Result<DkgClient> {
    let client_config = nyxd::Config::try_from_nym_network_details(&config.network_details)?;
    Ok(DkgClient::connect(
        client_config,
        config.network_details.endpoints[0].nyxd_url.as_str(),
    )?)
}

#[cfg(not(feature = "credentials"))]
fn connect_dkg_query_client(_config: &Config) -> Result<DkgClient> {
    Err(Error::Unsupported {
        details: "credentials mode needs the nym-sdk `credentials` feature".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mixnet_builder_default_no_custom_client() {
        let builder = MixnetClientBuilder::new_ephemeral();
        assert!(
            builder.build().is_ok(),
            "Builder should succeed without custom client"
        );
    }

    #[cfg(feature = "fs-storage")]
    mod on_disk {
        use super::*;
        use crate::mixnet::{Passphrase, StoragePaths};
        use nym_client_core::client::key_manager::ClientKeys;
        use nym_test_utils::helpers::deterministic_rng;

        async fn client_with(paths: StoragePaths) -> DisconnectedMixnetClient<OnDiskPersistent> {
            MixnetClientBuilder::new_with_default_storage(paths)
                .await
                .unwrap()
                .build()
                .unwrap()
        }

        #[tokio::test]
        async fn setup_client_keys_generates_keys_when_none_are_stored() {
            let dir = tempfile::tempdir().unwrap();
            let paths = StoragePaths::new_from_dir(dir.path()).unwrap();

            client_with(paths.clone())
                .await
                .setup_client_keys()
                .await
                .unwrap();

            assert!(paths.private_identity.exists());
        }

        #[tokio::test]
        async fn setup_client_keys_never_overwrites_keys_it_cannot_read() {
            let dir = tempfile::tempdir().unwrap();
            let encrypted = StoragePaths::new_from_dir(dir.path())
                .unwrap()
                .with_key_secret(Some(Passphrase::new("hunter2").into()));
            encrypted
                .on_disk_key_storage_spec()
                .store_keys(&ClientKeys::generate_new(&mut deterministic_rng()))
                .await
                .unwrap();
            let before = std::fs::read(&encrypted.private_identity).unwrap();

            let wrong_passphrase = StoragePaths::new_from_dir(dir.path())
                .unwrap()
                .with_key_secret(Some(Passphrase::new("hunter3").into()));
            let no_passphrase = StoragePaths::new_from_dir(dir.path()).unwrap();

            assert!(client_with(wrong_passphrase)
                .await
                .setup_client_keys()
                .await
                .is_err());
            assert!(client_with(no_passphrase)
                .await
                .setup_client_keys()
                .await
                .is_err());
            assert_eq!(std::fs::read(&encrypted.private_identity).unwrap(), before);
        }
    }
}
