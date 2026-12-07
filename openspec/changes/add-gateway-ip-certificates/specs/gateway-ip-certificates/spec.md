# gateway-ip-certificates Spec Delta

## ADDED Requirements

### Requirement: IP certificates use a pinned, checksum-verified lego release binary

For IP address certificates the ansible nginx role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` SHALL use lego, installed from the official GitHub releases (https://github.com/go-acme/lego/releases) into `/usr/local/bin`, on every supported distro. The release version (`lego_version`, `LEGO_VERSION`) and the SHA-256 of its `linux` tarball for `amd64` and `arm64` (`lego_sha256`, `LEGO_SHA256_AMD64`, `LEGO_SHA256_ARM64`) SHALL be variables, and the pinned version MUST be 4.35.0 or later. The pinned SHA-256 values MUST come from the release's published checksums file. Before the install, the tooling MUST check the downloaded tarball against the pinned SHA-256, and MUST NOT install a binary when the check fails. The role and the script MUST pin the same version and checksums.

They MUST NOT detect or require a distro-packaged ACME client for IP certificates, and MUST NOT skip the IP certificate because of the host's distro. Hostname certificates SHALL stay on the distro certbot. nginx and OpenSSL SHALL stay distro packages.

#### Scenario: The binary is installed on the oldest and the newest supported distro
- **WHEN** the role runs with no hostname on Ubuntu 22.04 and on Debian 13
- **THEN** `/usr/local/bin/lego --version` prints the pinned version on both, and the two binaries have the same SHA-256

#### Scenario: A wrong checksum installs nothing
- **WHEN** the role or the script runs with a pinned SHA-256 that does not match the downloaded tarball
- **THEN** the run fails with a checksum error for that host, `/usr/local/bin/lego` does not exist, and the node runs as before

#### Scenario: A second run does not download again
- **WHEN** the role runs on a host where `/usr/local/bin/lego` already has the pinned version
- **THEN** no download takes place and the task reports no change

#### Scenario: The role and the script pin the same release
- **WHEN** the pin check compares the role defaults with the script defaults
- **THEN** the version and both SHA-256 values are equal

#### Scenario: A hostless Ubuntu gateway is not skipped
- **WHEN** the role runs on Ubuntu 24.04 or Ubuntu 26.04 with no hostname
- **THEN** it requests an IP certificate, as it does on Debian 13

### Requirement: The IP certificate is a Let's Encrypt shortlived P-384 certificate for the announced public addresses

On every gateway, with or without a hostname, the role and the script SHALL request a certificate from Let's Encrypt with the `shortlived` profile, an ECDSA P-384 key and the http-01 challenge through a web root. The subject alternative names SHALL be the public IP addresses the node announces: its IPv4 address and, when `public_ipv6` (ansible) or `PUBLIC_IPV6` (script) is set, that IPv6 address. They SHALL first request one certificate for all of those addresses. If that order fails, they SHALL request a certificate for the IPv4 address only, and SHALL then print a warning that names each announced address the certificate does not cover and states that clients reach that address over `ws://` only. A gateway with a hostname MUST also keep its certbot hostname certificate. A failed IP certificate request MUST fail the run, and there MUST be no setting that skips the IP certificate.

#### Scenario: A hostless gateway gets a trusted certificate on every supported distro
- **WHEN** the role runs on Ubuntu 22.04, 24.04 or 26.04, or on Debian 12 or 13, with no hostname and port 80 reachable
- **THEN** `openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP>` prints `Verify return code: 0 (ok)` and the leaf key is ECDSA P-384

#### Scenario: A failed IPv6 challenge falls back to IPv4 only
- **WHEN** the order for the IPv4 and IPv6 addresses fails because the IPv6 challenge fails
- **THEN** the gateway gets a certificate for the IPv4 address only, announces only that address in `wss_covered_ips`, and the run prints a warning that names the IPv6 address

#### Scenario: A hostname gateway gets both certificates
- **WHEN** the role runs on a gateway with a hostname
- **THEN** it keeps the certbot hostname certificate and also gets an IP certificate

#### Scenario: A failed IP certificate request fails the run
- **WHEN** the IPv4-only request also fails
- **THEN** the run fails for that host

### Requirement: The port 80 vhost serves the http-01 challenge for the IP addresses

On every gateway the role and the script SHALL add a default HTTP server on port 80 for the node's IP addresses with its own web root (`/var/www/nym-ip`). In every port 80 server block they write, for a hostname or for IP addresses, `location ^~ /.well-known/acme-challenge/` MUST be present and MUST take precedence over the location that proxies the landing page to `127.0.0.1:8080`.

#### Scenario: The challenge path is served by nginx on a WireGuard gateway
- **WHEN** a file `probe` exists in the challenge directory of a gateway that serves HTTPS on 8443 and proxies port 80 to nym-node
- **THEN** `curl http://<IP>/.well-known/acme-challenge/probe` returns the file, and a request for a missing challenge file returns 404 from nginx, not a response from nym-node

### Requirement: The IP certificate renews without operator action and inside the rate limits

The role and the script SHALL install a systemd timer that runs `lego renew` with `--dynamic`, ARI on, `--key-type ec384` and a `--renew-hook` that reloads nginx. The certificate MUST renew before it expires, and a renewal run MUST NOT request a new certificate when the current one is not yet due.

#### Scenario: Three renewal cycles pass without action
- **WHEN** a hostless gateway runs for at least three renewal cycles
- **THEN** nginx serves each new certificate, no operator action was needed, and no renewal run met a rate limit

#### Scenario: A renewal run on a fresh certificate does nothing
- **WHEN** the renewal timer fires one hour after issuance
- **THEN** no order is placed with Let's Encrypt

### Requirement: The vhosts use the IP certificate and the node announces only after it exists

On every gateway the HTTPS vhost and the WSS vhost with the IP certificate SHALL be the default servers of their ports, because rustls sends no SNI for an IP address. On a gateway with a hostname, a second HTTPS vhost and a second WSS vhost SHALL serve the hostname certificate under `server_name <hostname>`. The node SHALL announce its WSS port, its `wss_covered_ips` and its `https_port` only after the certificate exists. `wss_covered_ips` MUST list exactly the addresses in the issued certificate. `https_port` MUST equal the port nginx serves HTTPS on (443 or 8443, from `nginx_https_port` or `HTTPS_PORT`). The role MUST NOT pass the new flags to a nym-node version that does not know them.

#### Scenario: The announcement matches what nginx serves
- **WHEN** the role has finished on a hostless WireGuard gateway with HTTPS on 8443
- **THEN** `/api/v1/gateway/client-interfaces/mixnet-websockets` returns `wss_port` 9001, `wss_covered_ips` with the certificate's addresses and `https_port` 8443

#### Scenario: nginx picks the certificate by SNI
- **WHEN** a gateway with hostname `gateway.example` has both certificates
- **THEN** `openssl s_client -connect <IP>:9001 -servername gateway.example` gets the hostname certificate, and the same command without `-servername` gets the IP certificate, on 9001 and on the HTTPS port

#### Scenario: No certificate, no announcement
- **WHEN** certificate issuance fails on a hostless gateway
- **THEN** the node announces no WSS port and no covered addresses, and clients keep the `ws://` path

### Requirement: Operators get an upgrade guide with a validation step

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST end in a validation step with exact commands and expected output, MUST name the ports to open at the provider (`tcp/80`, `tcp/9001`, and `tcp/8443` or `tcp/443`), and MUST state the 443 case controlled by `HTTPS_PORT` or `nginx_https_port`.

#### Scenario: The guide tells the operator how to confirm the certificate
- **WHEN** an operator follows either tab to the end
- **THEN** the validation step has checked the listening ports with `ss -lntup`, the lego version, the renewal timer, the certificate with `openssl s_client -verify_ip`, and the announced fields with a request to the node's `mixnet-websockets` endpoint
