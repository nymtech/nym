# Phase 2: IP Address Certificates and `wss://<ip>` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A gateway without a hostname gets a Let's Encrypt IP certificate through a pinned lego release binary, on every supported distro, announces its WSS port once that certificate covers every address it announces, and clients and monitors reach it over `wss://<ip>` and `https://<ip>:<port>`.

**Architecture:** The nginx role gains an IP path: install a pinned, checksum-verified lego binary from the official GitHub releases, serve a port 80 vhost for the IP addresses, request a `shortlived` P-384 certificate for IPv4 and IPv6 with an IPv4-only fallback, and renew it. nym-node gains no new field: the tooling announces `wss_port` only when the certificate covers every announced address, and fails the setup when it covers only some of them. Clients read the announced `ip_addresses`, `hostname` and `wss_port` from the data they already fetch, and build one ordered list of listeners from them: `wss://` on the announced IP addresses that the `address family` setting selects, then `wss://<hostname>`, then the same entries over `ws://` during the transition (changed on 2026-12-08; see the design's "Client connection order across the phases").

Changed on 2026-12-08: the first version of this plan added two self-described fields, `wss_covered_ips` and `https_port` (with `nym-node` flags, environment variables and config keys), a nym-api `WebSocketsV3`, `NymNodeDataV3` and `SkimmedNodeV3` with `BasicEntryInformationV2` on new `/v4/unstable/nym-nodes/skimmed` routes, a validator-client fallback from those routes to v2, and a `wss_covered_ips` field in the topology. All of them are removed. Clients already have each gateway's announced `ip_addresses` and `wss_port`. The operator rule replaces the field: a node announces its addresses and has no certificate, or announces its addresses and has a certificate for all of them. A certificate for only some of them is the operator's error: the setup fails where it can check, and the network monitor will penalise it (phase 4). Tasks 6, 7 and 8 are removed and keep their numbers, so that the references from the README and other plans stay valid.

**Tech Stack:** Ansible, nginx, lego (pinned upstream release 5.9.0, lego 5 command line), systemd timers, `flock`, Rust (serde, sqlx/SQLite, tokio-tungstenite, url), the wasm client.

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 2". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- ACME client for IP certificates: a pinned lego release binary from the official GitHub releases (https://github.com/go-acme/lego/releases), on every supported distro. Ansible and `setup-nginx-proxy-wss.sh` install it into `/usr/local/bin` only after its SHA-256 matches the pinned value, which comes from the release's published checksums file. The version and the checksums are variables. Hostname certificates stay on the distro certbot. nginx and OpenSSL stay distro packages.
- Certificate: Let's Encrypt profile `shortlived` (160 hours), P-384 key, http-01 challenge through a web root, IP addresses in the SAN.
- lego 5 command line, as built in #7502 (`roles/nginx/tasks/ip_certificate_lego.yml`, tasks "Request the IP address certificate for all addresses" and "... for the IPv4 address only" on `feature/nginx-mlkem-phase-2-ops`): `lego run --path <lego_path> --server <lego_server> --email <email> --accept-tos --key-type EC384 --http --http.webroot <web root> --cert.name nym-ip --profile shortlived -d <address> ...`, with `--force-cert-domains` for a new order. Renewal runs the same `lego run`, which renews only when the certificate is due (changed on 2026-12-08; the first version named the lego 4 `lego renew --dynamic --renew-hook`).
- `deploy.yml` writes `public_ipv6` in canonical form (`ipaddress.ip_address`) in a `pre_task` tagged `always`, and `setup-nginx-proxy-wss.sh` does the same for `PUBLIC_IPV6`. lego compares addresses as text with the certificate, which holds the canonical form; another notation of the same address makes each timer run place an order (built 2026-12-08).
- The renewal unit, the ansible task and `setup-nginx-proxy-wss.sh` share the lock `/run/lock/lego.lock`: the unit runs lego under `flock -n -E 0` (it ends without error when the lock is held), the task and the script run lego under `flock` (they wait). The unit reloads nginx with a plain `ExecStartPost=systemctl reload nginx` (decided 2026-12-08).
- Rate limits: 5 certificates per exact identifier set per 7 days, 50 new orders per IPv6 /64 per 7 days. No renewal job may request a certificate on every run.
- Every node that runs the nginx role offers an IP certificate (every gateway; a default mixnode skips the role, `deploy.yml:43`). A hostname certificate is an optional extra (changed 2026-12-07, during building; see the design's "Changes after planning"). A node with a hostname also keeps its certbot hostname certificate. nginx serves the IP certificate from the `default_server` blocks and the hostname certificate from a `server_name <hostname>` block, on the HTTPS port and on 9001. A failed IP certificate request fails the run. There is no opt-out to stay on `ws://` only.
- Every gateway can get an IP certificate. There is no ACME client detection and no skip path. A checksum mismatch or an unsupported CPU architecture fails the task before anything is installed.
- A client builds one ordered list of up to six listeners for each gateway (the design's order table). The `address family` client setting selects the addresses: `IPv4 only` (default), `IPv4 and IPv6`, `IPv6 only`. `no_hostname` drops the hostname entries, `must_use_tls` drops the `ws://` entries, and the wasm client on an HTTPS page drops the `ws://` entries. An entry the gateway does not announce is left out. Any error on an entry moves the client to the next one, and each entry has its own connect limit: 2 seconds by default, the same for every address family. IPv6 URLs use brackets: `wss://[2001:db8::1]:9001`.
- A node that announces `wss_port` must have a certificate that covers every address it announces. Where the tooling can check this (ansible, `setup-nginx-proxy-wss.sh`), a certificate for only some of the addresses makes the tooling write the covered addresses back with `--public-ips` and fail the run. It does not announce `wss_port` in that run (decided 2026-12-08). After the write-back it restarts `nym-node` when the running node announces other addresses, so that the node stops announcing the uncovered address; a WSS port from an earlier run stays (changed on 2026-12-10: the first version restarted only after the coverage check passed, so the running node kept the uncovered address). The write-back needs a WSS port from an earlier run. On a new gateway the tooling does not write back and does not announce WSS, the node keeps announcing the uncovered address over `ws://` only, and the run fails (decided 2026-12-14).
- Only the ansible nginx role and `setup-nginx-proxy-wss.sh` announce WSS. `nym-node-install.sh` does not (decided 2026-12-08).
- No self-described field, nym-api type, nym-api route or topology field changes. No bincode format changes. The client stores keep their two listener fields: `gateway_listener` holds the first entry and `fallback_listener` the others, separated by single spaces (changed on 2026-12-10: the first build added a nullable column).
- nym-node-status-api tries HTTPS on 8443, then on 443, because every node moves its node HTTPS site to 8443 (phase 1; decided 2026-12-08).
- Rust tasks end with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.
- Ansible paths are relative to `ansible/nym-node/`.
- Operator docs: every new page has a `diataxis:` frontmatter field. New snippet files for this phase have the prefix `ip-certificate-`. Operator copy is British English in short active sentences, with no marketing tone, no emojis, no em dashes and no hard-wrapped paragraphs. It names no person. It does not use the plan's phase numbers.
- Values decided on 2026-12-08 go into the docs as they are: the lego pin 5.9.0, the page date `2026-12-07`, the penalty values of phase 4 ("the changelog announces each step before it applies"). A value that is still not known is written as text, not as a marker: a client release is "a later client release that the changelog names", and a `ws://` date is "not set; the changelog announces it". No task invents a value.

## Review Focus

1. A gateway with a hostname that announces `wss_port` and has no IP certificate yet. Expected: the client tries `wss://<ip>`, the TLS handshake fails once, and the client connects to `wss://<hostname>`. This lasts until the gateway has an IP address certificate; the phase 4 penalty is the lever. Test in Task 10 (built as `a_certificate_rejection_moves_to_the_next_entry` in `common/client-libs/gateway-client/src/client/tests.rs` on `feature/nginx-mlkem-phase-2-rust`) and Task 11, step 5.
2. A certificate that covers only some of the announced addresses. Expected on a gateway with a WSS port from an earlier run: the ansible play and `setup-nginx-proxy-wss.sh` write the covered addresses back with `--public-ips`, restart `nym-node` when the running node announces other addresses, fail and name the uncovered addresses, and do not announce `wss_port` in that run. On a new gateway they do not write back, do not announce `wss_port`, and fail. Pinned by Task 5, steps 2 and 4.
3. A gateway that announces no `wss_port`. Expected: the list has only the `ws://` entries during the transition. Test in Task 9 (built as `entry_listeners_without_a_wss_port_have_only_ws_entries` in `common/topology/src/node.rs` on `feature/nginx-mlkem-phase-2-rust`).
4. An old nym-node binary (operator pins `nym_version`). Expected: the play passes, because the role passes only `--announce-wss-port`, which every supported release knows. Pinned by Task 5, step 5.
5. A client database written before this release. Expected: stored gateways still load; the one URL in `fallback_listener` reads as a list of one, so the row reads as a list of two. There is no migration (Task 10). Changed on 2026-12-10: the first version also required an older binary to read a database that this release wrote; the owner dropped downgrade support.
6. NymVPN mixnet mode (`no_hostname(true)`, default setting). Expected: two entries during the transition, `wss://<IPv4>` and `ws://<IPv4>`, each with the 2 second connect limit, so 4 s at worst, inside the 30 s `MIXNET_CLIENT_STARTUP_TIMEOUT` of `nym-registration-client` (Task 10).
7. A client registered under `IPv4 and IPv6` on a network with IPv4 only. Expected: the start builds the list from the topology with the current setting, and key refresh builds the list from the gateway's current nym-api entry with the current setting, so it dials the IPv4 entries (Task 10, Task 11).

## File Structure

Ansible:

- Rename `roles/nginx/tasks/main.yml` to `roles/nginx/tasks/site.yml`. New `main.yml` decides which path runs.
- Create `roles/nginx/tasks/lego.yml`: installs the pinned lego binary.
- Create `roles/nginx/tasks/ip_certificate.yml`, `ip_certificate_lego.yml`.
- Create `roles/nginx/tasks/templates/lego-renew.service.j2` and `lego-renew.timer.j2`.
- Modify the three vhost templates in `roles/nginx/tasks/templates/`.
- Create `roles/nym/tasks/announce_tls.yml`. Modify `roles/nym/tasks/config.yml`.
- Modify `playbooks/deploy.yml`, `playbooks/inventory/all`, `playbooks/group_vars/all.yml`.
- Create `tests/lego_pin.yml` (localhost asserts), `tests/lego_pin_matches.sh` and `tests/acceptance/phase2.sh`.

Rust:

- `common/topology/src/node.rs`.
- `common/client-libs/gateway-client/src/client/mod.rs` (the list type and the wasm connect), `websockets.rs` (the connect loop) and `tests.rs`.
- `common/client-core/src/init/types.rs`, `init/mod.rs`, `init/helpers.rs`.
- `common/client-core/gateways-storage/src/types.rs`, `gateways-storage/src/backend/fs_backend/manager.rs`, and `common/wasm/client-core/src/storage/types.rs`. No new migration: the list goes into the two existing columns (Task 10).
- The client configuration types, the SDK builder, the native client arguments, the wasm client options and `nym-registration-client/src/builder/config.rs` (the `address family` setting).
- `nym-api/src/network_monitor/monitor/sender.rs` and `nym-network-monitor-v3/nym-network-monitor-route-client/src/session.rs` (they build `GatewayListeners`).
- `common/network-defaults/src/constants.rs` and `nym-node-status-api/nym-node-status-api/src/db/models.rs`.

Operator docs (paths relative to `documentation/docs/`):

- Create `content/operators/nodes/nym-node/configuration/ip-certificates.mdx` (explanation page, Task 14). Modify `content/operators/nodes/nym-node/configuration/_meta.js` to list it.
- Create `components/operators/snippets/ip-certificate-changelog.mdx`, `ip-certificate-upgrade-manual.mdx` and `ip-certificate-upgrade-ansible.mdx` (Task 13). Modify `content/operators/changelog.mdx` to import and render them.
- Modify `content/operators/nodes/nym-node/configuration/proxy-configuration.mdx` and `content/operators/orchestration/ansible.mdx` (how-to, Tasks 4 and 12), and `components/operators/snippets/ports-nym-node.mdx` (Task 13).

---

## Part A: ansible

### Task 1: Install the pinned lego release binary

**Files:**
- Create: `roles/nginx/tasks/lego.yml`, `tests/lego_pin.yml`
- Modify: `roles/nginx/defaults/main.yml`

**Interfaces:**
- Produces, in the role defaults:
  - `lego_version: "5.9.0"` (decided 2026-12-08), without the `v`.
  - `lego_sha256`: `amd64: 996d191bd3684e812df703d8dd72cf4f8afe8965f41c5bf49da1f2df9904a793`, `arm64: 3bce4a80ae89416ce3f31dc661e2a6e3c1e98e2c96217091f20bee46a9647dcc`, the SHA-256 values of the `linux_amd64` and `linux_arm64` tarballs from the release's published checksums file. #7502 sets these values and the version in `roles/nginx/defaults/main.yml` and in `setup-nginx-proxy-wss.sh`.
  - `lego_bin: /usr/local/bin/lego`.
  - `lego_arch_expr` (`amd64` for `x86_64`, `arm64` for `aarch64`, otherwise empty) and `lego_url_expr` (the tarball URL for `lego_version` and the architecture).
- Produces: fact `lego_arch`.

This builder's call replaces the earlier distro-only rule. There is no detection of a distro ACME client and no skip path.

- [ ] **Step 1: Verify the release layout.** Nobody has checked the asset names. For the chosen version `V`:

```bash
curl -fsSL -o /tmp/lego_checksums.txt https://github.com/go-acme/lego/releases/download/vV/lego_V_checksums.txt
grep -E 'lego_vV_linux_(amd64|arm64)\.tar\.gz$' /tmp/lego_checksums.txt
curl -fsSLI https://github.com/go-acme/lego/releases/download/vV/lego_vV_linux_amd64.tar.gz | grep -i '^content-length'
```

Expected, for `V` = `5.9.0`: the checksums file downloads, the `grep` prints the two lines with the SHA-256 values above, and the tarball exists. If a name differs, record the real names and use them in `lego_url_expr`.

- [ ] **Step 2: Write the failing test** `tests/lego_pin.yml` (localhost, `gather_facts: false`, loads the role defaults), one `assert` each: `lego_arch_expr` gives `amd64` for `ansible_architecture=x86_64`, `arm64` for `aarch64` and an empty string for `armv7l`; `lego_url_expr` for `amd64` equals the URL of step 1; `lego_version is version('5.9.0', '>=')`; both values of `lego_sha256` match `^[0-9a-f]{64}$`. The built test (`tests/lego_pin.yml` on `feature/nginx-mlkem-phase-2-ops`) has these assertions.

- [ ] **Step 3: Run it.** `ansible-playbook tests/lego_pin.yml`. Expected: FAIL, the variables are undefined.

- [ ] **Step 4: Add the defaults, then run the test.** Expected: all assertions pass.

- [ ] **Step 5: Write `lego.yml`:**

1. `set_fact: lego_arch`. `fail` when it is empty: `No lego release binary for {{ ansible_architecture }}. No IP certificate on this host.` There is no `ip_cert_enabled` setting and no way to stay on `ws://` only (the design, phase 2, item 5).
2. Run `{{ lego_bin }} --version`, `changed_when: false`, `failed_when: false`. The next three tasks run only when the output does not contain `lego_version`.
3. `get_url` the tarball to a temporary directory with `checksum: "sha256:{{ lego_sha256[lego_arch] }}"`. A mismatch fails the task here.
4. `unarchive` it there and `copy` the `lego` file to `lego_bin`, owner `root`, mode `0755`.
5. Remove the temporary directory.

- [ ] **Step 6: Check on Ubuntu 22.04, the oldest supported release, and on Debian 13.** Run the role with `hostname=""`, then `/usr/local/bin/lego --version` and `sha256sum /usr/local/bin/lego`.
Expected: `lego version <lego_version>`, and the same binary hash on both hosts. A second run reports no change.

- [ ] **Step 7: Check that a wrong checksum installs nothing.** On a host without lego: `ansible-playbook playbooks/deploy.yml --tags nginx -e '{"lego_sha256": {"amd64": "0000000000000000000000000000000000000000000000000000000000000000", "arm64": "0000000000000000000000000000000000000000000000000000000000000000"}}' --limit <host>`.
Expected: the `get_url` task fails with a checksum error, and `ls /usr/local/bin/lego` reports no such file.

- [ ] **Step 8: Commit**

```bash
git add ansible/nym-node/roles/nginx ansible/nym-node/tests/lego_pin.yml
git commit -m "nginx role: install a pinned, checksum-verified lego release binary"
```

### Task 2: Run the nginx role without a hostname, with a port 80 vhost for the IP addresses

**Files:**
- Rename: `roles/nginx/tasks/main.yml` to `roles/nginx/tasks/site.yml`
- Create: `roles/nginx/tasks/main.yml`
- Modify: `roles/nginx/tasks/templates/nginx-site.conf.j2`, `nginx-site-ssl.conf.j2`, `wss-config.conf.j2`
- Modify: `playbooks/deploy.yml`, `roles/nym/tasks/config.yml`, `playbooks/inventory/all`

**Interfaces:**
- Consumes: `lego.yml` (Task 1); `certificate.yml` (phase 1).
- Produces, as built in #7502 (`roles/nginx/tasks/main.yml`, task "Set the nginx sites", on `feature/nginx-mlkem-phase-2-ops`): facts `ip_cert_addresses` (list: `public_ip`, then `public_ipv6` when set), `nginx_ip_site` (the IP site on every node: `name: nym-ip`, `server_name: _`, `default_server: true`, `web_root: /var/www/nym-ip`, `fullchain` and `privkey` under `{{ lego_path }}/certificates/nym-ip.*`), `nginx_hostname_site` (the hostname site with the certbot paths) and `nginx_sites` (the IP site, plus the hostname site when `hostname` is set). Inventory variable `public_ipv6` (default `""`).

Changed on 2026-12-07, during the build: every node offers an IP certificate, so there is no "IP mode" and "hostname mode". The first version of this task had facts `nginx_ip_mode`, `nginx_site_name`, `nginx_server_name`, `nginx_web_root`, `nginx_cert_fullchain`, `nginx_cert_privkey` and a setting `ip_cert_enabled`; none of them exists in the code.

- [ ] **Step 1: Keep the play condition** in `deploy.yml`: the role runs when `nginx_enabled | default(mode != 'mixnode') | bool`, with or without a hostname. The role checks that `email` is set.

- [ ] **Step 2: Write the new `main.yml`:** (1) set the site facts above; (2) `import_tasks: lego.yml` on every node; (3) `include_tasks: site.yml`.

- [ ] **Step 3: Change `site.yml` and the three templates** to loop over `nginx_sites` and read `nginx_site.server_name`, `web_root`, `fullchain`, `privkey` and `default_server` in place of `hostname` paths. The IP site's three `listen` lines get `default_server`: rustls sends no SNI for an IP address, so nginx must serve this certificate by default. `site.yml` runs `ip_certificate.yml` (Task 3) on every node and `certificate.yml` when the node has a hostname. `nginx_tls_sites` (the sites whose certificate exists) decides which HTTPS and WSS vhosts are enabled (`tls-state.yml`, `tls-vhosts.yml`). The landing page deploys for every site. The HTTPS port is 8443 on every node (phase 1; decided 2026-12-08).

- [ ] **Step 4: Announce the IPv6 address.** In `roles/nym/tasks/config.yml`, `--public-ips` becomes `{{ public_ip }}{{ (',' ~ public_ipv6) if (public_ipv6 | default('') | length > 0) else '' }}`. Document `public_ipv6` in `playbooks/inventory/all` under the optional variables: the operator sets it when the host has a public IPv6 address with port 80 reachable.

- [ ] **Step 5: Verify on a hostname host that its hostname site did not change**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local --tags nginx --check --diff --limit <hostname-host>`
Expected: no diff in `/etc/nginx/sites-available/<hostname>*` other than the HTTPS port move of phase 1. The IP site files `nym-ip*` are new.

- [ ] **Step 6: Verify the IP path up to the HTTP stage.** Deploy to an Ubuntu 24.04 host and to a Debian 13 host, each with `hostname=""`. Then, from another machine: `curl -s -o /dev/null -w '%{http_code}' http://<ip>/.well-known/acme-challenge/x`.
Expected: `404` served by nginx (the location exists, the file does not).

- [ ] **Step 7: Commit**

```bash
git add ansible/nym-node
git commit -m "nginx role: run without a hostname and serve a port 80 vhost for the node's IP addresses"
```

### Task 3: IP certificate with lego, SAN fallback and renewal

**Files:**
- Create: `roles/nginx/tasks/ip_certificate.yml`, `ip_certificate_lego.yml`, `templates/lego-renew.service.j2`, `templates/lego-renew.timer.j2`
- Create: `tests/acceptance/phase2.sh`

**Interfaces:**
- Consumes: `ip_cert_addresses`, `nginx_ip_site`, `email`, `lego_bin`, `lego_path`, `lego_server`.
- Produces: `nginx_ip_cert_present`, `ip_cert_covered` (the entries of `ip_cert_addresses` that the issued certificate covers, empty when there is none), `lego_result` and `lego_error` (read by the `post_tasks` of `deploy.yml`). `ip_cert_covered` was named `wss_covered_ips` before 2026-12-08; it is a local fact and no longer the name of a self-described field.

- [ ] **Step 1: Verify the lego 5 command line.** On a host set up by Tasks 1 and 2, port 80 reachable, nginx serving `/var/www/nym-ip`. `<ipv6>` is the plain address in `-d`; lego takes it without brackets:

```bash
lego --version
lego run --help | grep -E -- '--profile|--cert.name|--force-cert-domains|--key-type|--http.webroot'
flock /run/lock/lego.lock lego run --path /var/lib/lego --server https://acme-staging-v02.api.letsencrypt.org/directory \
  --email <email> --accept-tos --key-type EC384 --http --http.webroot /var/www/nym-ip \
  --cert.name nym-ip --profile shortlived --force-cert-domains -d <ipv4> -d <ipv6>
openssl x509 -in /var/lib/lego/certificates/nym-ip.crt -noout -text | grep -E 'IP Address|NIST CURVE|Not After'
flock /run/lock/lego.lock lego run --path /var/lib/lego --server https://acme-staging-v02.api.letsencrypt.org/directory \
  --email <email> --accept-tos --key-type EC384 --http --http.webroot /var/www/nym-ip \
  --cert.name nym-ip --profile shortlived -d <ipv4> -d <ipv6>
```

Expected: `lego version 5.9.0`; the `grep` prints each flag; the first `run` places an order and writes `nym-ip.crt`; the certificate shows both `IP Address:` entries, `NIST CURVE: P-384`, and `Not After` about 160 hours ahead; the second `run` directly after issue places no order and exits 0, because the certificate is not due. Record the point in the lifetime at which `lego run` renews, and whether ARI needs a flag, in the commit message.

- [ ] **Step 2: Write the acceptance script** `tests/acceptance/phase2.sh IPV4 [IPV6] HTTPS_PORT` (`HTTPS_PORT` is `8443`). For each address and for ports `HTTPS_PORT` and `9001`: `openssl s_client -connect ENDPOINT -verify_return_error -verify_ip ADDR </dev/null` must print `Verify return code: 0 (ok)`, and the certificate must show `NIST CURVE: P-384`. `ENDPOINT` is `ADDR:PORT` for IPv4 and `[ADDR]:PORT` for IPv6, because OpenSSL 3.5 rejects `-connect 2001:db8::1:9001` as ambiguous; `-verify_ip` takes the plain address. `curl` URLs use the same brackets. The built script has an `endpoint()` function for this (`tests/acceptance/phase2.sh` on `feature/nginx-mlkem-phase-2-ops`). Then `curl -s http://ADDR:8080/api/v1/gateway/client-interfaces/mixnet-websockets` must return JSON whose `wss_port` is `9001` (passes after Task 5). Last, `curl -s http://IPV4:8080/api/v1/host-information` must list in `data.ip_address` no address outside the checked addresses, so the certificate covers every announced address.

- [ ] **Step 3: Run it against the Task 2 host.** Expected: FAIL at the first `s_client` (connection refused on 9001).

- [ ] **Step 4: Write `ip_certificate.yml`,** in this order, as built in #7502 (`roles/nginx/tasks/ip_certificate.yml` on `feature/nginx-mlkem-phase-2-ops`):

1. `import_tasks: ip_certificate_lego.yml`.
2. `stat` the certificate file `nginx_ip_site.fullchain`, register `nginx_ip_cert`.
3. Only `when: nginx_ip_cert.stat.exists`: for each entry of `ip_cert_addresses`, `openssl x509 -in <fullchain> -noout -checkip <address>` with `failed_when: false` (OpenSSL 3.5 exits 1 for an address the certificate does not cover).
4. `set_fact`: `nginx_ip_cert_present` from the `stat`, and `ip_cert_covered` as the entries whose check printed ` does match certificate`. Without a certificate the loop is skipped and `ip_cert_covered` is empty.
5. After the coverage fact, and only when `ip_cert_covered` is not empty: install `lego-renew.service` and `lego-renew.timer`, then enable and start the timer. When coverage is empty, a unit from an earlier run keeps its addresses; after an address change the next run of the play or the script orders the new addresses.

- [ ] **Step 5: Write `ip_certificate_lego.yml`,** as built in #7502 (`roles/nginx/tasks/ip_certificate_lego.yml` on `feature/nginx-mlkem-phase-2-ops`), with the lock of D8:

1. Use `{{ lego_bin }}` from Task 1 in every command below, and run each `lego run` under `flock /run/lock/lego.lock`, which waits while the renewal unit holds the lock (built in #7502: the tasks "Check whether another lego run holds the lego lock" and "Report the wait for the lego lock" print a message, then the request runs under `flock`).
2. `stat` the certificate and, when it exists, check each entry of `ip_cert_addresses` with `openssl x509 -checkip`. Also check the expiry with `openssl x509 -checkend 0` and count the `IP Address:` entries of `openssl x509 -ext subjectAltName`. Set `lego_needs_order` when the certificate is absent, has expired, does not cover every entry, or holds a different number of addresses than `ip_cert_addresses`, and `lego_covers_ipv4` when it is valid and covers `public_ip`. So a changed, added or removed address, an earlier IPv4-only fallback, or an expired certificate makes the role order again. A removed address needs the order because `lego run` without `--force-cert-domains` renews for the union of `-d` and the certificate addresses. `ip_certificate.yml` counts no address as covered when the certificate has expired (built 2026-12-08).
3. When `lego_needs_order`: `lego run` with the arguments of the global constraint, `--force-cert-domains` (an existing certificate would otherwise be renewed for its own addresses), and one `-d` per entry of `ip_cert_addresses`. `failed_when: false`, register `lego_request`.
4. When that order failed, `ip_cert_addresses` has more than one entry, and the certificate does not cover `public_ip` already: the same command with `-d {{ public_ip }}` only, register `lego_request_ipv4`. A certificate that already covers IPv4 stays, so a rerun does not spend the duplicate certificate limit.
5. Keep the result in `lego_result` and the lego error lines in `lego_error`. The `post_tasks` of `deploy.yml` fail the host on `lego_result.rc != 0` ("Fail on an IP address certificate error", tagged `always`).

The renewal units (`templates/lego-renew.service.j2`, `lego-renew.timer.j2`):

- `lego-renew.service`: `Type=oneshot`. `ExecStart=/usr/bin/flock -n -E 0 /run/lock/lego.lock {{ lego_bin }} run <arguments of the global constraint> {% for address in ip_cert_covered %} -d {{ address }}{% endfor %}`. `flock -n` exits 1 when the lock is held, and `-E 0` makes that exit 0, so a timer run during a play ends without error. `ExecStartPost=systemctl reload nginx` reloads nginx after each run; no comparison of serial numbers. The first version of the unit had no lock and passed `--deploy-hook "systemctl reload nginx"`; #7502 builds the unit with the lock and `ExecStartPost` (decided 2026-12-08).
- `lego-renew.timer`: `OnCalendar=*-*-* 00/6:00:00`, `RandomizedDelaySec=1h`, `Persistent=true`. Four checks a day leave several retries inside the renewal window of a 160-hour certificate, and `lego run` places no order while the certificate is not due.

Known limit: while IPv6 port 80 stays closed, each rerun places one order for all addresses that fails at validation. Let's Encrypt limits failed validations per identifier, so many reruns can reach that limit. The play fails and names the address each time.

- [ ] **Step 6: Deploy and run the acceptance script** on one host of each supported release: Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13. Expected: the `s_client` and curve checks pass for IPv4 and IPv6 on both ports.

- [ ] **Step 7: SAN fallback.** On the host, drop inbound IPv6 on port 80 (`ip6tables -I INPUT -p tcp --dport 80 -j DROP`), delete `/var/lib/lego/certificates/*`, run the playbook, then `openssl x509 ... -ext subjectAltName`.
Expected: one `IP Address:` entry, the IPv4 address; `ip_cert_covered` in the play output has one entry; the role writes the IPv4 address back with `--public-ips`, and the play fails for the host because the IPv6 address is not covered (Task 5, step 2). Remove the rule.

- [ ] **Step 8: Renewal and the lock.** Run `systemctl start lego-renew.service` three times in a row; expected: `journalctl -u lego-renew` shows no new order. Hold the lock with `flock /run/lock/lego.lock sleep 60 &` and run `systemctl start lego-renew.service`; expected: the unit ends with status 0 and no lego output. Then leave the host for three renewal cycles (about 14 days with the point recorded in step 1). Expected: `journalctl -u lego-renew` shows three renewals and no `rateLimited` error, and after each one `openssl s_client` shows a later `Not After`.

- [ ] **Step 9: Commit**

```bash
git add ansible/nym-node
git commit -m "nginx role: IP certificate with lego, IPv4-only fallback and a renewal timer"
```

### Task 4: lego in `setup-nginx-proxy-wss.sh`, and how to move the pin

**Files:**
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`
- Create: `ansible/nym-node/tests/lego_pin_matches.sh`

**Interfaces:**
- Consumes: `lego_version`, `lego_sha256` (Task 1).
- Produces in the script: `LEGO_VERSION` (`5.9.0`), `LEGO_SHA256_AMD64`, `LEGO_SHA256_ARM64` (defaults equal to the ansible defaults, each overridable from the environment), and a function `install_lego`. The script runs each `lego run` under `flock /run/lock/lego.lock` and writes the same renewal unit as the role (D8; built in #7502 on `feature/nginx-mlkem-phase-2-ops`).

This task takes the place of the earlier certbot 5.4 path, which no longer exists. Hostname certificates stay on the distro certbot in both ansible and the script.

- [ ] **Step 1: Write the failing check** `tests/lego_pin_matches.sh`: read `lego_version` and the two `lego_sha256` values from `roles/nginx/defaults/main.yml`, read the three defaults from the script, and exit non-zero with a message when a pair differs, or when a value is not a version (`^[0-9]+\.[0-9]+\.[0-9]+$`) or not a SHA-256 (`^[0-9a-f]{64}$`).

- [ ] **Step 2: Run it.** Expected: FAIL, the script has no `LEGO_VERSION`.

- [ ] **Step 3: Write `install_lego`.** It returns at once when `/usr/local/bin/lego --version` prints `LEGO_VERSION`. Otherwise it maps `uname -m` to `amd64` or `arm64` (any other value: print the Task 1 message and exit non-zero), downloads the tarball and the release's checksums file to a `mktemp -d` directory, checks that the checksums file has a line with the pinned SHA-256 and the tarball name, runs `sha256sum -c` on that line, and only then extracts `lego` and installs it with `install -m 0755 -o root`. Any failed check prints the expected and the actual hash and exits non-zero before the install. The script calls `install_lego` only on its IP path.

- [ ] **Step 4: Run the check, `bash -n` and `shellcheck`.** Expected: all pass.

- [ ] **Step 5: Check the failure path.** `LEGO_SHA256_AMD64=0000000000000000000000000000000000000000000000000000000000000000 EMAIL=<email> bash setup-nginx-proxy-wss.sh` on a host without lego.
Expected: a checksum error, a non-zero exit, and no `/usr/local/bin/lego`.

- [ ] **Step 6: Write down how to move the pin** in `documentation/docs/content/operators/orchestration/ansible.mdx` (how-to): choose the release, copy the two SHA-256 values from its published checksums file into the role defaults and the script, run `tests/lego_pin.yml` and `tests/lego_pin_matches.sh`, then repeat Task 3, steps 1, 6 and 8 on one host. A host picks up a new pin on its next role or script run; the renewal timer uses whatever binary is installed.

- [ ] **Step 7: Commit**

```bash
git add scripts/nym-node-setup/setup-nginx-proxy-wss.sh ansible/nym-node/tests/lego_pin_matches.sh documentation/docs
git commit -m "setup-nginx-proxy-wss: install the pinned lego release binary"
```

### Task 5: Announce WSS, and fail on a certificate that does not cover every address

Changed on 2026-12-08: the first version of this task detected the flags `--announce-wss-covered-ips` and `--announce-https-port` with `nym-node run --help`, set `nym_node_tls_announce`, passed both flags, and only printed a warning for an uncovered address. The flags are removed, and an uncovered address now fails the play.

**Files:**
- Create: `roles/nym/tasks/announce_tls.yml`
- Modify: `roles/nginx/tasks/site.yml` (last tasks), `playbooks/deploy.yml` (`post_tasks`)

**Interfaces:**
- Consumes: `ip_cert_covered`, `ip_cert_addresses`, `nginx_ip_cert_present`, `wss_port`.
- Produces: fact `ip_cert_uncovered_error` (string), set when the certificate exists and does not cover every entry of `ip_cert_addresses`.

Changed on 2026-12-08 (D4): on a coverage failure the role writes the covered addresses back to the node with `--public-ips` and still fails. #7502 builds it in `site.yml`, task "Write the covered addresses back to the nym-node config", after "Keep the coverage error"; the first version set the error and skipped the announcement, with no write-back.

- [ ] **Step 1: Write `announce_tls.yml`:** run `nym-node run --mode {{ mode }} -w --init-only --public-ips {{ nym_announce_ips | join(',') }} --announce-wss-port {{ wss_port }}` (the WSS port only when `nym_announce_wss` is not false; `--public-ips` too, because a run with `-t nginx` skips `config.yml`), then read `/api/v1/gateway/client-interfaces/mixnet-websockets` and `/api/v1/host-information` from the running node and restart `nym-node` when its announced addresses, sorted, are not equal to `nym_announce_ips`, sorted, or, when `nym_announce_wss` is not false, its WSS port is not `wss_port`. The address check is for equality, not containment: after a write-back `nym_announce_ips` holds the covered addresses only, and a running node that still announces an uncovered address must restart. #7502 builds this at `roles/nym/tasks/announce_tls.yml:38-45`. A checksum of the config file around the command misses the `--public-ips` change that `config.yml` wrote earlier in the play, and a config that a failed init saved (built 2026-12-08). No `--help` probe: every supported `nym-node` knows `--announce-wss-port`.

- [ ] **Step 2: Check the coverage.** In `site.yml`, after the IP certificate tasks, read `public_ips` and `announce_wss_port` from the nym-node config: after a run with `-t nginx` the config can hold an address that the play does not have. When the node is not a mixnode, the certificate exists, and an entry of `ip_cert_addresses` or of the config `public_ips` is not in `ip_cert_covered`, set `ip_cert_uncovered_error` to `The IP address certificate does not cover {{ uncovered | join(', ') }}. Open tcp/80 on that address and run again, or stop announcing it.` Then, when `ip_cert_covered` is not empty and the config has a WSS port (`announce_wss_port` above 0), write the covered addresses back through `announce_tls.yml` with `nym_announce_ips: ip_cert_covered` and `nym_announce_wss: false`. It restarts `nym-node` when the running node announces other addresses, so that the node stops announcing the uncovered address. A WSS port that an earlier run announced stays in the node configuration. Changed on 2026-12-10: the first version did not restart here, and the running node kept the uncovered address next to its WSS port (#7502 builds the restart in `site.yml`, task "Write the covered addresses back to the nym-node config"). In `deploy.yml`, add a `post_tasks` entry tagged `always` that fails the host with that message when the fact is defined. The failure waits for the end of the play, as the certbot and lego failures do, so the tunnel and quic roles still run.

- [ ] **Step 3: Announce.** The last task of `site.yml` is `include_role: name=nym tasks_from=announce_tls`, `when` the node is not a mixnode, the certificate exists, `ip_cert_covered` is not empty, `ip_cert_uncovered_error` is not defined, and the play is not in check mode. A node therefore announces `wss_port` only when the certificate covers every address it announces.

- [ ] **Step 4: Deploy and run** `tests/acceptance/phase2.sh` on the Task 3 hosts. Expected: all checks pass, including the `wss_port` check and the check that every announced address is covered. On the fallback host of Task 3, step 7: the play fails for the host with the message of step 2, which names the IPv6 address; the role restarted `nym-node` once, and `curl -s http://127.0.0.1:8080/api/v1/host-information` lists only the IPv4 address; and the run does not announce `wss_port`.

- [ ] **Step 5: Old binary.** Set `nym_version` to an older release on a test host and deploy. Expected: the play passes, the node runs, and the JSON has `wss_port: 9001`.

- [ ] **Step 6: Commit**

```bash
git add ansible/nym-node
git commit -m "ansible: announce the WSS port once the IP certificate covers every address"
```

---

## Part B: clients and monitors

### Task 6: removed

Changed on 2026-12-08: this task added the self-described fields `wss_covered_ips` and `https_port` to nym-node, with their flags, environment variables and config keys. It is removed. A gateway announces `wss_port` only when its certificate covers every announced address, so clients need no list of covered addresses.

### Task 7: removed

Changed on 2026-12-08: this task added `WebSocketsV3`, `NymNodeDataV3` changes, `BasicEntryInformationV2` and `SkimmedNodeV3` to nym-api and served them on `/v4/unstable/nym-nodes/skimmed`. It is removed. No nym-api type or route changes in this phase.

### Task 8: removed

Changed on 2026-12-08: this task added validator-client methods for the v4 routes, with a fallback to v2. It is removed with Task 7. Clients keep the skimmed node queries they use today.

### Task 9: Topology builds the ordered listener list

Changed on 2026-12-08: the first version of this task added `EntryDetails::wss_covered_ips` and `TryFrom<&SkimmedNodeV3> for RoutingNode`, and took `wss://<ip>` only for an address in both `ip_addresses` and `wss_covered_ips`. The second version (the first build of #7503) returned two slots from `ws_entry_address_with_fallback` and `wss_entry_address_with_fallback`, on one address picked with `prefer_ipv6`. Both are replaced by one ordered list (the design's "Client connection order across the phases"). Changed on 2026-12-10: the first build of the list put `AddressFamily`, `ListenerOptions`, the builder, a numeric rank and the constant `PLAIN_WS_LISTENERS_PERMITTED` in `nym-topology`. After review the setting moved to the client configuration types and the rules to `nym-client-core`; `nym-topology` keeps only the gateway data, and the constant is gone.

**Files:**
- Create: `common/client-core/config-types/src/address_family.rs`
- Modify: `common/client-core/src/init/types.rs` (the list builder and its tests), `common/topology/src/node.rs` (remove the two-slot functions and their tests)

**Interfaces:**
- Consumes: `RoutingNode::ip_addresses`, `EntryDetails::hostname`, `EntryDetails::clients_ws_port`, `EntryDetails::clients_wss_port`, as today.
- Produces, as built in #7503 on `feature/nginx-mlkem-phase-2-rust`: the enum `AddressFamily` in `nym-client-core-config-types` with `Ipv4Only` (default), `Ipv4AndIpv6` and `Ipv6Only` (names `ipv4-only`, `ipv4-and-ipv6`, `ipv6-only`, from strum), and `AddressFamily::families()`, which gives the IP families in dial order (IPv6 first for `Ipv4AndIpv6`). In `nym-client-core` (`init/types.rs`): the struct `ListenerOptions { address_family, no_hostname, plain_ws }` with `Default` (IPv4 only, hostname entries, `ws://` entries), which every path takes as the one form of the listener rules (callers set `plain_ws` to `!force_tls`), `gateway_listeners(&RoutingNode, ListenerOptions)`, which returns the parsed list or the selection error, and `entry_listeners(&RoutingNode, ListenerOptions)`, which returns the ordered list of listener URLs. Phase 5 adds a client setting for the `ws://` entries, or changes the default of `force_tls`. `entry_listeners` replaces `ws_entry_address_with_fallback` and `wss_entry_address_with_fallback` for client listeners. The legacy helpers `ws_entry_address` and `ws_entry_address_no_tls` with `prefer_ipv6` stay for the nym-api monitor until phase 4.

Rules:

- `<IPv4>` is the first announced IPv4 address and `<IPv6>` the first announced IPv6 address. The function selects by family, not `ip_addresses.first()` as the two-slot version did.
- During the transition: `IPv4 only` gives `wss://<IPv4>`, `wss://<hostname>`, `ws://<IPv4>`, `ws://<hostname>`. `IPv4 and IPv6` gives `wss://[<IPv6>]`, `wss://<IPv4>`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<IPv4>`, `ws://<hostname>`. `IPv6 only` gives `wss://[<IPv6>]`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<hostname>`. Without `plain_ws` the `ws://` entries go.
- The hostname comes after the IP addresses in the `ws://` part too. The two-slot version put `ws://<hostname>` first.
- `wss://` entries use `wss_port` and `ws://` entries `ws_port`. Format with `SocketAddr::new(ip, port)`, so IPv6 has brackets.
- An entry is left out when the gateway does not announce it: no address of that family, no `wss_port` (no `wss://` entries), no hostname. `no_hostname` drops the hostname entries. `must_use_tls` drops the `ws://` entries.
- An empty list when the node has no `entry`.

- [ ] **Step 1: Write the failing tests** in `common/client-core/src/init/types.rs`. Built in #7503 under other names: `entry_listeners_follow_the_order_table` holds the rows of the order table, with `entry_listeners_for_nymvpn_mixnet_mode`, `entry_listeners_do_not_depend_on_the_announced_address_order`, `entry_listeners_use_the_first_announced_address_of_each_family`, `entry_listeners_without_a_wss_port_have_only_ws_entries`, `entry_listeners_of_a_hostless_gateway_have_only_ip_entries`, `entry_listeners_of_a_node_without_entry_details_are_empty` (in `common/client-core/src/init/types.rs`), and `address_family_parses_and_prints_the_serde_names` and `ipv4_and_ipv6_dials_ipv6_first` (in `address_family.rs`). The table below is the plan. A gateway helper with `ips: Vec<IpAddr>`, `hostname: Option<&str>`, `wss_port: Option<u16>`. Node A: ips `[1.2.3.4, 2001:db8::1]`, hostname `gateway.example`, wss 9001, ws 9000. Node B: ips `[1.2.3.4]`, no hostname, no wss.

| Test | Node | Arguments | Expected list |
|---|---|---|---|
| `ipv4_only_order_during_the_transition` | A | `Ipv4Only`, hostnames allowed, plain ws | `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, `ws://1.2.3.4:9000`, `ws://gateway.example:9000` |
| `ipv4_and_ipv6_order_during_the_transition` | A | `Ipv4AndIpv6`, plain ws | `wss://[2001:db8::1]:9001`, `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, `ws://[2001:db8::1]:9000`, `ws://1.2.3.4:9000`, `ws://gateway.example:9000` |
| `ipv6_only_order_during_the_transition` | A | `Ipv6Only`, plain ws | `wss://[2001:db8::1]:9001`, `wss://gateway.example:9001`, `ws://[2001:db8::1]:9000`, `ws://gateway.example:9000` |
| `no_plain_ws_after_phase_5` | A | each setting, no plain ws | the `wss://` entries of each row above |
| `no_hostname_drops_the_hostname_entries` | A | `Ipv4Only`, `no_hostname`, plain ws | `wss://1.2.3.4:9001`, `ws://1.2.3.4:9000` |
| `must_use_tls_drops_the_ws_entries` | A | `Ipv4Only`, `must_use_tls` | `wss://1.2.3.4:9001`, `wss://gateway.example:9001` |
| `one_address_family_only` | A with ips `[1.2.3.4]` | `Ipv4AndIpv6`, plain ws | `wss://1.2.3.4:9001`, `wss://gateway.example:9001`, `ws://1.2.3.4:9000`, `ws://gateway.example:9000` |
| `ipv6_only_without_ipv6_address` | A with ips `[1.2.3.4]` | `Ipv6Only`, `no_hostname` | empty |
| `no_wss_port_gives_only_ws_entries` | B | `Ipv4Only`, plain ws | `ws://1.2.3.4:9000` |
| `hostname_gateway_tries_the_ip_first` | A | `Ipv4Only`, plain ws | the first entry is `wss://1.2.3.4:9001`, the second `wss://gateway.example:9001` |

These replace the tests of the two-slot version (`hostless_gateway_with_wss_port_uses_wss_ip_with_ws_ip_fallback`, `hostname_gateway_with_wss_port_uses_wss_ip_with_wss_hostname_fallback`, `no_hostname_uses_wss_ip_with_ws_ip_fallback`, `wss_ip_follows_ipv6_preference_with_brackets`, `without_wss_port_or_hostname_uses_ws_ips`, `tls_only_uses_wss_ip_with_wss_hostname_fallback`, `tls_only_with_no_hostname_uses_only_wss_ip`, `tls_only_without_wss_port_has_no_listener`).

- [ ] **Step 2: Run them.** `cargo test -p nym-client-core -- init::types` and `cargo test -p nym-client-core-config-types`. Expected: compile errors.

- [ ] **Step 3: Implement** the enum and the function. Remove the two-slot functions once Task 11 has moved their callers.

- [ ] **Step 4: Run the tests.** Expected: PASS.

- [ ] **Step 5: fmt, clippy, tests, commit.**

```bash
cargo fmt -p nym-client-core -p nym-client-core-config-types -p nym-topology
cargo clippy -p nym-client-core -p nym-client-core-config-types -p nym-topology --all-targets -- -D warnings
cargo test -p nym-client-core -p nym-client-core-config-types -p nym-topology
git add common/client-core common/topology
git commit -m "client-core: build the ordered listener list from the address family setting"
```

### Task 10: `GatewayListeners` becomes an ordered list, with a connect loop, a timeout for each entry, the wasm path and storage

Changed on 2026-12-08. The first version of this task added a third slot, `tls_fallback`, with a store migration. The second version (2026-12-07, built in #7503) kept the two slots `primary` and `fallback` and only added `connection_falls_back_when_the_primary_refuses` (`common/client-libs/gateway-client/src/client/tests.rs`). This version replaces the two slots with a list of up to six entries. Changed on 2026-12-10: the first build of this version stored entries 3 to 6 in a new column `additional_listeners` with a migration, opened the store with `set_ignore_missing(true)` so that an older binary could read it, and had a 3 s limit with a shorter limit for IPv6 entries. The owner dropped downgrade support and chose one limit for all families; the column, the migration and the IPv6 limit are gone.

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/mod.rs` (`GatewayListeners` moves to a new `client/listeners.rs`; the wasm `establish_connection`)
- Modify: `common/client-libs/gateway-client/src/client/websockets.rs` (`connect_async_with_fallback` becomes `connect_to_listeners`), `client/config.rs` (the connect limits)
- Modify: `common/client-core/gateways-storage/src/types.rs` (the encoding of `fallback_listener`; no migration and no SQL change), `common/client-core/src/init/types.rs` (`InitResults`)
- Test: `common/client-libs/gateway-client/src/client/tests.rs`

**Interfaces (as built in #7503 on `feature/nginx-mlkem-phase-2-rust`):**
- `GatewayListeners` in `client/listeners.rs`: an ordered list of `Url`s; the builder of Task 9 gives at most six. `GatewayListeners::new` fails only on an empty list. `primary()` returns the first entry and `others()` the rest, for the two storage fields; `with_others(primary, others)` builds a list from them; `has_plain_ws()` tells whether the list has a `ws://` entry.
- A connect limit for each entry that covers the TCP connect, the TLS handshake and the WebSocket upgrade. A timeout is an error, so the client goes to the next entry. The limit is the same for every entry and every address family: `Connection::DEFAULT_LISTENER_CONNECT_TIMEOUT` is 2 s (`client/config.rs`), and the client configuration field `listener_connect_timeout` sets it. Registration and key refresh use the configured value too: `GatewaySetup` carries it to `register_with_gateway`, which gives it to `InitGatewayClient`. The wasm configuration has no such field and uses the default. Only a silent entry uses the whole limit; a refused connection or a rejected certificate fails at once. Worst cases during the transition: 12 s for 6 entries, 8 s for 4 entries, and 4 s for NymVPN mixnet mode with the default setting (2 entries), inside the 30 s `MIXNET_CLIENT_STARTUP_TIMEOUT` of `nym-registration-client/src/builder/config.rs`. The value is a starting value; measure it on the network.
- Storage: `gateway_listener` holds the first entry, and `fallback_listener` holds all other entries, separated by single spaces (a URL has no raw space). A row from an older client has one URL in `fallback_listener` and reads as a list of one, so no legacy branch is needed. The SQL text, the native migrations and the wasm store type do not change. A move back to an earlier client version is not supported: that version cannot parse a `fallback_listener` with more than one URL. A stored list without a `ws://` entry means that the client registered with TLS required. The connect list does not come from storage: Task 11 builds it from the topology at connect time. Key refresh also builds its list from the gateway's current entry (Task 11) and stores the list it dialled.

- [ ] **Step 1: Write the failing tests** in `tests.rs`. Keep `connection_falls_back_when_the_primary_refuses`. Built in #7503 as `a_certificate_rejection_moves_to_the_next_entry`, `an_entry_that_times_out_moves_to_the_next_entry` and `every_failed_entry_is_reported_when_none_connects`; the table below is the plan.

| Test | List | Assert |
|---|---|---|
| `connection_tries_each_entry_in_order` | closed port, closed port, fake gateway | `Ok`, the fake gateway saw one connection |
| `an_entry_that_accepts_no_connection_times_out` | a listener that never completes the handshake (accepts TCP, sends nothing), fake gateway | `Ok` within the entry timeout plus a margin |
| `certificate_failure_on_the_ip_moves_to_the_hostname` | `wss://127.0.0.1:<self-signed>`, fake gateway | `Ok`: a TLS failure moves to the next entry during the transition |
| `certificate_failure_moves_to_ws_for_a_no_hostname_client` | `wss://127.0.0.1:<self-signed>`, `ws://` fake gateway | `Ok` |
| `every_entry_fails` | two closed ports | `Err` with the last error |

In `gateways-storage` (built in `fs_backend/mod.rs` as `six_listeners_round_trip_through_sqlite` and `a_row_with_one_fallback_url_loads_as_a_list_of_two`, and in `types.rs` as `six_listeners_round_trip_as_the_first_and_the_others`, `a_single_listener_leaves_the_fallback_empty`, `a_row_from_an_older_client_reads_as_a_list_of_two` and `a_malformed_fallback_listener_is_rejected`): a list of six round-trips with the first entry in `gateway_listener` and the others in `fallback_listener`, and an old row reads as a list of two.

- [ ] **Step 2: Run them.** `cargo test -p nym-gateway-client -- connection certificate entry` and `cargo test -p nym-client-core-gateways-storage`. Expected: compile errors.

- [ ] **Step 3: Implement** the list type, the loop in `connect_to_listeners` (any error moves to the next entry), the timeout for each entry, the wasm connect over the same list (it waits for the open or the error event of each entry, with a time limit, and on an HTTPS page it has no `ws://` entries), and the encoding of `fallback_listener`.

- [ ] **Step 4: Check the wasm client by hand** against a gateway with a hostname certificate only: it connects to `wss://<hostname>` after the failed `wss://<ip>` entry.

- [ ] **Step 5: fmt, clippy, tests, commit.**

```bash
cargo fmt -p nym-gateway-client -p nym-client-core-gateways-storage
cargo clippy -p nym-gateway-client -p nym-client-core-gateways-storage --all-targets -- -D warnings
cargo test -p nym-gateway-client -p nym-client-core-gateways-storage
git add common/client-libs/gateway-client common/client-core/gateways-storage common/wasm
git commit -m "gateway-client: an ordered listener list with a connect timeout for each entry"
```

### Task 11: The `address family` setting, and clients and monitors use the list

Changed on 2026-12-08: the first version of this task fetched nodes through the v4 methods of Task 8 and added `NymTopology::add_skimmed_nodes_v3`. Both are removed. The second version used the two slots. Clients fetch nodes as today.

**Files:**
- Modify: `common/client-core/src/init/types.rs` (`from_topology_node`, which held the constant `prefer_ipv6 = false`), its callers `common/client-core/src/init/mod.rs:79`, `:87`, `:95`, `:241`, and `common/client-core/src/init/helpers.rs` (`is_wss()`, `clients_address`)
- Modify: the client configuration types, the SDK builder, the native client arguments, the wasm client options, `nym-registration-client/src/builder/config.rs`
- Modify: `nym-api/src/network_monitor/monitor/sender.rs:64`, `nym-network-monitor-v3/nym-network-monitor-route-client/src/session.rs:63-74`, `:405` (they build `GatewayListeners`)

**Interfaces (as built in #7503 on `feature/nginx-mlkem-phase-2-rust`):**
- The `address family` setting (`AddressFamily`) with the default `IPv4 only`, in each place listed above except the wasm client options: the wasm client uses `AddressFamily::default()`, and the option comes in a later change. NymVPN keeps `no_hostname(true)` (`nym-registration-client/src/builder/config.rs`, field `address_family` of `MixnetClientConfig`).
- `from_topology_node` takes a `ListenerOptions` in place of `prefer_ipv6` and builds `GatewayListeners` from the Task 9 list. It rejects a gateway whose list is empty (`UnsupportedWssProtocol` with `must_use_tls`). Gateway selection (`uniformly_random_gateway`, `choose_gateway_by_latency`, `filter_by_listeners`) takes the same `ListenerOptions` and no separate `must_use_tls`.
- At start, the client builds its connect list from the gateway's current topology entry with the current settings: `connect_listeners(stored, topology_node, force_tls, no_hostname, address_family)` in `init/types.rs`. The list therefore follows a changed address family setting and a changed gateway address. A stored list without a `ws://` entry keeps TLS required. The refresh of expired published data follows the same rule: it stores the gateway's current entry under the current settings, with no `ws://` entry when the stored list has none. The SDK and the wasm client pass `force_tls` and `no_hostname` to the base client. When no listener fits, the start fails with `ClientCoreError::NoUsableListener`.
- Key refresh reads the gateway's current entry first (decided 2026-12-14). Key refresh runs before the client has a topology, so the SDK and `cli_helpers/client_refresh_gateway_keys.rs` fetch the gateway list from nym-api and pass it in `GatewaySetup::RefreshKeys { available_gateways, options, .. }`. When the gateway is in the list, the client dials `connect_listeners(stored, node, options)`, so a client that registered under `IPv4 and IPv6` refreshes its keys over IPv4 on a network with IPv4 only, and a change to `IPv6 only` on a gateway without a hostname finds the IPv6 entry. When the list cannot be fetched or does not have the gateway, the client logs a warning and dials the stored list as stored, without its `ws://` entries when TLS is required and without its hostname entries when `no_hostname` is set; the address family setting does not apply to that fallback. After a successful registration the client stores the list it dialled. Cost: one gateway list request for each key refresh.
- The network monitor route sessions (`nym-network-monitor-route-client/src/session.rs`) build their list as a default client does: no forced TLS, hostnames allowed, `IPv4 only`. This is on purpose: a route session measures mixnet routes, and IPv6 entries would mix a gateway's IPv6 faults into the route figures. The agent's gateway tests dial each gateway over IPv4 and over IPv6, and phase 4 adds the TLS check on every announced address.
- `ConnectableGateway::is_wss` returns whether the gateway announces a WSS port, with or without a hostname. On `develop`, commit `508ca5bf9a` made `is_wss()` need a hostname (test `tls_filter_drops_a_gateway_without_a_hostname`); after the rebase that test changes.
- `clients_address` (`init/helpers.rs:71-73`) uses the `wss://` entry for the latency measurement when the gateway announces a WSS port.

- [ ] **Step 1: Write the failing tests** in `common/client-core/src/init/types.rs`: one for each row of the order table through `from_topology_node`, `must_use_tls_rejects_a_gateway_without_wss`, and `a_stored_list_follows_the_current_setting`. `must_use_tls_selects_wss_ip_with_wss_hostname_fallback` of the two-slot version becomes the `must_use_tls` row of the list. Built in #7503 as `the_default_selection_follows_the_transition_order`, `must_use_tls_leaves_out_the_ws_entries`, `must_use_tls_without_a_wss_port_is_unsupported`, `no_hostname_with_the_default_gives_the_nymvpn_pair`, `the_connect_list_comes_from_the_topology_and_the_current_setting`, `the_connect_list_follows_a_changed_gateway_address`, `a_stored_list_without_ws_keeps_tls_required`, `force_tls_leaves_out_the_ws_entries_of_the_topology`, `a_topology_entry_with_no_fitting_listener_gives_no_list`, `key_refresh_after_a_dual_stack_registration_dials_ipv4_on_an_ipv4_only_setting`, `stored_listeners_follow_a_changed_address_family`, `stored_listeners_are_reordered_for_ipv6_first`, `stored_ws_entries_go_when_plain_ws_is_not_permitted` and `stored_listeners_of_another_family_leave_nothing`.

- [ ] **Step 2: Run them.** `cargo test -p nym-client-core -- init::types`. Expected: FAIL.

- [ ] **Step 3: Implement.** Update every caller that the compiler reports. Then `cargo check --workspace --all-targets`.

- [ ] **Step 4: Run the tests and the workspace check.** `cargo test -p nym-client-core && cargo check --workspace --all-targets`. Expected: PASS, no error.

- [ ] **Step 5: End-to-end check against the Task 5 gateway.** `nym-client init --id pq-ip --gateway <identity-of-the-hostless-gateway>` then `nym-client run --id pq-ip`. Expected: the log line `Attempting to establish connection to gateway at: wss://<ip>:9001`, and the client connects. Repeat with `IPv6 only`: expected `wss://[<ipv6>]:9001`. Repeat against a hostname gateway with an IP certificate: expected `wss://<ip>:9001`. Repeat against a hostname gateway that announces `wss_port` and has no IP certificate: expected one failed TLS handshake on `wss://<ip>:9001`, then a connection to `wss://<hostname>:9001`.

- [ ] **Step 6: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-client-core -p nym-topology
cargo clippy -p nym-client-core -p nym-topology -p nym-sdk -p nym-network-monitor-route-client --all-targets -- -D warnings
cargo test -p nym-client-core -p nym-topology
git add common sdk nym-api nym-network-monitor-v3 nym-registration-client
git commit -m "clients: the address family setting and the ordered listener list"
```

### Task 12: nym-node-status-api, docs and `scripts/nym-node-setup`

**Files:**
- Modify: `common/network-defaults/src/constants.rs` (next to `DEFAULT_NYM_NODE_HTTP_PORT`), `nym-node-status-api/nym-node-status-api/src/db/models.rs:511-541`, `nym-node-status-api/nym-node-status-api/src/db/tests.rs:497-518`
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`, `scripts/nym-node-setup/nym-node-install.sh:265-310`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx`, `documentation/docs/content/operators/orchestration/ansible.mdx`

**Interfaces:**
- Consumes: the lego commands recorded in Task 3, and `install_lego` (Task 4).

- [ ] **Step 1: Write the failing test** in `db/tests.rs`, `test_scraper_node_info_contact_addresses_https_ports_and_ipv6`: hosts `["1.1.1.1", "2001:db8::1"]`, no custom port. Assert the list contains `https://1.1.1.1:8443`, `https://1.1.1.1`, `http://[2001:db8::1]:8080` and `https://[2001:db8::1]:8443`, and that `https://1.1.1.1:8443` comes before `https://1.1.1.1`. The first build of #7503 had this test with the old order (443 first); #7503 changes its order assertion (decided 2026-12-08).

- [ ] **Step 2: Run it.** `cargo test -p nym-node-status-api test_scraper_node_info_contact_addresses_https`. Expected: FAIL.

- [ ] **Step 3: Implement** in `contact_addresses`: wrap a host that parses as `Ipv6Addr` in brackets, and add `https://{host}:{DEFAULT_NYM_NODE_HTTPS_PROXY_PORT}` directly before `https://{host}`. Add `pub const DEFAULT_NYM_NODE_HTTPS_PROXY_PORT: u16 = 8443;` next to `DEFAULT_NYM_NODE_HTTP_PORT` in `common/network-defaults/src/constants.rs`; the name does not say WireGuard, because every node serves its HTTPS site on 8443. No node announces its HTTPS port, so the scraper always tries 8443 first and keeps 443 for nodes that have not moved yet. The first build of #7503 had the literal `8443` after `https://{host}` and a comment about WireGuard gateways; #7503 replaces both.

- [ ] **Step 4: Run the test, then fmt, clippy, tests**

```bash
cargo fmt -p nym-node-status-api
cargo clippy -p nym-node-status-api --all-targets -- -D warnings
cargo test -p nym-node-status-api
```

- [ ] **Step 5: Scripts.** `setup-nginx-proxy-wss.sh` no longer requires `HOSTNAME`. It follows the role's path on every node: `install_lego` (Task 4), the port 80 vhost with `/var/www/nym-ip`, the lego command of Task 3 under `flock /run/lock/lego.lock` with the IPv4-only retry, and the lego renewal units of Task 3. The coverage check counts the `public_ips` of the nym-node config as well as `PUBLIC_IP` and `PUBLIC_IPV6`. When the certificate exists and does not cover every announced address, the script writes the covered addresses back with `--public-ips` when the config has a WSS port, restarts `nym-node` when it is active and the running node announces other addresses, prints the error and exits non-zero; it does not announce `wss_port` in that run. On success it writes `--public-ips` with all addresses and `--announce-wss-port 9001`, and restarts a running `nym-node` only when the node API does not announce them yet. `nym-node-install.sh` keeps a `PUBLIC_IP` from `env.sh` and stops with an error when it finds no IPv4 address (built 2026-12-08). Only `setup-nginx-proxy-wss.sh` announces WSS: remove the `IP_CERT` and `WSS_FLAGS` block and the two `"${WSS_FLAGS[@]}"` lines from `nym-node-install.sh` (decided 2026-12-08; #7502 removes them on `feature/nginx-mlkem-phase-2-ops`). Check: `bash -n` and `shellcheck` on both files, then a run on a fresh Ubuntu 24.04 host and on a fresh Debian 13 host, each followed by `tests/acceptance/phase2.sh`.

- [ ] **Step 6: Docs.** `proxy-configuration.mdx`: a how-to section "Get a certificate without a domain name", with the heading anchor `[#get-a-certificate-without-a-domain-name]` (Tasks 13 and 14 link to it), with the requirements (port 80 reachable on every address in the certificate; outgoing HTTPS to github.com for the lego download), where the lego binary comes from and how it is verified, the manual commands, the renewal timer, the check that the certificate covers every announced address, and `--announce-wss-port`. `ansible.mdx`: the variables `public_ipv6`, `lego_version` and `lego_sha256`, and the table "Gateway OS" from the design's "Upgrade paths" section. Both pages keep `diataxis: how-to` and hold commands only: the reasons live in the explanation page of Task 14, and each new section links to it (`/operators/nodes/nym-node/configuration/ip-certificates`). Verify with the commands of Task 14, step 5.

- [ ] **Step 7: Commit**

```bash
git add nym-node-status-api scripts/nym-node-setup documentation/docs
git commit -m "Status API, setup scripts and docs: IP certificates, https on 8443 first"
```

### Task 13: Manual-setup scripts for hostless gateways, and the operator upgrade guide

Task 14 writes the explanation page that this guide links to. Do Task 14 before step 4 of this task, so that no commit holds a link without a target. The task keeps its number because the README table "Operator upgrade guides" names it.

**Files:**
- Modify: `scripts/nym-node-setup/nym-node-cli.py:1105-1130` (`run_nginx_setup`), `:1234-1290` (arguments), `:845` (UFW list)
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh:127-165` (port 80 server block)
- Modify: `ansible/nym-node/roles/nginx/tasks/templates/nginx-site.conf.j2:10-13`
- Modify: `documentation/docs/content/operators/changelog.mdx` (three imports after `:24`, one new section above `:38`)
- Modify: `documentation/docs/components/operators/snippets/ports-nym-node.mdx:5` (the comment on the `80/tcp` line)
- Create: `documentation/docs/components/operators/snippets/ip-certificate-changelog.mdx`, `ip-certificate-upgrade-manual.mdx`, `ip-certificate-upgrade-ansible.mdx`

**Interfaces:**
- Consumes: Tasks 1 to 5 and 12, and the page of Task 14 (route `/operators/nodes/nym-node/configuration/ip-certificates`). Format: the bridges guide (`documentation/docs/content/operators/changelog.mdx:38-65`, `documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a `##` section with a `Callout`, a **Changes** list that links each changed script and doc, a `###` heading with a `Tabs` block of two `MyTab`s ("Manual steps", "Ansible") that render the two snippets, each snippet a `<Steps>` list with `#### Title [#anchor]` headings and a last step "Validate".
- Produces: `nym-node-cli.py install --public-ipv6 <ADDR>`; environment variable `PUBLIC_IPV6` for `setup-nginx-proxy-wss.sh` and `nym-node-install.sh`.
- Produces, in the docs: the three snippets above, each with the prefix `ip-certificate-` so that no name collides with the snippets of the other phases; the changelog section `## IP Address Certificates: WSS Without a Domain Name [#ip-address-certificates]` with the sub-heading `### Steps to Get an IP Certificate [#steps-to-get-an-ip-certificate]`. Every anchor inside the two step snippets starts with `ip-certificate-manual-` or `ip-certificate-ansible-`.
- Placeholders in the operator copy, in the spelling the docs already use (`documentation/docs/lib/archetypes/placeholders.json`): `<EMAIL>`, `<MODE>`, `<HOSTNAME>`. This guide adds `<IP>` (the node's public IPv4 address), `<IPV6>` (its public IPv6 address) and `<HOST>` (the inventory name). The HTTPS port is `8443` on every node, so the guide writes it as a number. Each stays inside a code span or a code fence, because MDX reads a bare `<NAME>` as a component.

From phase 1 (decided 2026-12-08) the port 80 server block redirects to `https://$host:8443` on every node. The http-01 challenge works only because `location ^~ /.well-known/acme-challenge/` comes with a `^~` prefix match that wins over `location /`. Both files have it today. The IP path must keep it, and a hand-made config that followed the bridges guide (`location / { proxy_pass http://127.0.0.1:8080; }` alone) does not have it.

- [ ] **Step 1: Pin the challenge location.** On the Task 2 host, and on a host set up with the script: `echo ok > /var/www/nym-ip/.well-known/acme-challenge/probe` then, from another machine, `curl -s http://<IP>/.well-known/acme-challenge/probe` and `curl -s -o /dev/null -w '%{http_code}' http://<IP>/.well-known/acme-challenge/missing`.
Expected: `ok` and `404` from nginx, not a redirect and not a response from nym-node. If either differs, move the `location ^~ /.well-known/acme-challenge/` block above every other `location` and keep the `^~`. Add a comment in both files: `must stay a ^~ match ahead of the proxy below: http-01 for hostname and IP certificates`. Add both `curl` checks to `tests/acceptance/phase2.sh`.

- [ ] **Step 2: `nym-node-cli.py`.** `run_nginx_setup` no longer returns early without a hostname: it runs `setup-nginx-proxy-wss.sh`, which takes the IP path of Task 12, step 5. It still needs an email. Add `--public-ipv6` (exported as `PUBLIC_IPV6` and saved to `env.sh`). The UFW list already has `80/tcp` and `9001/tcp`; no new port. Check: `python3 -m py_compile scripts/nym-node-setup/nym-node-cli.py`, then `nym-node-cli.py install` on a fresh Ubuntu 24.04 host with no `--hostname`, followed by `tests/acceptance/phase2.sh`.

- [ ] **Step 3: `quic_bridge_deployment.sh`.** Changed on 2026-12-08: nginx never listens on `443` (phase 1), so there is no `nginx_wants_443` case to extend. The `HTTPS_PORT=443` path of the script ("hand 443 back to nginx") goes in phase 1. Check on a WireGuard gateway with an IP certificate: `ss -ltnpH 'sport = :443'` shows the bridge, and `ss -ltnpH 'sport = :8443'` shows `nginx`. `network-tunnel-manager.sh` needs no change: `NETWORK_FIREWALL_TCP_PORTS` (`:564`) already has `80`, `443`, `8443` and `9001`.

- [ ] **Step 4: Write `ip-certificate-changelog.mdx`,** the changelog entry. It imports `Callout` from `nextra/components` and holds a `Callout` and a **Changes** list, in the shape of `changelog.mdx:40-53`.

The `Callout` has three paragraphs. Use this copy, and change a statement only where the built behaviour differs:

```mdx
<Callout>
**A gateway without a domain name can now have a trusted certificate.** Let's Encrypt issues certificates for IP addresses. The setup script and Ansible request one for the public addresses of every gateway. Your gateway then serves `wss://<IP>:9001` and HTTPS on `8443`. A gateway that has a hostname keeps its hostname certificate and also gets an IP certificate.

**Open `tcp/80` in the firewall or security group of your provider, for IPv4 and for IPv6.** Let's Encrypt connects to port `80` on each address when it issues the certificate and at every renewal. The certificate is valid for about six days and renews on its own.

**Please follow the [steps below](#steps-to-get-an-ip-certificate).** Read [IP address certificates](/operators/nodes/nym-node/configuration/ip-certificates) first. That page explains what changes on your server and what comes next.
</Callout>
```

The **Changes** list has one bullet for each line of this table, in this order. Link the scripts to `https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/<file>`, as the bridges guide does.

| Link text | Link target | Text after the colon |
|---|---|---|
| `setup-nginx-proxy-wss.sh` | the script on GitHub | runs without `HOSTNAME`, installs the pinned `lego` binary into `/usr/local/bin` after a checksum check, requests the IP certificate and sets up the renewal timer |
| `nym-node-install.sh` | the script on GitHub | no longer announces the WSS port; `setup-nginx-proxy-wss.sh` does |
| `nym-node-cli.py` | the script on GitHub | new `--public-ipv6`, nginx setup without `--hostname` |
| Ansible | `/operators/orchestration/ansible` | the `nginx` role runs on every gateway and on a mixnode with `nginx_enabled=true`; new `public_ipv6`, `lego_version` and `lego_sha256` |
| Clients | no link | from a later client release that the changelog names, connect to `wss://<IP>:9001` first, then to `wss://<HOSTNAME>:9001`. Clients older than develop commit `508ca5bf9a` that set `must_use_tls` stop with `UnsupportedWssProtocol` on a gateway without a hostname that announces a WSS port; the changelog names the minimum client versions |
| Get a certificate without a domain name | `/operators/nodes/nym-node/configuration/proxy-configuration#get-a-certificate-without-a-domain-name` | the commands for a manual setup |
| IP address certificates | `/operators/nodes/nym-node/configuration/ip-certificates` | what changes on your server and what comes next. Read before you upgrade |
| Network Tunnel Manager and `quic_bridge_deployment.sh` | the scripts on GitHub | no change in this guide |

When the release that ships Task 11 has a number, the bullet names it; until then it says "a later client release that the changelog names" (decided 2026-12-08). The minimum client versions for `must_use_tls` are not known; the same wording applies. The proxy configuration link needs the anchor `get-a-certificate-without-a-domain-name` on the section of Task 12, step 6.

- [ ] **Step 5: Write `ip-certificate-upgrade-manual.mdx`.** First line under the import: `For every gateway, with or without a hostname. A gateway that has a hostname keeps its hostname certificate. Mixnodes need no change. Run everything as root, in this order.` Then a `<Steps>` list with these six steps. Each heading has the form `#### Title [#ip-certificate-manual-<slug>]`.

1. "Open port 80 at your provider" (`#ip-certificate-manual-open-port-80`): open `tcp/80` in the firewall or security group of the provider, for IPv4 and, if the node has a public IPv6 address, for IPv6. Let's Encrypt connects to it at issue and at every renewal. Then `curl -sI https://github.com | head -1` prints an HTTP status line: the host can reach the `lego` download.
2. "Run the nginx script without a hostname" (`#ip-certificate-manual-run-the-nginx-script`): the download line of `bridge-upgrade-manual.mdx:9`, then `EMAIL=<EMAIL> PUBLIC_IPV6=<IPV6> bash setup-nginx-proxy-wss.sh` (leave `PUBLIC_IPV6` out without IPv6). One bullet states what the script does: it installs the pinned `lego` release into `/usr/local/bin` after a SHA-256 check, requests the certificate and installs `lego-renew.timer`. One bullet: every node serves HTTPS on `8443`. One bullet: a checksum error stops the script before it installs `lego` or changes the `nginx` configuration (the built snippet, `ip-certificate-upgrade-manual.mdx:22` on `feature/nginx-mlkem-phase-2-ops`). One bullet: when the certificate does not cover every announced address, the script writes the covered addresses back to the node, fails and names the uncovered address.
3. "Set up nginx by hand?" (`#ip-certificate-manual-nginx-by-hand`): the port `80` server block needs `location ^~ /.well-known/acme-challenge/ { root /var/www/nym-ip; default_type "text/plain"; try_files $uri =404; }` ahead of `location / { proxy_pass http://127.0.0.1:8080; }`; then a link to the how-to section of Task 12, step 6 for the `lego` install and certificate commands, and `ssl_certificate` paths that point at the new files.
4. "Announce the WSS port" (`#ip-certificate-manual-announce`): only for nginx set up by hand, because the script announces it: `nym-node run --mode <MODE> -w --init-only --announce-wss-port 9001`, then `systemctl restart nym-node`. One bullet: announce the WSS port only when the certificate covers every address that the node announces (step 6 shows both lists). Clients connect to `wss://` on an announced address, and the network monitor penalises an address that does not serve a valid IP address certificate.
5. "Open the ports on the host" (`#ip-certificate-manual-open-the-ports`): `./network-tunnel-manager.sh configure_network_firewall` (it already opens `80`, `8443` and `9001`), and open `tcp/9001` and `tcp/8443` at the provider next to `tcp/80`. Keep `tcp/9000` open: older clients without `must_use_tls` reach a gateway without a hostname over `ws://` only.
6. "Validate" (`#ip-certificate-manual-validate`). On the node:

```sh
/usr/local/bin/lego --version
systemctl is-active lego-renew.timer
systemctl list-timers lego-renew.timer --no-pager
ss -lntup | grep nginx
openssl s_client -connect <IP>:9001 </dev/null 2>/dev/null | openssl x509 -noout -ext subjectAltName -enddate
openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
openssl s_client -connect <IP>:8443 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
curl -s http://127.0.0.1:8080/api/v1/gateway/client-interfaces/mixnet-websockets
curl -s http://127.0.0.1:8080/api/v1/host-information
```

From another machine, for port `80`:

```sh
curl -s -o /dev/null -w '%{http_code}\n' http://<IP>/.well-known/acme-challenge/missing
curl -g -s -o /dev/null -w '%{http_code}\n' 'http://[<IPV6>]/.well-known/acme-challenge/missing'
```

The snippet lists the expected output as bullets, one for each command, in this order:

| Command | Expected output in the snippet |
|---|---|
| `lego --version` | `lego version 5.9.0` followed by the platform |
| `systemctl is-active` | `active` |
| `systemctl list-timers` | one line for `lego-renew.timer`, with the next run at most seven hours ahead |
| `ss` | `nginx` on `tcp/80`, `8443` and `9001` |
| `openssl x509` | a line `IP Address:<IP>`, with `IP Address:<IPV6>` next to it when the certificate covers IPv6, and `notAfter=` with a date about six days ahead. Copy the real output of the Task 3 host into the snippet with the addresses replaced, because OpenSSL prints an IPv6 address in its long form |
| `openssl s_client -verify_ip`, both ports | `Verify return code: 0 (ok)` |
| `curl` on `8080`, `mixnet-websockets` | JSON with `"wss_port":9001` |
| `curl` on `8080`, `host-information` | JSON with `"ip_address":["<IP>","<IPV6>"]`. Every address in it must be in the Subject Alternative Name of the certificate |
| `curl` on port `80` | `404`: nginx answered. `000` means that port `80` is closed. Open it at the provider |

After the table's bullets, two more bullets: for IPv6 use `-connect [<IPV6>]:9001` and `-verify_ip <IPV6>` (the plain address); an announced address that is missing from the certificate has port `80` closed, so open it and run the script again, or stop announcing that address.

Run every command of this step on the Task 13, step 2 host before you write the expected output, and write what the host printed.

- [ ] **Step 6: Write `ip-certificate-upgrade-ansible.mdx`.** First line: `For every gateway, with or without a hostname. A gateway that has a hostname keeps its hostname certificate. Mixnodes without nginx_enabled=true need no change.` Then a `<Steps>` list, headings in the form `#### Title [#ip-certificate-ansible-<slug>]`:

1. "Update the playbooks" (`#ip-certificate-ansible-update-the-playbooks`): `git pull`, with the sentence of `bridge-upgrade-ansible.mdx:7`.
2. "Open port 80 at your provider" (`#ip-certificate-ansible-open-port-80`): the same text as step 1 of the manual tab, without the `curl` line. Also `tcp/9001` and `tcp/8443`.
3. "Set the variables" (`#ip-certificate-ansible-set-the-variables`): `email` must be set; `hostname` is optional; optional `public_ipv6=<IPV6>` for each host that has a public IPv6 address with port `80` reachable. There is no setting that keeps a host on `ws://` only.
4. "Run the node and nginx roles" (`#ip-certificate-ansible-run-the-roles`): from `ansible/nym-node/playbooks`, `ansible-playbook deploy.yml -l <HOST>`. Run without `-t nginx` the first time, so that the `nym` role passes `public_ipv6` to `nym-node`. One bullet: read the end of the play output. A line `The IP address certificate does not cover ...` names an announced address that the certificate does not cover. The role writes the covered addresses back to the node, the play fails for that host, and the run does not announce the WSS port (the message of Task 5, step 2).
5. "Validate" (`#ip-certificate-ansible-validate`). From the control machine:

```sh
ansible <HOST> -b -m shell -a "/usr/local/bin/lego --version; systemctl is-active lego-renew.timer; ss -lntup | grep nginx"
ansible <HOST> -m shell -a "curl -s http://127.0.0.1:8080/api/v1/gateway/client-interfaces/mixnet-websockets; curl -s http://127.0.0.1:8080/api/v1/host-information"
openssl s_client -connect <IP>:9001 </dev/null 2>/dev/null | openssl x509 -noout -ext subjectAltName -enddate
openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
openssl s_client -connect <IP>:8443 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
curl -s -o /dev/null -w '%{http_code}\n' http://<IP>/.well-known/acme-challenge/missing
```

Expected output: the same bullets as the manual tab. Run the commands against the Task 5 host first and write what they printed.

Closing paragraph after `</Steps>`, the sentence of the built snippet (`ip-certificate-upgrade-ansible.mdx` on `feature/nginx-mlkem-phase-2-ops`): a failed `lego` download or checksum check stops the play for that host before the `nginx` configuration changes, and the roles after `nginx` do not run on that host. Run the playbook again. The `base` and `nym` roles run before `nginx`, so the guide does not say that the node is unchanged.

- [ ] **Step 7: Wire the snippets into `changelog.mdx` and update the ports snippet.**

Add these three lines after the last snippet import (`import BridgeUpgradeAnsible ...` at `:24` today; after the phase 1 imports if they are there):

```mdx
import IpCertificateChangelog from 'components/operators/snippets/ip-certificate-changelog.mdx';
import IpCertificateUpgradeManual from 'components/operators/snippets/ip-certificate-upgrade-manual.mdx';
import IpCertificateUpgradeAnsible from 'components/operators/snippets/ip-certificate-upgrade-ansible.mdx';
```

Add this section directly after `<VarInfo />` (`:36`), above every other `##` section. The page is sorted newest first, so it goes above the bridges guide (`:38`) and above the phase 1 guide if that guide is already on the page:

```mdx
## IP Address Certificates: WSS Without a Domain Name [#ip-address-certificates]

<IpCertificateChangelog />

### Steps to Get an IP Certificate [#steps-to-get-an-ip-certificate]

<div>
  <Tabs items={[<>Manual steps</>, <>Ansible</>,]} defaultIndex="0">
    <MyTab>
<IpCertificateUpgradeManual />
    </MyTab>
    <MyTab>
<IpCertificateUpgradeAnsible />
    </MyTab>
  </Tabs>
</div>
```

`changelog.mdx` keeps `diataxis: reference`. In `ports-nym-node.mdx:5`, change the comment of the `ufw allow 80/tcp` line to `# HTTP - landing page and Let's Encrypt certificate checks` and keep the column of the `#`.

- [ ] **Step 8: Check the scripts and the docs**

```bash
bash -n scripts/nym-node-setup/setup-nginx-proxy-wss.sh scripts/nym-node-setup/quic_bridge_deployment.sh
shellcheck scripts/nym-node-setup/setup-nginx-proxy-wss.sh scripts/nym-node-setup/quic_bridge_deployment.sh
grep -c "import IpCertificate" documentation/docs/content/operators/changelog.mdx
grep -n "^## " documentation/docs/content/operators/changelog.mdx | head -1
grep -rn -e "SUPPLIED DURING BUILDING" -e "NYM_NODE_VERSION" -e "CLIENT_RELEASE" -e "lego renew" -e "--dynamic" documentation/docs/content/operators documentation/docs/components/operators/snippets
```

Expected: no output from `bash -n` and `shellcheck`; `3`; the line `## IP Address Certificates: WSS Without a Domain Name [#ip-address-certificates]`; and no line from the last `grep` once the release values are in. A line from the last `grep` before the release is a value that is still to be supplied, or lego 4 command text (`lego renew`, `--dynamic`) that the lego 5 command line replaces: list each one in the commit message. The pattern does not match the script variable `LEGO_VERSION`, which the Ansible page names on purpose. Then run the docs verification of Task 14, step 5. Expected: the results that step gives.

- [ ] **Step 9: Commit**

```bash
git add scripts/nym-node-setup ansible/nym-node documentation/docs
git commit -m "Manual setup without a hostname, and the IP certificate upgrade guide"
```

### Task 14: Explanation page "IP address certificates"

**Files:**
- Create: `documentation/docs/content/operators/nodes/nym-node/configuration/ip-certificates.mdx`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js`

**Interfaces:**
- Consumes: the built behaviour of Tasks 1 to 11, the lego record of Task 3, step 1, and the design (`docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`: "Phase 2", "Phase 4" items 5 to 9, "Phase 5", "Upgrade paths", "Decisions").
- Produces: the route `/operators/nodes/nym-node/configuration/ip-certificates`, a sidebar entry "IP Address Certificates" under "Configuration", and these anchors, which Task 13 and the how-to pages link to: `#why`, `#lego`, `#port-80`, `#ipv4-and-ipv6`, `#renewal`, `#announced-fields`, `#clients`, `#what-comes-next`.

This page is the Diataxis "explanation" for phase 2. It says why and what happens. It holds no procedure: commands live in the how-to section of Task 12, step 6 and in the upgrade guide of Task 13, and the page links to both. The model for tone and length is `documentation/docs/components/operators/snippets/bridge-port-443.mdx`, rendered at `configuration/index.mdx:284`. The page is a file of its own, not a section of `configuration/index.mdx`, because that file has `diataxis: how-to`.

Operator copy does not use the words "phase 2", "phase 4" or "phase 5". It says "this release" and "a later release".

- [ ] **Step 1: Add the page to the navigation.** `configuration/_meta.js` becomes:

```js
export default {
  "proxy-configuration": "WSS & Reverse Proxy",
  "ip-certificates": "IP Address Certificates"
}
```

`configuration/index.mdx` has `asIndexPage: true`, so the new page shows in the sidebar under "Nodes & Validators Guides", "Nym Node", "Configuration", below "WSS & Reverse Proxy". No other `_meta.js` changes.

- [ ] **Step 2: Write the frontmatter and the title.**

```mdx
---
title: "IP Address Certificates for Nym Gateways"
sidebarTitle: "IP Address Certificates"
description: "Why a Nym gateway without a domain name can have a trusted TLS certificate, how the certificate is issued and renewed, what the gateway announces, and what changes for clients."
schemaType: "TechArticle"
section: "Operators"
lastUpdated: "2026-12-07"
diataxis: explanation
---

import { Callout } from 'nextra/components';

# IP Address Certificates
```

The page was written on 2026-12-07 (decided 2026-12-08).

- [ ] **Step 3: Write the eight sections.** One `##` heading each, with the anchor of the table. Each section states every fact of its row. Before you write a row, check it against the source in the last column. If the built behaviour differs from the row, write the built behaviour and note the difference in the commit message.

| Heading and anchor | The section states | Check against |
|---|---|---|
| `## Why a gateway without a domain can have a certificate [#why]` | Let's Encrypt issues certificates for IP addresses. A gateway needs no domain name for a publicly trusted certificate. The certificate uses the Let's Encrypt `shortlived` profile: valid for 160 hours, about six days. It renews on its own. The key is ECDSA P-384. Every node gets an IP certificate. A gateway that has a hostname also keeps its hostname certificate from certbot. With the certificate, the gateway serves `wss://<IP>:9001` and HTTPS on `8443`. Every supported distro can do this: Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13 | Design, phase 2, items 2 and 5; Task 3, step 1 record |
| `## How lego is installed [#lego]` | The ACME client for IP certificates is `lego`. The setup script and Ansible download one pinned release from the official GitHub releases (https://github.com/go-acme/lego/releases), for `amd64` or `arm64`. They check the SHA-256 of the download against the pinned value, which comes from the checksums file that the release publishes. Only then do they install the binary as `/usr/local/bin/lego`. A checksum mismatch or another CPU architecture stops the run before anything is installed. The pinned version is `5.9.0`. nginx, OpenSSL and certbot stay distro packages. The host needs outgoing HTTPS to `github.com` for the download. Link to the Ansible page for `lego_version` and `lego_sha256` | Task 1; Task 4, step 3; `roles/nginx/defaults/main.yml` |
| `## What port 80 must allow [#port-80]` | Let's Encrypt proves control of each address with an http-01 challenge: it connects to `tcp/80` on every address in the certificate and reads a file under `/.well-known/acme-challenge/`. Port `80` must accept inbound connections from any source, at issue and at every renewal, so it stays open. The operator opens it in the provider's firewall or security group, for IPv4 and for IPv6. This is in a `Callout type="warning"`. nginx serves the challenge from `/var/www/nym-ip` on port `80`, and redirects every other request to HTTPS on `8443` once the certificate exists (before that, port `80` serves the landing page and the node API). If port `80` closes, renewal fails and the certificate expires within about six days | Design, phase 2, item 1; Task 2; Task 13, step 1 |
| `## IPv4 and IPv6 [#ipv4-and-ipv6]` | The tooling requests one certificate for the IPv4 address and, when `public_ipv6` or `PUBLIC_IPV6` is set, the IPv6 address. If that request fails, for example because port `80` is closed on IPv6, it requests a certificate for the IPv4 address only. The certificate then does not cover the IPv6 address. The tooling fails with an error that names the IPv6 address and does not announce the WSS port in that run. On a gateway with a WSS port from an earlier run, it also writes the covered addresses back to the node, and that WSS port stays. On a new gateway it does not write back: the node keeps announcing the IPv6 address, which clients reach over `ws://` only. The rule: a gateway that announces its WSS port must have a certificate that covers every address it announces; a certificate for only some of them is an error. Two ways to resolve an uncovered address: open port `80` on it and run the setup again, or stop announcing it. The network monitor penalises an announced address that does not serve a valid IP address certificate | Design, phase 2, items 3 and 6, and phase 4, items 9 and 10; Task 3, step 7; Task 5, step 2 |
| `## Renewal [#renewal]` | A systemd timer, `lego-renew.timer`, runs four times a day. Each run renews only when the certificate is due, then reloads nginx. Most runs place no order. A run that starts while the setup holds the lego lock ends without doing anything. No operator action is needed. Give the point at which renewal happens from the Task 3 record. Link to the Validate step of the upgrade guide for the commands that show the timer and the expiry date | Task 3, step 1 record and step 5 |
| `## What the gateway announces [#announced-fields]` | No new field. Once the certificate exists and covers every announced address, the tooling announces the WSS port with `--announce-wss-port 9001`. Clients use the IP addresses and the WSS port that the gateway already announces. A gateway with a hostname announces the WSS port too. No bond change. Monitors try HTTPS on `8443`, then on `443` | Task 5 |
| `## What clients do [#clients]` | A client from a later client release that the changelog names builds an ordered list for each gateway. With the default setting (IPv4 only) it tries `wss://<IP>:9001`, then `wss://<HOSTNAME>:9001` if the gateway has a hostname, then the same two over `ws://`. A client setting can put IPv6 first or use IPv6 only; an IPv6 address has brackets: `wss://[<IPV6>]:9001`. Any error moves the client to the next entry. A gateway with a hostname and no IP certificate costs the client one failed TLS handshake before the hostname. NymVPN uses the IP address only, so a gateway without a valid IP address certificate gets `ws://` from NymVPN until `ws://` is removed. The client validates the certificate against the IP address. Older clients without `must_use_tls` ignore the WSS port of a gateway without a hostname and connect over `ws://`, so port `9000` stays open for now. Older clients with `must_use_tls`, from before develop commit `508ca5bf9a`, stop with `UnsupportedWssProtocol` on such a gateway; the changelog names the minimum client versions | Design, phase 2, item 7 and "Client connection order across the phases"; Tasks 9 to 11 |
| `## What comes next [#what-comes-next]` | Two later changes. First, the network monitor checks the TLS configuration of each gateway, and the config score gains penalties. The main penalty is for an announced IP address without a valid IP address certificate, an address that does not answer, or no WSS port: a warning first, then 10% of the config score after 4 weeks, then 25% after 8 weeks. Smaller penalties apply for no ML-KEM key exchange (ML-KEM needs Ubuntu 26.04 or Debian 13) and for a certificate key below P-384. A gateway that still accepts `ws://` from the public internet will also get a penalty. These are starting values, and the changelog announces each step before it applies. An opt-in setting will bind `ws://` to localhost. Second, `ws://` is retired when 80% or more of entry gateways pass the IP address certificate check for 4 weeks in a row: clients stop using it, and a gateway without a WSS port can no longer be an entry gateway. The date is not set; the changelog announces it. End with the table "Gateway OS" from the design's "Upgrade paths" section, without the phase numbers | Design, phase 4, items 5 to 7, phase 5, and "Upgrade paths" |

Values decided on 2026-12-08: the page date `2026-12-07`, the lego pin `5.9.0`, and the penalty starting values. A client release that has no number yet is "a later client release that the changelog names". The dates of the penalty steps and of the `ws://` retirement are not set: the page says "not set; the changelog announces it". Do not write an estimate.

Close the page with a `## Next steps` list of three links: the how-to section "Get a certificate without a domain name" (`/operators/nodes/nym-node/configuration/proxy-configuration#get-a-certificate-without-a-domain-name`), the upgrade guide (`/operators/changelog#ip-address-certificates`) and the Ansible page (`/operators/orchestration/ansible`).

- [ ] **Step 4: Check the copy against the writing rules.**

```bash
PAGE=documentation/docs/content/operators/nodes/nym-node/configuration/ip-certificates.mdx
grep -n "phase [0-9]" "$PAGE"
grep -n " -- " "$PAGE"
grep -n $'\xe2\x80\x94' "$PAGE"
grep -c "^diataxis: explanation$" "$PAGE"
grep -c '^## .* \[#' "$PAGE"
```

Expected: no line from the first three (phase numbers, a spaced double hyphen, an em dash), `1`, and `8` (the eight sections; `## Next steps` has no anchor). Then read the page once more for the rules of the docs: British English, short active sentences, no marketing tone, one paragraph a line with no hard wrap.

- [ ] **Step 5: Verify the docs site.** These are the commands of the docs CI (`.github/workflows/ci-docs.yml`: "Verify doc versions", "Install project dependencies", "Build project") and the lint for how-to pages (`lint:runbooks` in `documentation/docs/package.json`). Node must be `^22.18` or `>=23.6`, pnpm `11.1.2`.

```bash
documentation/scripts/verify-doc-versions.sh
cd documentation/docs
pnpm i
pnpm run lint:runbooks > /tmp/runbooks-after.txt; echo "lint exit $?"
pnpm run build; echo "build exit $?"
find .next/server/app -path '*nym-node/configuration/ip-certificates*' | head -1
grep -rl "steps-to-get-an-ip-certificate" .next/server/app/operators | head -1
```

Expected:

- `verify-doc-versions.sh` exits 0.
- `pnpm run build` prints `build exit 0`, with no `Module not found` and no MDX compile error. A wrong snippet import path or a bare `<NAME>` outside a code span fails here.
- `find` prints one path: the build made the new page. `grep` prints one path: the changelog holds the new section (run this line after Task 13, step 7).
- `lint:runbooks` checks pages with `diataxis: how-to` or `tutorial`. The new page and the changelog are not of those types, so it reports no fault for them. Compare its result with the same command on the commit before Task 12: the exit code is the same, and `proxy-configuration.mdx` has no fault that it did not have before. Nobody has recorded that baseline. Record it first in a second worktree at that commit, and put both counts in the commit message.

Then start `pnpm dev`, open `http://localhost:3000/docs/operators/nodes/nym-node/configuration/ip-certificates` and `http://localhost:3000/docs/operators/changelog`, and check by eye: the sidebar entry, the eight sections, the "Manual steps" and "Ansible" tabs, and that each link of the Changes list opens its target. If the dev server uses another base path, take it from `basePath` in `documentation/docs/next.config.*`.

- [ ] **Step 6: Commit**

```bash
git add documentation/docs/content/operators/nodes/nym-node/configuration
git commit -m "Operator docs: explanation page for IP address certificates"
```

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| A hostless gateway on any supported distro: trusted certificate that covers every announced address, WSS on 9001, announces WSS | Task 3, step 6; Task 5, step 4 |
| A lego binary that fails its download or checksum check is not installed, and the run stops before the `nginx` configuration changes (Ansible: the `base` and `nym` roles have already run, the roles after `nginx` do not run; script: the `nginx` and `certbot` packages are already installed) | Task 1, step 7; Task 4, step 5 |
| Client connects over `wss://<ip>` for IPv4 and IPv6 with validation on | Task 11, step 5 |
| Client connects to a hostname gateway: `wss://<ip>` first, then `wss://<hostname>` | Task 9 test `hostname_gateway_tries_the_ip_first`, Task 10 test `certificate_failure_on_the_ip_moves_to_the_hostname`, Task 11, step 5 |
| For each `address family` setting, the client tries the entries of the order table in order and goes to the next entry after any error | Task 9 tests, Task 10 tests, Task 11 tests |
| IPv6 challenge fails: IPv4-only certificate, the covered address is written back, the run fails and names the IPv6 address, no WSS announced in that run | Task 3, step 7; Task 5, step 4 |
| Three renewal cycles, no rate limit | Task 3, step 8 |
| The docs state that port 80 must be reachable on every address in the certificate (phase 2, item 1) | Task 12, step 6; Task 13, steps 4 to 6; Task 14, step 3 |
| Each operator-facing change ships an upgrade guide with a callout, a Changes list, two tabs and a Validate step (Constraints) | Task 13, steps 4 to 8 |
