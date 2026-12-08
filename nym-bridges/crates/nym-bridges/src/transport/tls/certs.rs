//! Certificate handling implementations
//!
//! Nym Nodes have identity keys (ed25519) that can be used to sign and verify certificates to use
//! with QUIC TLS.
//!
//! The server:
//! - has the ed25519 private key that all nodes have
//! - uses this key to create a self-signed certificate per name a client might send as SNI
//!   (identity key, legacy disguise host, current disguise host - `crate::disguise`), picked
//!   per connection by [`SniCertResolver`]
//!
//! The client:
//! - implements a custom certificate verifier that:
//!   - only accepts ed25519 signatures
//!   - "hostname" / SNI check is set to "base58 encoded identity key" or any configured domain name
//!      - if the Server Name is not in the acceptable configured alt-names it throws a
//!        NotValidForName error
//!   - at least one common name entry is either the "base58 encoded identity key" or any configured
//!     domain name
//!     - if none of the common names are in the acceptable configured alt-names it throws a
//!       NotValidForName error
//!   - the public key from the certificate PKI is the server's ed25519 identity key
//!   - cert is signed correctly
//!     - done last to avoid ed25519 signature verification in case string based checks fail
//!   - uses the default [`rustls::client::WebPkiServerVerifier`] to verify TLS 1.2 / TLS 1.3

use ::time::{Duration, OffsetDateTime};
use base64::prelude::*;
use ed25519_dalek::pkcs8::spki::der::pem::LineEnding;
use ed25519_dalek::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey};
use ed25519_dalek::{SigningKey, VerifyingKey};
use rcgen::{Certificate, CertificateParams, DnType, KeyPair};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use rustls::server::{ClientHello, ResolvesServerCert, VerifierBuilderError};
use rustls::sign::CertifiedKey;
use rustls::{CertificateError, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tracing::*;
use webpki_roots::TLS_SERVER_ROOTS;
use x509_parser::prelude::*;

use std::{collections::HashMap, fmt::Debug, fs, path::Path, sync::Arc};

use crate::disguise::{disguise_host, historical_hosts};
use crate::error::TransportError;

pub fn get_cert_signed_by_ed25519<'a>(
    common_name: String,
    signing_key: &SigningKey,
) -> Result<(Certificate, PrivateKeyDer<'a>), TransportError> {
    let pem = signing_key
        .to_pkcs8_pem(LineEnding::LF)
        .expect("failed to create pem from signing key");

    trace!("pem: {pem:?}");

    let ca_private_key = PrivateKeyDer::from_pem_slice(pem.as_bytes())?;

    trace!("private_key: {ca_private_key:?}");

    let key_pair = KeyPair::from_pem_and_sign_algo(&pem, &rcgen::PKCS_ED25519)?;

    trace!("key pair: {key_pair:?}");

    let mut params = CertificateParams::new(vec![common_name.to_string()])?;
    params
        .distinguished_name
        .push(DnType::CommonName, common_name.to_string());
    // rcgen's own default validity window (1975-01-01 to 4096-01-01) is a strong outlier next to
    // an ordinary short-lived certificate, and is visible to a passive observer in the
    // ServerHello alone. The client's verifier never checks these dates (see
    // `verify_server_cert` below), so narrowing them is free.
    params.not_before = OffsetDateTime::now_utc() - Duration::days(1);
    params.not_after = OffsetDateTime::now_utc() + Duration::days(397);
    let cert = params.self_signed(&key_pair)?;

    trace!("cert: {cert:?}");

    Ok((cert, ca_private_key))
}

fn parse_certificate(
    cert_der: &[u8],
) -> Result<X509Certificate<'_>, x509_parser::nom::Err<X509Error>> {
    let res = X509Certificate::from_der(cert_der)?;
    Ok(res.1)
}

#[derive(Debug)]
pub struct IdentityBasedVerifierBuilder {
    alt_names: Vec<String>,
    identity_pubkey: VerifyingKey,
    crypto_provider: Option<Arc<rustls::crypto::CryptoProvider>>,
}

impl IdentityBasedVerifierBuilder {
    pub fn build(self) -> Result<IdentityBasedVerifier, VerifierBuilderError> {
        let pubkey_as_name = bs58::encode(self.identity_pubkey.as_bytes()).into_string();
        trace!("building identity key based verified with key: {pubkey_as_name}");
        // ensure that the alt names contains the public key as a string
        let mut alt_names = self.alt_names;
        if !alt_names.contains(&pubkey_as_name) {
            alt_names.push(pubkey_as_name);
        }

        // create an empty trust store
        let mut roots = RootCertStore::empty();

        // annoyingly rustls wants CA root certificates - might be possible to set a single fake one to keep it happy
        roots.extend(TLS_SERVER_ROOTS.iter().cloned());

        // create a verifier so we can use default implementations
        let default_verifier = if let Some(crypto_provider) = self.crypto_provider {
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crypto_provider).build()?
        } else {
            WebPkiServerVerifier::builder(Arc::new(roots)).build()?
        };

        Ok(IdentityBasedVerifier {
            alt_names,
            server_identity_pubkey: self.identity_pubkey.to_bytes(),
            default_verifier,
        })
    }

    /// Appends alt names to the set accepted for this server certificate verifier.
    /// Can be called multiple times as provided names are appended.
    pub fn with_alt_names(mut self, alt_names: Option<Vec<impl ToString>>) -> Self {
        let mut alt_names: Vec<String> = alt_names
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .filter(|x| !self.alt_names.contains(x))
            .collect();

        self.alt_names.append(&mut alt_names);
        self
    }

    /// Allows a caller to set a custom rustls CryptoProvider. If none is given
    /// the default construction is used which assumes that a default CryptoProvider
    /// has been installed at the crate level.
    pub fn with_crypto_provider(
        mut self,
        crypto_provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Self {
        self.crypto_provider = Some(crypto_provider);
        self
    }
}

#[derive(Debug)]
pub struct IdentityBasedVerifier {
    alt_names: Vec<String>,
    server_identity_pubkey: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH],
    default_verifier: Arc<WebPkiServerVerifier>,
}

impl IdentityBasedVerifier {
    pub fn builder(identity_key: &VerifyingKey) -> IdentityBasedVerifierBuilder {
        IdentityBasedVerifierBuilder {
            alt_names: vec![],
            identity_pubkey: *identity_key,
            crypto_provider: None,
        }
    }
}

impl ServerCertVerifier for IdentityBasedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer,
        intermediates: &[CertificateDer],
        server_name: &ServerName,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, quinn::rustls::Error> {
        trace!(
            ">>>> verify_server_cert: end_entity: {end_entity:?}, intermediates: {intermediates:?}, server_name: {server_name:?}, ocsp_response: {ocsp_response:?}, now: {now:?}",
        );

        // check Server Name against the configured acceptable names
        if !self.alt_names.contains(&server_name.to_str().to_string()) {
            trace!(
                "⛔️ unexpected server name: {:?} {:?}",
                server_name, self.alt_names
            );
            return Err(quinn::rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName,
            ));
        }

        match parse_certificate(end_entity) {
            Ok(cert) => {
                // check Common Name against the configured acceptable names
                if cert.subject.iter_common_name().any(|cn| {
                    cn.as_str().is_ok_and(|v| {
                        trace!("  - CN = {v}");
                        self.alt_names.iter().any(|i| i == v)
                    })
                }) {
                    trace!("✅ acceptable common name");
                } else {
                    trace!("⛔️ unexpected common name");
                    return Err(quinn::rustls::Error::InvalidCertificate(
                        CertificateError::NotValidForName,
                    ));
                }

                // extract the public key
                let public_key = cert.public_key();
                let raw_public_key = public_key.raw;

                trace!("public key in certificate: {public_key:?}, bytes: {raw_public_key:?}");

                // check that the public key associated with the cert matches the identity key of the server
                match ed25519_dalek::pkcs8::PublicKeyBytes::from_public_key_der(raw_public_key) {
                    Ok(pk) => {
                        if let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&pk.to_bytes()) {
                            if vk.to_bytes() == self.server_identity_pubkey {
                                trace!("✅ parsed public key in certificate matches identity key");
                            } else {
                                trace!(
                                    "😢 parsed public key in certificate does not match identity key"
                                );
                                return Err(quinn::rustls::Error::InvalidCertificate(
                                    CertificateError::NotValidForName,
                                ));
                            }
                        } else {
                            trace!(
                                "😢 Could not decode subject public key into a ed25519 public key"
                            );
                        }
                    }
                    Err(_) => {
                        trace!("😢 Could not parse subject public key info from certificate");
                    }
                }

                // the certificate is self-signed, so let it verify itself
                //
                // done last in case cheaper string matching checks fail
                match cert.verify_signature(None) {
                    Ok(()) => {
                        trace!(
                            "✅ self signed certificate is valid using certificate's own public key info"
                        );
                    }
                    Err(_) => {
                        trace!("⛔️ self signed certificate failed to verify signature");
                        return Err(quinn::rustls::Error::InvalidCertificate(
                            CertificateError::BadEncoding,
                        ));
                    }
                }
            }
            Err(_) => {
                return Err(quinn::rustls::Error::InvalidCertificate(
                    CertificateError::BadEncoding,
                ));
            }
        }

        trace!("🌈 everything looks good");
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, quinn::rustls::Error> {
        trace!(">>>> verify_tls12_signature: message: {message:?}, cert: {cert:?}, dss: {dss:?}");
        self.default_verifier
            .verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, quinn::rustls::Error> {
        trace!(">>>> verify_tls13_signature: message: {message:?}, cert: {cert:?}, dss: {dss:?}");
        self.default_verifier
            .verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

/// Picks a certificate by SNI; unrecognized or missing SNI gets the current disguise host.
#[derive(Debug)]
struct SniCertResolver {
    by_sni: HashMap<String, Arc<CertifiedKey>>,
    default: Arc<CertifiedKey>,
}

impl ResolvesServerCert for SniCertResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // rustls lowercases the incoming SNI here; the pubkey name is mixed-case, so match it.
        let cert = client_hello
            .server_name()
            .and_then(|sni| self.by_sni.get(&sni.to_ascii_lowercase()))
            .unwrap_or(&self.default);
        Some(cert.clone())
    }
}

pub struct ServerConfigSource([u8; 32]);

impl ServerConfigSource {
    pub fn from_identity(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn from_identity_base64(id_key_base64: &str) -> Result<Self, TransportError> {
        let key_in = BASE64_STANDARD.decode(id_key_base64)?;
        if key_in.len() != ed25519_dalek::SECRET_KEY_LENGTH {
            return Err(TransportError::config_err(format!(
                "incorrect identity key length: {}, (32 expected)",
                key_in.len()
            )));
        }

        let mut bytes = [0u8; ed25519_dalek::SECRET_KEY_LENGTH];
        bytes.copy_from_slice(&key_in[..ed25519_dalek::SECRET_KEY_LENGTH]);

        Ok(Self::from_identity(bytes))
    }

    pub fn from_pkcs8_pem_file<P: AsRef<Path> + Debug>(path: P) -> Result<Self, TransportError> {
        let pem = fs::read_to_string(path.as_ref())?;
        let signing_key = SigningKey::from_pkcs8_pem(&pem).map_err(|e| {
            TransportError::config_err(format!("failed to parse identity key in {path:?}: {e}"))
        })?;
        Ok(Self::from_identity(signing_key.to_bytes()))
    }

    pub fn into_server_config(self) -> Result<rustls::ServerConfig, TransportError> {
        let key_bytes = self.0;
        info!("initializing from transport identity keypair");
        let signing_key = SigningKey::from_bytes(&key_bytes);
        let verif_key = signing_key.verifying_key();
        let pubkey_as_sn = bs58::encode(verif_key.to_bytes()).into_string();
        let id_pubkey_base64 = BASE64_STANDARD.encode(verif_key.to_bytes());
        let current_disguise = disguise_host(&id_pubkey_base64);

        // Other names a client might still send as SNI: the legacy host, and the pubkey.
        let mut other_names = historical_hosts(&id_pubkey_base64);
        other_names.retain(|name| name != &current_disguise);
        other_names.push(pubkey_as_sn);

        let crypto_provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

        // Build the default (current disguise host) first so it never depends on a lookup.
        let (default_cert, default_key_der) =
            get_cert_signed_by_ed25519(current_disguise.clone(), &signing_key)?;
        let signing_key_arc = crypto_provider
            .key_provider
            .load_private_key(default_key_der.clone_key())?;
        let default = Arc::new(CertifiedKey::new(
            vec![default_cert.der().clone()],
            signing_key_arc.clone(),
        ));

        let mut by_sni = HashMap::with_capacity(other_names.len() + 1);
        by_sni.insert(current_disguise.to_ascii_lowercase(), default.clone());
        for name in other_names {
            let (cert, _) = get_cert_signed_by_ed25519(name.clone(), &signing_key)?;
            let certified = Arc::new(CertifiedKey::new(
                vec![cert.der().clone()],
                signing_key_arc.clone(),
            ));
            // Keyed lowercase to match `resolve`'s lookup; the cert itself keeps `name`'s case.
            by_sni.insert(name.to_ascii_lowercase(), certified);
        }

        Ok(rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SniCertResolver { by_sni, default })))
    }

    pub fn public_identity(&self) -> [u8; 32] {
        SigningKey::from_bytes(&self.0).verifying_key().to_bytes()
    }

    /// Raw 32-byte ed25519 seed backing this identity, for transports (e.g. SSH) that need to
    /// construct their own key material rather than a TLS certificate.
    pub fn identity_seed(&self) -> [u8; 32] {
        self.0
    }

    /// Generate a fresh ed25519 identity using `rng`, for transports generating a server
    /// configuration with no pre-existing key material to reuse.
    pub fn generate<R: rand::CryptoRng + ?Sized>(rng: &mut R) -> Self {
        Self::from_identity(SigningKey::generate(rng).to_bytes())
    }

    /// Encode as a PKCS8 PEM private key, for identities that need to be persisted to disk.
    pub fn to_pkcs8_pem_bytes(&self) -> Result<Vec<u8>, TransportError> {
        let pem = SigningKey::from_bytes(&self.0)
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|e| {
                TransportError::config_err(format!(
                    "failed to encode identity key as PKCS8 PEM: {e}"
                ))
            })?;
        Ok(pem.as_bytes().to_vec())
    }

    /// Encode as the base64 form used for inline (`identity_key`/`client_auth_key`) config
    /// fields.
    pub fn to_base64(&self) -> String {
        BASE64_STANDARD.encode(self.0)
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use ed25519_dalek::SigningKey;
    use ed25519_dalek::pkcs8::{EncodePrivateKey, spki::der::pem::LineEnding};
    use rustls_pki_types::DnsName;
    use std::fs;
    use tempfile::NamedTempFile;

    /// Make sure that client connection using domain name not signed by the
    /// identity key derived cert gives an InvalidCertificate(NotValidForName) error.
    #[test]
    fn certificate_name_validity() {
        // let level = Some(tracing::level_filters::LevelFilter::DEBUG);
        // crate::test_utils::init_subscriber(level);

        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let verif_key = signing_key.verifying_key();
        let encoded_pubkey = bs58::encode(verif_key.to_bytes()).into_string();

        let (cert, _) = get_cert_signed_by_ed25519(encoded_pubkey.clone(), &signing_key).unwrap();
        debug!("HERE 00");

        // ensure that the crypto provider is initialized
        let crypto_provider = rustls::crypto::CryptoProvider::get_default()
            .unwrap_or(&Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .clone();

        let verifier = IdentityBasedVerifier::builder(&verif_key)
            .with_crypto_provider(crypto_provider.clone())
            .with_alt_names(Some(vec!["localhost"]))
            .build()
            .expect("failed to initialize tls cert verifier");

        // Make sure that domains not included in the alt names return a NotValidForName error
        let sn = DnsName::try_from_str("other-domain.example.com").unwrap();
        let result = verifier.verify_server_cert(
            cert.der(),
            &[],
            &ServerName::DnsName(sn),
            &[],
            UnixTime::now(),
        );

        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err(),
            rustls::Error::InvalidCertificate(CertificateError::NotValidForName)
        );

        // Make sure that the encoded public key is a valid SN
        let sn = DnsName::try_from_str(&encoded_pubkey).unwrap();
        let result = verifier.verify_server_cert(
            cert.der(),
            &[],
            &ServerName::DnsName(sn),
            &[],
            UnixTime::now(),
        );

        assert!(result.is_ok());

        // Make sure that items included in the alt-names are valid for SN
        let sn = DnsName::try_from_str("localhost").unwrap();
        let result = verifier.verify_server_cert(
            cert.der(),
            &[],
            &ServerName::DnsName(sn),
            &[],
            UnixTime::now(),
        );

        assert!(result.is_ok());
    }

    /// rcgen's own default validity window is 1975-01-01 to 4096-01-01, a strong outlier next
    /// to an ordinary certificate. Make sure the generated cert no longer carries those dates.
    #[test]
    fn certificate_validity_window_is_not_the_rcgen_default() {
        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let encoded_pubkey = bs58::encode(signing_key.verifying_key().to_bytes()).into_string();

        let (cert, _) = get_cert_signed_by_ed25519(encoded_pubkey, &signing_key).unwrap();
        let parsed = parse_certificate(cert.der()).unwrap();
        let validity = parsed.validity();
        let now = OffsetDateTime::now_utc().unix_timestamp();

        // rcgen's own sentinel dates, as Unix timestamps (1975-01-01T00:00:00Z, 4096-01-01T00:00:00Z).
        assert_ne!(validity.not_before.timestamp(), 157_766_400);
        assert_ne!(validity.not_after.timestamp(), 67_090_118_400);

        // The window should actually bracket "now" with roughly a year on the far side, not just
        // avoid the two sentinel values by coincidence.
        assert!(validity.not_before.timestamp() <= now);
        assert!(validity.not_after.timestamp() > now + Duration::days(300).whole_seconds());
        assert!(validity.not_after.timestamp() < now + Duration::days(500).whole_seconds());
    }

    #[test]
    fn rustls_handshake() {
        // let level = Some(tracing::level_filters::LevelFilter::DEBUG);
        // crate::test_utils::init_subscriber(level);

        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let verif_key = signing_key.verifying_key();
        let encoded_pubkey = bs58::encode(verif_key.to_bytes()).into_string();

        let (cert, ca_private_key) =
            get_cert_signed_by_ed25519(encoded_pubkey.clone(), &signing_key).unwrap();

        // ensure that the crypto provider is initialized
        let crypto_provider = rustls::crypto::CryptoProvider::get_default()
            .unwrap_or(&Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .clone();

        let verifier = IdentityBasedVerifier::builder(&verif_key)
            .with_crypto_provider(crypto_provider.clone())
            .build()
            .expect("failed to initialize tls cert verifier");

        let client_config = rustls::ClientConfig::builder_with_provider(crypto_provider.clone())
            .with_protocol_versions(rustls::DEFAULT_VERSIONS)
            .expect("rustls client config init failed")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();

        let sn = encoded_pubkey.try_into().unwrap();
        let mut client = rustls::ClientConnection::new(Arc::new(client_config), sn).unwrap();

        let server_config = rustls::ServerConfig::builder_with_provider(crypto_provider.clone())
            .with_protocol_versions(rustls::DEFAULT_VERSIONS)
            .expect("rustls server config init failed")
            .with_no_client_auth()
            .with_single_cert(vec![cert.into()], ca_private_key)
            .unwrap();

        let mut server = rustls::ServerConnection::new(Arc::new(server_config)).unwrap();

        assert!(
            drive_handshake(&mut client, &mut server),
            "handshake did not complete"
        );
    }

    /// Drives a client/server handshake over in-memory pipes; returns whether it completed.
    fn drive_handshake(
        client: &mut rustls::ClientConnection,
        server: &mut rustls::ServerConnection,
    ) -> bool {
        let (mut server_rx, mut client_tx) = std::io::pipe().unwrap();
        let (mut client_rx, mut server_tx) = std::io::pipe().unwrap();

        let mut handshake_complete = false;
        let mut iterations = 0;
        const MAX_ITERATIONS: usize = 10; // Prevent infinite loops

        while !handshake_complete && iterations < MAX_ITERATIONS {
            iterations += 1;
            let mut progress = false;
            if client.wants_write() {
                client.write_tls(&mut client_tx).unwrap();
                progress = true;
            }

            if server.wants_read() {
                match server.read_tls(&mut server_rx) {
                    Ok(0) => break, // EOF
                    Ok(_) => {
                        if server.process_new_packets().is_err() {
                            return false;
                        }
                        progress = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("Server read error: {e}"),
                }
            }

            if server.wants_write() {
                server.write_tls(&mut server_tx).unwrap();
                progress = true;
            }

            if client.wants_read() {
                match client.read_tls(&mut client_rx) {
                    Ok(0) => break, // EOF
                    Ok(_) => {
                        if client.process_new_packets().is_err() {
                            return false;
                        }
                        progress = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("Client read error: {e}"),
                }
            }

            handshake_complete = !client.is_handshaking() && !server.is_handshaking();

            if !progress {
                break;
            }
        }

        handshake_complete
    }

    /// A client sending `sni` as its own server name, accepting the pubkey plus `accepted_name`
    /// (the name it expects back - not necessarily `sni` itself).
    fn client_connection_for(
        server_pubkey: &VerifyingKey,
        sni: &str,
        accepted_name: &str,
        crypto_provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> rustls::ClientConnection {
        let verifier = IdentityBasedVerifier::builder(server_pubkey)
            .with_alt_names(Some(vec![sni.to_string(), accepted_name.to_string()]))
            .with_crypto_provider(crypto_provider.clone())
            .build()
            .expect("failed to initialize tls cert verifier");

        let client_config = rustls::ClientConfig::builder_with_provider(crypto_provider)
            .with_protocol_versions(rustls::DEFAULT_VERSIONS)
            .expect("rustls client config init failed")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();

        let server_name: ServerName = sni.to_string().try_into().unwrap();
        rustls::ClientConnection::new(Arc::new(client_config), server_name).unwrap()
    }

    /// The CN of the certificate the server actually presented, post-handshake.
    fn served_cert_cn(client: &rustls::ClientConnection) -> String {
        let der = client
            .peer_certificates()
            .and_then(|certs| certs.first())
            .expect("handshake completed, so a peer certificate was presented");
        let cert = parse_certificate(der).expect("server cert parses");
        cert.subject
            .iter_common_name()
            .next()
            .and_then(|cn| cn.as_str().ok())
            .expect("server cert has a CN")
            .to_string()
    }

    /// A client on any descriptor generation (legacy host, current disguise host, or the raw
    /// pubkey) completes a handshake against [`ServerConfigSource::into_server_config`].
    #[test]
    fn sni_cert_resolver_accepts_every_generation_a_client_might_hold() {
        // Needed once per test binary; `into_server_config` assumes it's already installed.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let verif_key = signing_key.verifying_key();
        let pubkey_as_sn = bs58::encode(verif_key.to_bytes()).into_string();
        let id_pubkey_base64 = BASE64_STANDARD.encode(verif_key.to_bytes());
        let current_disguise = disguise_host(&id_pubkey_base64);

        let crypto_provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

        for sni in [
            crate::disguise::LEGACY_SHARED_HOST.to_string(),
            current_disguise,
            pubkey_as_sn,
        ] {
            let server_config = ServerConfigSource::from_identity(signing_key.to_bytes())
                .into_server_config()
                .expect("server config build failed");
            let mut server = rustls::ServerConnection::new(Arc::new(server_config)).unwrap();
            let mut client = client_connection_for(&verif_key, &sni, &sni, crypto_provider.clone());

            assert!(
                drive_handshake(&mut client, &mut server),
                "handshake failed for a client expecting SNI {sni:?}"
            );
            assert_eq!(
                served_cert_cn(&client),
                sni,
                "server should have served a cert named after the SNI it received"
            );
        }
    }

    /// A client with an unrecognized or missing SNI still connects via the default cert.
    #[test]
    fn sni_cert_resolver_falls_back_to_the_current_disguise_host_for_unknown_sni() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let verif_key = signing_key.verifying_key();
        let id_pubkey_base64 = BASE64_STANDARD.encode(verif_key.to_bytes());
        let current_disguise = disguise_host(&id_pubkey_base64);

        let crypto_provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

        let server_config = ServerConfigSource::from_identity(signing_key.to_bytes())
            .into_server_config()
            .expect("server config build failed");
        let mut server = rustls::ServerConnection::new(Arc::new(server_config)).unwrap();

        // Bare IP omits SNI entirely (TLS only sends it for DNS names).
        let mut client = client_connection_for(
            &verif_key,
            "203.0.113.1",
            &current_disguise,
            crypto_provider,
        );

        assert!(
            drive_handshake(&mut client, &mut server),
            "handshake should still succeed via the resolver's default cert"
        );
        assert_eq!(
            served_cert_cn(&client),
            current_disguise,
            "an unrecognized SNI should get the current disguise host's cert, not the pubkey's"
        );
    }

    /// A fresh descriptor's `host` is always a name the resolver actually serves.
    #[test]
    fn descriptor_host_matches_a_name_the_resolver_actually_serves() {
        let signing_key: SigningKey = SigningKey::generate(&mut rand::rng());
        let verif_key = signing_key.verifying_key();
        let id_pubkey_base64 = BASE64_STANDARD.encode(verif_key.to_bytes());
        let descriptor_host = disguise_host(&id_pubkey_base64);

        assert!(historical_hosts(&id_pubkey_base64).contains(&descriptor_host));
    }

    #[test]
    fn read_pkcs8_pem_file_parses_valid_ed25519_key() {
        let expected_key = SigningKey::from_bytes(&[7u8; ed25519_dalek::SECRET_KEY_LENGTH]);
        let pem = expected_key
            .to_pkcs8_pem(LineEnding::LF)
            .expect("failed to encode key as PKCS8 PEM");

        let pem_file = NamedTempFile::new().expect("failed to create temporary PEM file");
        fs::write(pem_file.path(), pem.as_bytes()).expect("failed to write temporary PEM file");

        let source = ServerConfigSource::from_pkcs8_pem_file(pem_file.path())
            .expect("failed to parse PEM file");
        assert_eq!(
            source.public_identity(),
            expected_key.verifying_key().to_bytes()
        );
    }
}
