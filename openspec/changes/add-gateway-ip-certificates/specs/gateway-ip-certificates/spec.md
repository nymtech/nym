# gateway-ip-certificates Spec Delta

## ADDED Requirements

### Requirement: IP certificates use a pinned, checksum-verified lego release binary

For IP address certificates the ansible nginx role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` SHALL use lego, installed from the official GitHub releases (https://github.com/go-acme/lego/releases) into `/usr/local/bin`, on every supported distro. The release version (`lego_version`, `LEGO_VERSION`) and the SHA-256 of its `linux` tarball for `amd64` and `arm64` (`lego_sha256`, `LEGO_SHA256_AMD64`, `LEGO_SHA256_ARM64`) SHALL be variables, and the pinned version SHALL be 5.10.3, used with the lego 5 command line. The pinned SHA-256 values MUST come from the release's published checksums file. Before the install, the tooling MUST check the downloaded tarball against the pinned SHA-256, and MUST NOT install a binary when the check fails. The role and the script MUST pin the same version and checksums.

They MUST NOT detect or require a distro-packaged ACME client for IP certificates, and MUST NOT skip the IP certificate because of the host's distro. Hostname certificates SHALL stay on the distro certbot. nginx and OpenSSL SHALL stay distro packages.

#### Scenario: The binary is installed on the oldest and the newest supported distro
- **WHEN** the role runs with no hostname on Ubuntu 22.04 and on Debian 13
- **THEN** `/usr/local/bin/lego --version` prints the pinned version on both, and the two binaries have the same SHA-256

#### Scenario: A wrong checksum installs nothing
- **WHEN** the role or the script runs with a pinned SHA-256 that does not match the downloaded tarball
- **THEN** the run fails with a checksum error for that host, `/usr/local/bin/lego` does not exist, and the run stops before the nginx configuration changes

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

On every gateway, with or without a hostname, the role and the script SHALL request a certificate from Let's Encrypt with the `shortlived` profile, an ECDSA P-384 key and the http-01 challenge through a web root. The subject alternative names SHALL be the public IP addresses the node announces: its IPv4 address and, when `public_ipv6` (ansible) or `PUBLIC_IPV6` (script) is set, that IPv6 address. They SHALL first request one certificate for all of those addresses. If that order fails, they SHALL request a certificate for the IPv4 address only. A gateway with a hostname MUST also keep its certbot hostname certificate. A failed IP certificate request MUST fail the run, and there MUST be no setting that skips the IP certificate.

#### Scenario: A hostless gateway gets a trusted certificate on every supported distro
- **WHEN** the role runs on Ubuntu 22.04, 24.04 or 26.04, or on Debian 12 or 13, with no hostname and port 80 reachable
- **THEN** `openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP>` prints `Verify return code: 0 (ok)` and the leaf key is ECDSA P-384

#### Scenario: A failed IPv6 challenge falls back to IPv4 only
- **WHEN** the order for the IPv4 and IPv6 addresses fails because the IPv6 challenge fails, on a gateway with a WSS port from an earlier run
- **THEN** the gateway gets a certificate for the IPv4 address only, the tooling writes the IPv4 address back with `--public-ips`, does not announce the WSS port in that run, and the run fails with an error that names the IPv6 address

#### Scenario: A failed IPv6 challenge on a new gateway announces no WSS
- **WHEN** the same order fails on a gateway whose configuration has no WSS port
- **THEN** the gateway gets a certificate for the IPv4 address only, the tooling does not write the addresses back and does not announce the WSS port, the node keeps announcing both addresses, which clients reach over `ws://` only, and the run fails with an error that names the IPv6 address

#### Scenario: A hostname gateway gets both certificates
- **WHEN** the role runs on a gateway with a hostname
- **THEN** it keeps the certbot hostname certificate and also gets an IP certificate

#### Scenario: A failed IP certificate request fails the run
- **WHEN** the IPv4-only request also fails
- **THEN** the run fails for that host

### Requirement: The port 80 vhost serves the http-01 challenge for the IP addresses

On every gateway the role and the script SHALL add a default HTTP server on port 80 for the node's IP addresses with its own web root (`/var/www/nym-ip`). In every port 80 server block they write, for a hostname or for IP addresses, `location ^~ /.well-known/acme-challenge/` MUST be present and MUST take precedence over the location that redirects port 80 to `https://<host>:8443`.

#### Scenario: The challenge path is served by nginx
- **WHEN** a file `probe` exists in the challenge directory of a gateway that serves HTTPS on 8443 and redirects other port 80 requests
- **THEN** `curl http://<IP>/.well-known/acme-challenge/probe` returns the file, and a request for a missing challenge file returns 404 from nginx, not a redirect

### Requirement: The IP certificate renews without operator action and inside the rate limits

The role and the script SHALL install a systemd timer and a oneshot service that runs `lego run` with `--key-type EC384`, `--cert.name nym-ip`, `--profile shortlived` and one `-d` for each covered address, and reloads nginx with `ExecStartPost=systemctl reload nginx`. The service MUST run lego under `flock -n -E 0 /run/lock/lego.lock`, and the ansible task and the script MUST run lego under `flock /run/lock/lego.lock`, so that the three paths never run lego at the same time. The certificate MUST renew before it expires, and a renewal run MUST NOT request a new certificate when the current one is not yet due.

#### Scenario: Three renewal cycles pass without action
- **WHEN** a hostless gateway runs for at least three renewal cycles
- **THEN** nginx serves each new certificate, no operator action was needed, and no renewal run met a rate limit

#### Scenario: A renewal run on a fresh certificate does nothing
- **WHEN** the renewal timer fires one hour after issuance
- **THEN** no order is placed with Let's Encrypt

#### Scenario: A renewal run while the setup holds the lock
- **WHEN** the renewal timer fires while the ansible play or the script runs lego
- **THEN** the service ends with status 0 and does not run lego

### Requirement: The vhosts use the IP certificate and the node announces only after it exists

On every gateway the HTTPS vhost and the WSS vhost with the IP certificate SHALL be the default servers of their ports, because rustls sends no SNI for an IP address. On a gateway with a hostname, a second HTTPS vhost and a second WSS vhost SHALL serve the hostname certificate under `server_name <hostname>`. The node SHALL announce its WSS port (`--announce-wss-port`) only after the certificate exists and covers every address the node announces. The node announces no new self-described field: clients and monitors read the announced IP addresses, hostname and WSS port that nym-node and nym-api already serve.

#### Scenario: The announcement matches what nginx serves
- **WHEN** the role has finished on a hostless gateway with HTTPS on 8443
- **THEN** `/api/v1/gateway/client-interfaces/mixnet-websockets` returns `wss_port` 9001, and every address in the `ip_address` list of `/api/v1/host-information` is in the certificate's subject alternative names

#### Scenario: nginx picks the certificate by SNI
- **WHEN** a gateway with hostname `gateway.example` has both certificates
- **THEN** `openssl s_client -connect <IP>:9001 -servername gateway.example` gets the hostname certificate, and the same command without `-servername` gets the IP certificate, on 9001 and on the HTTPS port

#### Scenario: No certificate, no announcement
- **WHEN** certificate issuance fails on a hostless gateway
- **THEN** the node announces no WSS port, and clients keep the `ws://` path

### Requirement: The certificate covers every announced address of a node that announces WSS

A node that announces a WSS port SHALL have an IP certificate that covers every address it announces. A node that announces no WSS port can announce an address that its certificate does not cover: clients reach that node over `ws://` only. A certificate that covers only some of the announced addresses is an operator error. Changed on 2026-12-14: the first version required full coverage from every node with a certificate, and its fallback scenario wrote back on a new gateway, which the write-back condition below did not permit. When the tooling can check the coverage and the certificate leaves out an announced address, it MUST write the covered addresses back to the node configuration with `--public-ips` when the configuration has a WSS port from an earlier run, MUST NOT announce the WSS port in that run, MUST restart `nym-node` after the write-back when the running node announces other addresses, so that the running node stops announcing the uncovered address, and MUST fail the run with an error that names each uncovered address and tells the operator to open `tcp/80` on it and run again, or to stop announcing it. A WSS port that an earlier run announced stays in the node configuration, also when the certificate covers no address, for example after it expired and the renewal failed; then the tooling writes nothing back. The timer renewal repairs a failed renewal for the same addresses. After an address change whose order failed, the renewal unit still holds the old addresses, and the timer does not order the new ones. The run whose order failed fails the host and names the lego error, so the operator sees it, fixes the cause and runs the play or the script again. The ansible nginx role records the error in the fact `ip_cert_uncovered_error`, and the post tasks of `deploy.yml` fail the host at the end of the play, so the roles after nginx still run. `setup-nginx-proxy-wss.sh` prints the error to stderr and exits with 1 at the end. Only the ansible nginx role and `setup-nginx-proxy-wss.sh` announce the WSS port; `nym-node-install.sh` MUST NOT. The tooling keeps the list of covered addresses (`ip_cert_covered` in ansible, `COVERED_IPS` in the script) for the `-d` arguments of the lego renewal. The network monitor penalises a gateway whose announced address does not serve a valid, unexpired IP address certificate (`add-gateway-tls-config-score`).

#### Scenario: An IPv4-only certificate fails the ansible play
- **WHEN** the role runs on a gateway with a WSS port from an earlier run that announces `1.2.3.4` and `2001:db8::1`, and the certificate covers only `1.2.3.4`
- **THEN** the role writes `--public-ips 1.2.3.4` to the node configuration, does not announce the WSS port in that run, restarts `nym-node` once so that `/api/v1/host-information` lists only `1.2.3.4`, the roles after nginx run, and the play fails for that host with an error that names `2001:db8::1`

#### Scenario: An IPv4-only certificate fails the script
- **WHEN** `setup-nginx-proxy-wss.sh` runs on the same gateway
- **THEN** it writes `--public-ips 1.2.3.4` to the node configuration, restarts an active `nym-node` whose running announcement differs, prints an error that names `2001:db8::1` to stderr, does not announce the WSS port in that run, and exits with 1

#### Scenario: Full coverage announces WSS
- **WHEN** the certificate covers every announced address
- **THEN** the tooling announces `--announce-wss-port 9001` and the run succeeds

### Requirement: Operators get an upgrade guide with a validation step

The operator changelog SHALL carry an upgrade guide for this change with a "Manual steps" tab and an "Ansible" tab. Each tab MUST end in a validation step with exact commands and expected output, and MUST name the ports to open at the provider (`tcp/80`, `tcp/9001` and `tcp/8443`).

#### Scenario: The guide tells the operator how to confirm the certificate
- **WHEN** an operator follows either tab to the end
- **THEN** the validation step has checked the listening ports with `ss -lntup`, the lego version, the renewal timer, the certificate with `openssl s_client -verify_ip`, the announced WSS port with a request to the node's `mixnet-websockets` endpoint, and the announced addresses with a request to its `host-information` endpoint
