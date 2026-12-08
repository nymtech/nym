# gateway-web-tls Spec Delta

## ADDED Requirements

### Requirement: Key-exchange groups follow the OpenSSL version that nginx runs with

The ansible nginx role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` SHALL detect the OpenSSL version that nginx runs with, from `nginx -V`, and MUST prefer the "running with" version over the "built with" version when both are present. When that version is 3.5 or later, they SHALL write exactly this directive into `/etc/nginx/snippets/nym-ssl-options.conf`:

`ssl_ecdh_curve "?*X25519MLKEM768:?SecP384r1MLKEM1024:?MLKEM1024 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072";`

When that version is below 3.5, including OpenSSL 3.4 and 1.1.1, they MUST NOT write an `ssl_ecdh_curve` directive. In both cases `nginx -t` MUST pass after the change. The HTTPS vhost (port 8443) and the WSS vhost (port 9001) both include the snippet, so the rule applies to both.

#### Scenario: A host on OpenSSL 3.5 negotiates each ML-KEM group
- **WHEN** the role has run on Ubuntu 26.04 or Debian 13 and a client connects with `openssl s_client -groups <group>` for each of `X25519MLKEM768`, `SecP384r1MLKEM1024` and `MLKEM1024`
- **THEN** the handshake completes on the HTTPS port and on port 9001 and reports that group

#### Scenario: A classical key share is upgraded to ML-KEM
- **WHEN** a client connects to a host on OpenSSL 3.5 with `openssl s_client -groups X25519:X25519MLKEM768`
- **THEN** the server sends a HelloRetryRequest and the connection ends on `X25519MLKEM768`

#### Scenario: A client without ML-KEM is not affected
- **WHEN** a Nym client built with the `ring` provider connects over WSS to a host on OpenSSL 3.5
- **THEN** it negotiates X25519, as it did before the change

#### Scenario: A host below OpenSSL 3.5 keeps the default groups
- **WHEN** the role runs on Ubuntu 22.04, Ubuntu 24.04, Ubuntu 25.04, Debian 12 or Debian 11
- **THEN** the snippet has no `ssl_ecdh_curve` directive and `nginx -t` passes

#### Scenario: The running OpenSSL wins over the build OpenSSL
- **WHEN** `nginx -V` prints "built with OpenSSL 3.0.13" and "running with OpenSSL 3.5.5"
- **THEN** the detected version is 3.5.5 and the directive is written

### Requirement: Hosts without post-quantum key exchange are reported to the operator

On a host where nginx runs with OpenSSL below 3.5, the role and the script SHALL print a message that states the host has no post-quantum key exchange and that the operator should upgrade to Ubuntu 26.04 or Debian 13. The run MUST NOT fail for this reason.

#### Scenario: The upgrade message is printed
- **WHEN** the role runs on Ubuntu 24.04
- **THEN** the play output names the host, states that post-quantum key exchange is not available and names Ubuntu 26.04 and Debian 13, and the play succeeds

### Requirement: Gateway certificates use an ECDSA P-384 key

The role and the script SHALL request certificates with `--key-type ecdsa --elliptic-curve secp384r1`. When the existing certificate's key is not ECDSA P-384, they SHALL re-issue it once with `certbot certonly --cert-name <name> --key-type ecdsa --elliptic-curve secp384r1 --force-renewal`. When the existing key is already P-384, they MUST NOT force a renewal. This rule MUST NOT depend on the OpenSSL version.

#### Scenario: An RSA certificate is replaced
- **WHEN** the role runs on a host whose certificate has an RSA key
- **THEN** the served leaf certificate has an ECDSA P-384 key after the run

#### Scenario: A P-256 certificate is replaced
- **WHEN** the role runs on a host whose certificate has an ECDSA P-256 key
- **THEN** the served leaf certificate has an ECDSA P-384 key after the run

#### Scenario: A second run does not re-issue
- **WHEN** the role runs again on a host that already serves a P-384 certificate
- **THEN** certbot is not called with `--force-renewal` and the certificate serial number is unchanged

### Requirement: Certbot failures are reported

When certbot fails, the role SHALL report the failure and the certbot error text for that host, and the play MUST end as failed for that host. The role MUST NOT deploy the WSS vhost on a host that has no certificate. The script SHALL print the certbot error and MUST NOT report success.

#### Scenario: A failed issuance is visible
- **WHEN** certbot fails on a host, for example because port 80 is not reachable
- **THEN** the play output for that host shows the certbot error, the host is marked failed, and no WSS vhost is deployed without a certificate

### Requirement: TLS 1.2 stays enabled

The SSL snippet SHALL keep TLS 1.2 and TLS 1.3 enabled.

#### Scenario: A TLS 1.2 client connects
- **WHEN** a client connects with `openssl s_client -tls1_2` to a gateway after the change
- **THEN** the handshake completes

### Requirement: Operators get an upgrade guide with a validation step

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST end in a validation step that gives exact commands and their expected output, and MUST use port 8443 for the HTTPS checks.

#### Scenario: The guide tells the operator how to confirm ML-KEM
- **WHEN** an operator on OpenSSL 3.5 follows either tab to the end
- **THEN** the validation step has run `openssl s_client -connect <HOSTNAME>:8443 -groups X25519MLKEM768` and the operator has seen `Negotiated TLS1.3 group: X25519MLKEM768` and `NIST CURVE: P-384`

### Requirement: The node HTTPS site is on port 8443 on every node

The ansible nginx role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` SHALL serve the node HTTPS site (landing page and node API) on port 8443 on every node, mixnodes and gateways, with or without WireGuard. They MUST NOT offer a setting that puts it on port 443, and MUST NOT contain code that hands port 443 between nginx and nym-bridge. A node that serves the HTTPS site on port 443 SHALL move it to port 8443 and allow `8443/tcp` in the host firewall that the tooling manages. The port 80 vhost SHALL serve `/.well-known/acme-challenge/` and SHALL redirect every other request to `https://$host:8443$request_uri`.

#### Scenario: A node that served HTTPS on 443 moves to 8443
- **WHEN** the role or the script runs on a node whose nginx served the HTTPS site on port 443
- **THEN** nginx serves the HTTPS site on port 8443, no nginx vhost listens on port 443, and `curl -sI http://<host>/` returns `301` with `Location: https://<host>:8443/`

#### Scenario: The bridge keeps 443 on a WireGuard gateway
- **WHEN** the role or the script runs on a WireGuard gateway where nym-bridge listens on port 443
- **THEN** nym-bridge still listens on port 443 and nginx serves the HTTPS site on port 8443
