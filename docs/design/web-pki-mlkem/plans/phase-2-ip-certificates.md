# Phase 2: IP Address Certificates and `wss://<ip>` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A gateway without a hostname gets a Let's Encrypt IP certificate through a pinned lego release binary, on every supported distro, announces the addresses that certificate covers and its HTTPS port, and clients and monitors reach it over `wss://<ip>` and `https://<ip>:<port>`.

**Architecture:** The nginx role gains an IP path: install a pinned, checksum-verified lego binary from the official GitHub releases, serve a port 80 vhost for the IP addresses, request a `shortlived` P-384 certificate for IPv4 and IPv6 with an IPv4-only fallback, and renew it. nym-node announces `wss_covered_ips` and `https_port` in `mixnet_websockets`. nym-api carries them in a new `WebSocketsV3` struct and serves `wss_covered_ips` to clients on new `/v4` skimmed routes, because the existing skimmed types are frozen for bincode. Clients build an ordered list of `wss://` candidates (covered IP, then hostname) and keep `ws://` as the last fallback.

**Tech Stack:** Ansible, nginx, lego (pinned upstream release, 4.35 or later), systemd timers, Rust (serde, axum, sqlx/SQLite, tokio-tungstenite, url).

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 2". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- ACME client for IP certificates: a pinned lego release binary from the official GitHub releases (https://github.com/go-acme/lego/releases), on every supported distro. Ansible and `setup-nginx-proxy-wss.sh` install it into `/usr/local/bin` only after its SHA-256 matches the pinned value, which comes from the release's published checksums file. The version and the checksums are variables. Hostname certificates stay on the distro certbot. nginx and OpenSSL stay distro packages.
- Certificate: Let's Encrypt profile `shortlived` (160 hours), P-384 key, http-01 challenge through a web root, IP addresses in the SAN.
- lego flags (unverified, see Task 3): `--key-type ec384`, `--dynamic`, ARI on, `--renew-hook`.
- Rate limits: 5 certificates per exact identifier set per 7 days, 50 new orders per IPv6 /64 per 7 days. No renewal job may request a certificate on every run.
- A node with a hostname keeps its hostname certificate and gets no IP certificate.
- Every gateway without a hostname can get an IP certificate. There is no ACME client detection and no skip path. A checksum mismatch or an unsupported CPU architecture fails the task before anything is installed.
- A client tries `wss://<ip>` only for an address in `wss_covered_ips` that is also in the node's announced addresses. IPv6 URLs use brackets: `wss://[2001:db8::1]:9001`.
- New serde fields have defaults, so old nodes, old nym-api instances and old config files still parse. `BasicEntryInformation`, `SkimmedNodeV1`, `SkimmedNodeV2`, `WebSocketsV1` and `WebSocketsV2` do not change.
- Monitors without an announced HTTPS port try 443, then 8443.
- Rust tasks end with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.
- Ansible paths are relative to `ansible/nym-node/`.
- Operator docs: every new page has a `diataxis:` frontmatter field. New snippet files for this phase have the prefix `ip-certificate-`. Operator copy is British English in short active sentences, with no marketing tone, no emojis, no em dashes and no hard-wrapped paragraphs. It names no person. It does not use the plan's phase numbers.
- A value that the design leaves open (a date, a penalty value, the lego pin, a release version) appears in the docs only after it is supplied. Until then the place holds the marker `SUPPLIED DURING BUILDING`. No task invents one.

## Review Focus

1. A gateway that has a hostname certificate and no covered IPs. Expected: no `wss://<ip>` attempt. Test in Task 9 (`hostname_gateway_has_no_ip_candidate`).
2. A covered IP that the node does not announce (stale flag after an address change). Expected: the client ignores it. Test in Task 9 (`covered_ip_outside_announced_set_is_ignored`).
3. A new client against a nym-api that has no `/v4` routes yet. Expected: it falls back to the v2 routes and connects as today. Test in Task 8 (`v4_error_falls_back_to_v2`).
4. An old nym-node binary that does not know `--announce-wss-covered-ips` (operator pins `nym_version`). Expected: the role does not pass the flag and the node starts. Pinned by Task 5, step 1.
5. A client database written before this release. Expected: the migration adds a nullable column and stored gateways still load. Test in Task 10 (`registration_without_tls_fallback_round_trips`).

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

- `nym-node/nym-node-requests/src/api/v1/gateway/models.rs`, `nym-node/src/config/gateway_tasks.rs`, `nym-node/src/config/template.rs`, `nym-node/src/cli/helpers.rs`, `nym-node/src/env.rs`, `nym-node/src/node/node_details.rs`, `nym-node/src/node/mod.rs`.
- `nym-api/nym-api-requests/src/models/described/v3.rs`, `nym-api/nym-api-requests/src/nym_nodes.rs`, `nym-api/src/unstable_routes/v4/` (new), `nym-api/src/support/http/router.rs`, `nym-api/src/node_describe_cache/mod.rs`.
- `common/client-libs/validator-client/src/nym_api/mod.rs` and `routes.rs`.
- `common/topology/src/node.rs`.
- `common/client-libs/gateway-client/src/client/mod.rs` and `websockets.rs`.
- `common/client-core/gateways-storage/` (migration, `types.rs`, `backend/fs_backend/manager.rs`), `common/client-core/src/init/types.rs` and `helpers.rs`, `common/client-core/src/client/topology_control/nym_api_provider.rs`.
- `nym-node-status-api/nym-node-status-api/src/db/models.rs`.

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
  - `ip_cert_enabled: true`.
  - `lego_version`: the pinned release, without the `v`. It must be 4.35.0 or later, the first release with IP identifiers and ACME profiles. SUPPLIED DURING BUILDING: take the newest release on https://github.com/go-acme/lego/releases at build time.
  - `lego_sha256`: a map with keys `amd64` and `arm64`. Each value is the SHA-256 of that release's `linux` tarball, copied from the release's published checksums file. SUPPLIED DURING BUILDING with the version. Do not invent a value and do not compute it from a download alone.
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

Expected: the checksums file downloads, the `grep` prints two lines of the form `<64 hex characters>  lego_vV_linux_<arch>.tar.gz`, and the tarball exists. If a name differs, record the real names and use them in `lego_url_expr`. Put the two hex values in `lego_sha256` and `V` in `lego_version`.

- [ ] **Step 2: Write the failing test** `tests/lego_pin.yml` (localhost, `gather_facts: false`, loads the role defaults), one `assert` each: `lego_arch_expr` gives `amd64` for `ansible_architecture=x86_64`, `arm64` for `aarch64` and an empty string for `armv7l`; `lego_url_expr` for `amd64` equals the URL of step 1; `lego_version is version('4.35.0', '>=')`; both values of `lego_sha256` match `^[0-9a-f]{64}$`.

- [ ] **Step 3: Run it.** `ansible-playbook tests/lego_pin.yml`. Expected: FAIL, the variables are undefined.

- [ ] **Step 4: Add the defaults, then run the test.** Expected: all assertions pass.

- [ ] **Step 5: Write `lego.yml`:**

1. `set_fact: lego_arch`. `fail` when it is empty: `No lego release binary for {{ ansible_architecture }}. No IP certificate on this host. Set a hostname, or set ip_cert_enabled=false to keep ws:// only.`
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
- Modify: `playbooks/deploy.yml:21`, `roles/nym/tasks/config.yml:3-23`, `playbooks/inventory/all`

**Interfaces:**
- Consumes: `lego.yml` (Task 1); `certificate.yml`, `le_cert_after` (phase 1).
- Produces: facts `nginx_ip_mode` (bool), `nginx_site_name`, `nginx_server_name`, `nginx_web_root`, `nginx_cert_fullchain`, `nginx_cert_privkey`, `nginx_cert_present`, `ip_cert_addresses` (list: `public_ip`, then `public_ipv6` when set). Inventory variable `public_ipv6` (default `""`).

| Fact | Hostname mode | IP mode |
|---|---|---|
| `nginx_site_name` | `{{ hostname }}` | `nym-ip` |
| `nginx_server_name` | `{{ hostname }}` | `_` |
| `nginx_web_root` | `/var/www/{{ hostname }}` | `/var/www/nym-ip` |
| `nginx_cert_fullchain`, `nginx_cert_privkey` | `/etc/letsencrypt/live/{{ hostname }}/fullchain.pem`, `privkey.pem` | set by Task 3 |

- [ ] **Step 1: Change the play condition** in `deploy.yml:21` to: `(nginx_enabled | default(mode != 'mixnode') | bool) and ((hostname | default('') | length > 0) or (mode != 'mixnode' and (ip_cert_enabled | default(true) | bool)))`.

- [ ] **Step 2: Write the new `main.yml`:** (1) set the facts of the table from `hostname`; (2) in IP mode, `import_tasks: lego.yml`; (3) `include_tasks: site.yml`. Hostname mode does not install lego.

- [ ] **Step 3: Change `site.yml` and the three templates** to use the facts in place of `hostname` for the web root, the site file names, `server_name` and the certificate paths. In IP mode the three `listen` lines get `default_server`: rustls sends no SNI for an IP address, so nginx must serve this certificate by default. In IP mode `site.yml` runs `ip_certificate.yml` (Task 3) where it runs `certificate.yml` in hostname mode, and `nginx_cert_present` replaces `le_cert_after.stat.exists` in the `when` conditions of the HTTPS and WSS vhost tasks. The landing page deploys in both modes.

- [ ] **Step 4: Announce the IPv6 address.** In `roles/nym/tasks/config.yml`, `--public-ips` becomes `{{ public_ip }}{{ (',' ~ public_ipv6) if (public_ipv6 | default('') | length > 0) else '' }}`. Document `public_ipv6` in `playbooks/inventory/all` under the optional variables: the operator sets it when the host has a public IPv6 address with port 80 reachable.

- [ ] **Step 5: Verify on a hostname host that nothing changed**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local --tags nginx --check --diff --limit <hostname-host>`
Expected: no diff in `/etc/nginx/sites-available/*`.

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
- Consumes: `ip_cert_addresses`, `nginx_web_root`, `email`, `lego_bin`.
- Produces: `nginx_cert_fullchain`, `nginx_cert_privkey`, `nginx_cert_present`, `wss_covered_ips` (list of the IP SANs in the issued certificate, empty when there is none).

- [ ] **Step 1: Verify the lego flags.** Nobody has tested them. On a host set up by Tasks 1 and 2, port 80 reachable, nginx serving `/var/www/nym-ip`:

```bash
lego --version
lego run --help | grep -E -- '--profile'
lego --help | grep -E -- '--key-type|--http.webroot|--path'
lego renew --help | grep -E -i -- '--dynamic|--renew-hook|ari'
lego --path /var/lib/lego --server https://acme-staging-v02.api.letsencrypt.org/directory \
  --email <email> --accept-tos --key-type ec384 --http --http.webroot /var/www/nym-ip \
  --domains <ipv4> --domains <ipv6> run --profile shortlived
openssl x509 -in /var/lib/lego/certificates/<ipv4>.crt -noout -text | grep -E 'IP Address|NIST CURVE|Not After'
lego --path /var/lib/lego --server https://acme-staging-v02.api.letsencrypt.org/directory \
  --email <email> --key-type ec384 --http --http.webroot /var/www/nym-ip \
  --domains <ipv4> --domains <ipv6> renew --dynamic --renew-hook "systemctl reload nginx"
```

Expected: `lego version <lego_version>`; each `grep` prints the flag; the `run` ends with `Server responded with a certificate`; the certificate shows both `IP Address:` entries, `NIST CURVE: P-384`, and `Not After` about 160 hours ahead; the `renew` directly after issue prints that no renewal is due and exits 0. Record: the exact flag spellings, whether ARI is on by default or needs a flag, the certificate file names for a two-address order, and the remaining-lifetime point at which `--dynamic` renews. Use the recorded spellings in the steps below where they differ, and put the record in the commit message.

- [ ] **Step 2: Write the acceptance script** `tests/acceptance/phase2.sh IPV4 [IPV6] HTTPS_PORT`. For each address and for ports `HTTPS_PORT` and `9001`: `openssl s_client -connect ADDR:PORT -verify_return_error -verify_ip ADDR </dev/null` must print `Verify return code: 0 (ok)`, and the certificate must show `NIST CURVE: P-384`. Then `curl -s http://ADDR:8080/api/v1/gateway/client-interfaces/mixnet-websockets` must return JSON whose `wss_port` is `9001`, whose `wss_covered_ips` contains `ADDR`, and whose `https_port` equals `HTTPS_PORT` (these three pass after Task 5).

- [ ] **Step 3: Run it against the Task 2 host.** Expected: FAIL at the first `s_client` (connection refused on 9001).

- [ ] **Step 4: Write `ip_certificate.yml`:** include `ip_certificate_lego.yml`. Then read the SANs: `openssl x509 -in {{ nginx_cert_fullchain }} -noout -ext subjectAltName`, and set `wss_covered_ips` to every value after `IP Address:`. Set `nginx_cert_present` from a `stat` of `nginx_cert_fullchain`.

- [ ] **Step 5: Write `ip_certificate_lego.yml`:**

1. Use `{{ lego_bin }}` from Task 1 in every command below.
2. When no certificate file exists: run `lego ... run --profile shortlived` with one `--domains` per entry of `ip_cert_addresses`, production server, `--path /var/lib/lego`, `--key-type ec384`, `--http --http.webroot {{ nginx_web_root }}`. `failed_when: false`, register the result.
3. When step 2 failed and `ip_cert_addresses` has more than one entry: run the same command with the IPv4 address only. Register over `certbot_result` (the phase 1 `post_tasks` in `deploy.yml` then fail the play when this also failed).
4. Set `nginx_cert_fullchain` and `nginx_cert_privkey` to the `.crt` and `.key` files recorded in step 1.
5. Install `lego-renew.service` (oneshot; `ExecStart` is the `renew --dynamic --renew-hook "systemctl reload nginx"` command with the same `--domains` as the certificate that exists, taken from `wss_covered_ips`) and `lego-renew.timer` (`OnCalendar=*-*-* 00/6:00:00`, `RandomizedDelaySec=1h`, `Persistent=true`). Enable and start the timer. Four checks a day leave several retries inside the renewal window of a 160-hour certificate, and `--dynamic` makes all but one of them a no-op.

- [ ] **Step 6: Deploy and run the acceptance script** on one host of each supported release: Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13. Expected: the `s_client` and curve checks pass for IPv4 and IPv6 on both ports.

- [ ] **Step 7: SAN fallback.** On the host, drop inbound IPv6 on port 80 (`ip6tables -I INPUT -p tcp --dport 80 -j DROP`), delete `/var/lib/lego/certificates/*`, run the playbook, then `openssl x509 ... -ext subjectAltName`.
Expected: one `IP Address:` entry, the IPv4 address; `wss_covered_ips` in the play output has one entry. Remove the rule.

- [ ] **Step 8: Renewal.** Run `systemctl start lego-renew.service` three times in a row; expected: `journalctl -u lego-renew` shows no new order. Then leave the host for three renewal cycles (about 14 days with the point recorded in step 1). Expected: `journalctl -u lego-renew` shows three renewals and no `rateLimited` error, and after each one `openssl s_client` shows a later `Not After`.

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
- Produces in the script: `LEGO_VERSION`, `LEGO_SHA256_AMD64`, `LEGO_SHA256_ARM64` (defaults equal to the ansible defaults, each overridable from the environment), and a function `install_lego`.

This task takes the place of the earlier certbot 5.4 path, which no longer exists. Hostname certificates stay on the distro certbot in both ansible and the script.

- [ ] **Step 1: Write the failing check** `tests/lego_pin_matches.sh`: read `lego_version` and the two `lego_sha256` values from `roles/nginx/defaults/main.yml`, read the three defaults from the script, and exit non-zero with a message when a pair differs.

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

### Task 5: Announce WSS, the covered addresses and the HTTPS port

**Files:**
- Create: `roles/nym/tasks/announce_tls.yml`
- Modify: `roles/nym/tasks/config.yml:36`, `roles/nginx/tasks/site.yml` (last task)

**Interfaces:**
- Consumes: `wss_covered_ips`, `nginx_cert_present`, `nginx_https_port`, `wss_port`; the nym-node flags from Task 6.
- Produces: fact `nym_node_tls_announce` (bool): the installed binary knows the new flags.

- [ ] **Step 1: Detect flag support.** In `config.yml`, before "Initialize nym node": run `{{ nym_install_dir }}/nym-node run --help`, `changed_when: false`, and set `nym_node_tls_announce` to whether stdout contains `--announce-wss-covered-ips`.

- [ ] **Step 2: Hostname nodes announce the HTTPS port.** In `config.yml`, next to `--announce-wss-port` and under the same condition plus `nym_node_tls_announce`, add `--announce-https-port {{ nginx_https_port }}`.

- [ ] **Step 3: Write `announce_tls.yml`:** run `nym-node run --mode {{ mode }} -w --init-only --announce-wss-port {{ wss_port }}`, plus `--announce-wss-covered-ips {{ wss_covered_ips | join(',') }} --announce-https-port {{ nginx_https_port }}` when `nym_node_tls_announce`; then restart `nym-node`. The last task of `site.yml` is `include_role: name=nym tasks_from=announce_tls`, `when: nginx_ip_mode and nginx_cert_present and (wss_covered_ips | length > 0)`. An IP node therefore announces WSS only after the certificate exists. Add a `debug` task after it, `when` an entry of `ip_cert_addresses` is not in `wss_covered_ips`: `The WSS certificate does not cover {{ uncovered | join(', ') }}. Clients reach that address over ws:// only. Open tcp/80 on it and run again, or remove it from the announced addresses. ws_localhost_only is refused while it is uncovered.`

- [ ] **Step 4: Deploy and run** `tests/acceptance/phase2.sh` on the Task 3 hosts. Expected: all checks pass, including the three JSON checks. On the fallback host of Task 3, step 7: `wss_covered_ips` lists the IPv4 address only, and the play output shows the warning with the IPv6 address.

- [ ] **Step 5: Old binary.** Set `nym_version` to the last release before Task 6 on a test host and deploy. Expected: the play passes, the node runs, and the JSON has `wss_port: 9001` and no `wss_covered_ips`.

- [ ] **Step 6: Commit**

```bash
git add ansible/nym-node
git commit -m "ansible: announce the WSS port, covered IP addresses and HTTPS port"
```

---

## Part B: nym-node, nym-api, clients, monitors

### Task 6: nym-node announces `wss_covered_ips` and `https_port`

**Files:**
- Modify: `nym-node/nym-node-requests/src/api/v1/gateway/models.rs:41-48`
- Modify: `nym-node/src/config/gateway_tasks.rs:23-51`, `:234-244`; `nym-node/src/config/template.rs:262-264`
- Modify: `nym-node/src/cli/helpers.rs:447-538`, `nym-node/src/env.rs:66`
- Modify: `nym-node/src/node/node_details.rs:107-124`, `:441-446`, `:713`

**Interfaces:**
- Produces: the names in the README table "Self-described fields", rows 1 to 6.

- [ ] **Step 1: Write the failing tests.**

In `nym-node/nym-node-requests/src/api/v1/gateway/models.rs`:

```rust
#[test]
fn websockets_from_an_old_node_deserialises_with_defaults() {
    let ws: WebSockets = serde_json::from_str(r#"{"ws_port":9000,"wss_port":9001}"#).unwrap();
    assert!(ws.wss_covered_ips.is_empty());
    assert_eq!(ws.https_port, None);
}

#[test]
fn websockets_round_trips_the_new_fields() {
    let json = r#"{"ws_port":9000,"wss_port":9001,"wss_covered_ips":["1.2.3.4","2001:db8::1"],"https_port":8443}"#;
    let ws: WebSockets = serde_json::from_str(json).unwrap();
    assert_eq!(ws.wss_covered_ips.len(), 2);
    assert_eq!(ws.https_port, Some(8443));
}
```

In `nym-node/src/config/gateway_tasks.rs`: `gateway_tasks_section_without_the_new_fields_parses`, which serialises `GatewayTasksConfig::new("/tmp")` to TOML, removes the `announce_wss_covered_ips` and `announce_https_port` lines, parses the rest, and asserts an empty list and `None`. In `nym-node/src/cli/helpers.rs`: `entry_args_override_the_tls_announce_fields`, which sets `announce_wss_covered_ips: Some(vec!["1.2.3.4".parse().unwrap()])` and `announce_https_port: Some(8443)` on `EntryGatewayArgs` and asserts both on the section returned by `override_config_section`.

- [ ] **Step 2: Run them.** `cargo test -p nym-node-requests websockets_ && cargo test -p nym-node gateway_tasks_section_without entry_args_override`. Expected: compile errors, the fields do not exist.

- [ ] **Step 3: Implement.** Add the fields to `WebSockets` and remove its `Copy` derive (a `Vec` is not `Copy`); fix the call sites the compiler reports with `.clone()`. Add the two config fields with the serde attributes of the README table and set them in `GatewayTasksConfig::new` (empty, `None`). Add the two keys to the `[gateway_tasks]` block of `template.rs` (`announce_wss_covered_ips` as a TOML array, `announce_https_port` in the `0` means unset form of `announce_wss_port`). Add the two clap arguments (`value_delimiter = ','` for the list) with the env names of the README, and apply them in `override_config_section`. `ExternalPorts` gains `wss_covered_ips: Vec<IpAddr>` and `https_port: Option<u16>`, loses `Copy`, and `to_websockets_http_api_model` passes them on. No config version bump and no file under `old_configs/`: the serde defaults cover old files.

- [ ] **Step 4: Run the tests.** Same command. Expected: PASS.

- [ ] **Step 5: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-node -p nym-node-requests
cargo clippy -p nym-node -p nym-node-requests --all-targets -- -D warnings
cargo test -p nym-node -p nym-node-requests
git add nym-node
git commit -m "nym-node: announce the IP addresses the WSS certificate covers and the HTTPS port"
```

### Task 7: nym-api carries the fields and serves `SkimmedNodeV3` on `/v4`

**Files:**
- Modify: `nym-api/nym-api-requests/src/models/described/v3.rs:32`, `:52-58`, `:283` (the `From<NymNodeDataV3> for NymNodeDataV2`), `:440`
- Modify: `nym-api/nym-api-requests/src/nym_nodes.rs` (after `:246` and after `SkimmedNodeV2`)
- Create: `nym-api/src/unstable_routes/v4/mod.rs`, `v4/nym_nodes/mod.rs`, `v4/nym_nodes/skimmed.rs`
- Modify: `nym-api/src/unstable_routes/mod.rs`, `nym-api/src/support/http/router.rs:78-102`
- Modify: `nym-api/src/node_describe_cache/mod.rs:78-88`, `nym-gateway-probe/src/common/nodes.rs:300-303` if the compiler reports it

**Interfaces:**
- Consumes: `WebSockets` (Task 6).
- Produces:
  - `pub struct WebSocketsV3 { pub ws_port: u16, pub wss_port: Option<u16>, #[serde(default)] pub wss_covered_ips: Vec<IpAddr>, #[serde(default)] pub https_port: Option<u16> }` with `From<nym_node_requests::api::v1::gateway::models::WebSockets>` and `From<WebSocketsV3> for WebSocketsV2`.
  - `pub struct BasicEntryInformationV2 { pub hostname: Option<String>, pub ws_port: u16, pub wss_port: Option<u16>, pub wss_covered_ips: Vec<IpAddr> }`.
  - `pub struct SkimmedNodeV3`: the fields of `SkimmedNodeV1` with `entry: Option<BasicEntryInformationV2>`. It implements `NymNodeDescriptionConversion`. `impl From<SkimmedNodeV3> for SkimmedNodeV1` drops the covered IPs.
  - `NymNodeDescriptionV3::entry_information_v2(&self) -> BasicEntryInformationV2`.
  - Routes `GET /v4/unstable/nym-nodes/skimmed` and `GET /v4/unstable/nym-nodes/skimmed/entry-gateways`, same query parameters and response wrapper as v3 (`PaginatedCachedNodesResponseV2<SkimmedNodeV3>`).

`NymNodeDescriptionV3` is nym-api's internal cache type. No route serves it (the described routes serve V1 and V2), so its `mixnet_websockets` field can change type. Confirm with `git grep -n "NymNodeDescriptionV3\|NymNodeDataV3" -- '*.rs' | grep -v '^nym-api/'` before step 3; expected: no line. If a consumer outside nym-api exists, stop and report.

- [ ] **Step 1: Write the failing tests** in `nym-api/nym-api-requests/src/models/described/v3.rs`:

```rust
#[test]
fn v3_data_without_the_new_websocket_fields_deserialises() {
    let mut json = serde_json::to_value(mock_nym_node_description(1)).unwrap();
    let ws = json["description"]["mixnet_websockets"].as_object_mut().unwrap();
    ws.remove("wss_covered_ips");
    ws.remove("https_port");
    let node: NymNodeDescriptionV3 = serde_json::from_value(json).unwrap();
    assert!(node.description.mixnet_websockets.wss_covered_ips.is_empty());
}

#[test]
fn skimmed_v1_bincode_is_unchanged_by_covered_ips() {
    let mut node = mock_nym_node_description(1);
    let before = bincode::serialize(&node.to_skimmed_node(0, NodeRole::EntryGateway, Default::default())).unwrap();
    node.description.mixnet_websockets.wss_covered_ips = vec!["1.2.3.4".parse().unwrap()];
    let after = bincode::serialize(&node.to_skimmed_node(0, NodeRole::EntryGateway, Default::default())).unwrap();
    assert_eq!(before, after);
}

#[test]
fn skimmed_v3_carries_covered_ips() {
    let mut node = mock_nym_node_description(1);
    node.description.declared_role.entry = true;
    node.description.mixnet_websockets.wss_covered_ips = vec!["1.2.3.4".parse().unwrap()];
    let skimmed = SkimmedNodeV3::from_description(&node, 0, NodeRole::EntryGateway, Default::default()).unwrap();
    assert_eq!(skimmed.entry.unwrap().wss_covered_ips, vec!["1.2.3.4".parse::<IpAddr>().unwrap()]);
}
```

- [ ] **Step 2: Run them.** Add `bincode = { workspace = true }` to the `[dev-dependencies]` of `nym-api/nym-api-requests/Cargo.toml` if it is not there. `cargo test -p nym-api-requests described::v3`. Expected: compile errors.

- [ ] **Step 3: Implement the types and conversions** listed under Interfaces. `entry_information()` keeps returning `BasicEntryInformation`.

- [ ] **Step 4: Add the v4 routes.** `v4/nym_nodes/skimmed.rs` holds the two handlers. They call the v2 skimmed helpers' logic with `SkimmedNodeV3` as the output type: `build_nym_nodes_response` in `nym-api/src/unstable_routes/helpers.rs:29` is already generic over `NymNodeDescriptionConversion`. Unlike v3, a node without LP details stays in the list. `router.rs` nests `/v4` beside `/v3`. Add the utoipa paths with tag `Unstable Nym Nodes v4`.

- [ ] **Step 5: nym-api's own topology.** In `node_describe_cache/mod.rs`, `try_to_topology_node` for `NymNodeDescriptionV3` builds the `RoutingNode` from `SkimmedNodeV3` (conversion from Task 9), so nym-api's legacy network monitor (`nym-api/src/network_monitor/monitor/preparer.rs:496`) reaches covered gateways over `wss://<ip>`. This step compiles after Task 9; do it then if the tasks run in order.

- [ ] **Step 6: Route test.** Add to `nym-api/tests/public-api/` a test `test_get_v4_skimmed_entry_gateways` in the style of `status.rs:5`: `GET {base}/v4/unstable/nym-nodes/skimmed/entry-gateways` returns 200 and every element of `nodes.data` with a non-null `entry` has a `wss_covered_ips` array.

- [ ] **Step 7: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-api -p nym-api-requests
cargo clippy -p nym-api -p nym-api-requests -p nym-gateway-probe --all-targets -- -D warnings
cargo test -p nym-api-requests && cargo test -p nym-api
git add nym-api nym-gateway-probe
git commit -m "nym-api: carry WSS covered IPs and the HTTPS port, serve them on v4 skimmed routes"
```

### Task 8: validator-client methods for the v4 routes

**Files:**
- Modify: `common/client-libs/validator-client/src/nym_api/routes.rs:6`, `common/client-libs/validator-client/src/nym_api/mod.rs` (beside `get_basic_entry_assigned_nodes_v2` at `:586` and `get_basic_nodes_v3` at `:917`)

**Interfaces:**
- Consumes: `SkimmedNodeV3`, the v4 routes (Task 7).
- Produces, on the `NymApiClientExt` trait:
  - `const V4_API_VERSION: &str = "v4"`.
  - `async fn get_basic_nodes_v4(&self, page: Option<u32>, per_page: Option<u32>, use_bincode: bool) -> Result<PaginatedCachedNodesResponseV2<SkimmedNodeV3>, NymAPIError>`.
  - `async fn get_basic_entry_assigned_nodes_v4(&self, page: Option<u32>, per_page: Option<u32>, use_bincode: bool) -> Result<PaginatedCachedNodesResponseV2<SkimmedNodeV3>, NymAPIError>`.
  - `async fn get_all_basic_nodes_v4_or_v2(&self) -> Result<(Vec<SkimmedNodeV3>, NodesResponseMetadata), NymAPIError>` and `async fn get_all_basic_entry_assigned_nodes_v4_or_v2(&self) -> Result<(Vec<SkimmedNodeV3>, NodesResponseMetadata), NymAPIError>`: page through v4; when the first v4 page returns an error, log at debug and page through the v2 method, converting each node with `SkimmedNodeV3::from(SkimmedNodeV1)` (empty `wss_covered_ips`). Add that `From` impl in `nym-api-requests`.

- [ ] **Step 1: Write the failing test** `v4_error_falls_back_to_v2` in the validator-client test module, in a new test module of `nym_api/mod.rs`. The crate has no HTTP mock, so the test starts a `tokio::net::TcpListener` on `127.0.0.1:0` that answers 404 to any path starting `/v4/` and a one-node JSON page to `/v2/unstable/nym-nodes/skimmed/entry-gateways`: assert `get_all_basic_entry_assigned_nodes_v4_or_v2()` returns one node with an empty `wss_covered_ips`.

- [ ] **Step 2: Run it.** `cargo test -p nym-validator-client v4_error_falls_back_to_v2`. Expected: compile error.

- [ ] **Step 3: Implement the constant and the four methods.**

- [ ] **Step 4: Run the test.** Expected: PASS.

- [ ] **Step 5: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-validator-client -p nym-api-requests
cargo clippy -p nym-validator-client -p nym-api-requests --all-targets -- -D warnings
cargo test -p nym-validator-client
git add common/client-libs/validator-client nym-api/nym-api-requests
git commit -m "validator-client: v4 skimmed node queries with a fallback to v2"
```

### Task 9: Topology builds `wss://` candidates with covered IPs

**Files:**
- Modify: `common/topology/src/node.rs:23-30`, `:75-159`, `:179-210`, tests from `:212`
- Modify: `nym-node/src/node/mod.rs:578-583`

**Interfaces:**
- Consumes: `SkimmedNodeV3`.
- Produces:
  - `EntryDetails::wss_covered_ips: Vec<IpAddr>` (`#[serde(default)]`).
  - `impl TryFrom<&SkimmedNodeV3> for RoutingNode`. The existing `TryFrom<&SkimmedNodeV1>` sets an empty list.
  - `pub struct EntryListeners { pub primary: String, pub tls_fallback: Option<String>, pub fallback: Option<String> }`.
  - `pub fn wss_entry_addresses(&self, prefer_ipv6: bool) -> Vec<String>`.
  - `pub fn entry_listeners(&self, prefer_ipv6: bool, no_hostname: bool) -> Option<EntryListeners>`.
  - `ws_entry_address_tls()` returns the first element of `wss_entry_addresses(false)`. `ws_entry_address_with_fallback` is removed; its one caller moves to `entry_listeners` in Task 11.

Rules for `wss_entry_addresses`. With no `clients_wss_port`: empty. Otherwise, in order:

1. One covered address. The usable set is the entries of `ip_addresses` that are also in `wss_covered_ips`. Pick from it as `ws_entry_address_no_tls` picks: the first IPv6 entry when `prefer_ipv6` and one exists, otherwise the first entry. Format `wss://{SocketAddr::new(ip, wss_port)}`.
2. `wss://{hostname}:{wss_port}` when a hostname exists.

Rules for `entry_listeners`. Take `wss_entry_addresses`, without the hostname entry when `no_hostname`. If it is not empty: `primary` is its first element, `tls_fallback` its second, `fallback` the `ws://` address of the first IP in preference order. If it is empty: the two `ws://` addresses the removed `ws_entry_address_with_fallback` returned, as `primary` and `fallback`. `None` when the node has no `entry`.

- [ ] **Step 1: Write the failing tests** in `node.rs`. Extend the `gateway` helper with `ips: Vec<IpAddr>` and `covered: Vec<IpAddr>`:

| Test | Node | Call | Expected |
|---|---|---|---|
| `hostless_covered_gateway_uses_wss_ip` | ips `[1.2.3.4]`, covered `[1.2.3.4]`, wss 9001, no hostname | `entry_listeners(false, false)` | primary `wss://1.2.3.4:9001`, tls_fallback `None`, fallback `ws://1.2.3.4:9000` |
| `ipv6_candidate_has_brackets` | ips `[1.2.3.4, 2001:db8::1]`, covered both | `wss_entry_addresses(true)` | `["wss://[2001:db8::1]:9001"]` |
| `ipv4_is_used_without_ipv6_preference` | same | `wss_entry_addresses(false)` | `["wss://1.2.3.4:9001"]` |
| `hostname_gateway_has_no_ip_candidate` | hostname `gateway.example`, covered `[]` | `wss_entry_addresses(false)` | `["wss://gateway.example:9001"]` |
| `covered_ip_then_hostname` | hostname and covered `[1.2.3.4]` | `entry_listeners(false, false)` | primary `wss://1.2.3.4:9001`, tls_fallback `wss://gateway.example:9001`, fallback `ws://1.2.3.4:9000` |
| `covered_ip_outside_announced_set_is_ignored` | ips `[1.2.3.4]`, covered `[5.6.7.8]`, no hostname | `wss_entry_addresses(false)` | `[]` |
| `ipv4_only_certificate_ignores_ipv6_preference` | ips both, covered `[1.2.3.4]` | `wss_entry_addresses(true)` | `["wss://1.2.3.4:9001"]` |
| `no_wss_port_means_no_wss` | covered `[1.2.3.4]`, wss `None` | `entry_listeners(false, false)` | primary `ws://1.2.3.4:9000`, tls_fallback `None` |
| `no_hostname_flag_drops_the_hostname_candidate` | hostname and covered `[1.2.3.4]` | `entry_listeners(false, true)` | primary `wss://1.2.3.4:9001`, tls_fallback `None` |

Port the two existing `ws_entry_address_with_fallback_*` tests (`node.rs:238-260`) to `entry_listeners` with the same expected addresses.

- [ ] **Step 2: Run them.** `cargo test -p nym-topology node::tests`. Expected: compile errors.

- [ ] **Step 3: Implement** the field, the conversion and the functions. Set `wss_covered_ips` from `self.config.gateway_tasks.announce_wss_covered_ips` at `nym-node/src/node/mod.rs:578`.

- [ ] **Step 4: Run the tests.** Expected: PASS.

- [ ] **Step 5: fmt, clippy, tests, commit.** The workspace does not compile until Task 11 replaces the caller of the removed function, so commit Tasks 9 to 11 as one commit at the end of Task 11, or keep `ws_entry_address_with_fallback` as a deprecated wrapper over `entry_listeners` until then. Choose the wrapper: each task then builds on its own.

```bash
cargo fmt -p nym-topology -p nym-node
cargo clippy -p nym-topology -p nym-node --all-targets -- -D warnings
cargo test -p nym-topology
git add common/topology nym-node
git commit -m "topology: build wss candidates from covered IP addresses, with IPv6 brackets"
```

### Task 10: `GatewayListeners` gains `tls_fallback`, and the client tries the candidates in order

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/mod.rs:71-75`, `:200-212`; `common/client-libs/gateway-client/src/client/websockets.rs:133-166`; `common/client-libs/gateway-client/src/client/tests.rs:116`
- Create: `common/client-core/gateways-storage/fs_gateways_migrations/20261207120000_add_tls_fallback_listener.sql`
- Modify: `common/client-core/gateways-storage/src/types.rs:205-251`, `:410`; `common/client-core/gateways-storage/src/backend/fs_backend/manager.rs:163-199`; `common/client-core/gateways-storage/src/backend/fs_backend/mod.rs:224`
- Modify (struct literals): `common/client-core/src/init/types.rs:85`, `:425`; `nym-api/src/network_monitor/monitor/sender.rs:64`

**Interfaces:**
- Produces: `GatewayListeners { pub primary: Url, pub tls_fallback: Option<Url>, pub fallback: Option<Url> }`; `RawGatewayPublishedData::tls_fallback_listener: Option<String>`; column `remote_gateway_details.tls_fallback_listener TEXT` (nullable).
- `connect_async_with_fallback` tries `primary`, then `tls_fallback`, then `fallback`, and returns the first success or the last error. In this phase any error moves on to the next candidate, as today. Phase 5, Task 1 narrows that rule.

- [ ] **Step 1: Write the failing tests.**

`common/client-libs/gateway-client/src/client/tests.rs`: `connection_falls_through_to_the_third_candidate`. Bind two `TcpListener`s on `127.0.0.1:0` and drop them (closed ports) for `primary` and `tls_fallback` (as `ws://` URLs), start `spawn_fake_gateway` for `fallback`, call `establish_connection()`, assert `Ok`.

`common/client-core/gateways-storage/src/backend/fs_backend/mod.rs`: `tls_fallback_listener_round_trips` (store a registration with `tls_fallback: Some("wss://gateway.example:9001")`, load it, assert equality) and `registration_without_tls_fallback_round_trips` (`None` in, `None` out).

- [ ] **Step 2: Run them.** `cargo test -p nym-gateway-client connection_falls_through && cargo test -p nym-client-core-gateways-storage tls_fallback`. Expected: compile errors.

- [ ] **Step 3: Implement.** Migration: `ALTER TABLE remote_gateway_details ADD COLUMN tls_fallback_listener TEXT;` with the licence header of the neighbouring files. Add the column to the two SQL statements in `manager.rs` and to the row type. Regenerate the offline query data: `cd common/client-core/gateways-storage && cargo sqlx prepare` (the crate has a `.sqlx` directory; see its `build.rs` for the database URL it expects). Add the field to every struct literal the compiler reports.

- [ ] **Step 4: Run the tests.** Expected: PASS.

- [ ] **Step 5: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-gateway-client -p nym-client-core-gateways-storage -p nym-client-core -p nym-api
cargo clippy -p nym-gateway-client -p nym-client-core-gateways-storage -p nym-client-core -p nym-api --all-targets -- -D warnings
cargo test -p nym-gateway-client -p nym-client-core-gateways-storage
git add common/client-libs/gateway-client common/client-core nym-api
git commit -m "gateway-client: a second TLS listener, tried between the primary and the ws fallback"
```

### Task 11: Clients and monitors use the v4 nodes and the new listeners

**Files:**
- Modify: `common/client-core/src/init/types.rs:39-89`
- Modify: `common/client-core/src/init/helpers.rs:62-81`, `:88-128`, `:168-183`
- Modify: `common/client-core/src/client/topology_control/nym_api_provider.rs:86-127` and the other fetches in that file that return entry-capable nodes
- Modify: `common/topology/src/lib.rs:288-295`

**Interfaces:**
- Consumes: Tasks 8, 9, 10.
- Produces: `NymTopology::add_skimmed_nodes_v3(&mut self, nodes: &[SkimmedNodeV3])` and `with_skimmed_nodes_v3`. `ConnectableGateway::is_wss` returns whether `wss_entry_addresses(false)` is not empty.

- [ ] **Step 1: Write the failing tests** in `common/client-core/src/init/types.rs`:

```rust
#[test]
fn hostless_covered_gateway_selects_wss_ip_with_ws_fallback() {
    let node = routing_node(None, vec!["1.2.3.4"], vec!["1.2.3.4"], Some(9001));
    let SelectedGateway::Remote { gateway_listeners, .. } =
        SelectedGateway::from_topology_node(node, false, false).unwrap() else { panic!() };
    assert_eq!(gateway_listeners.primary.as_str(), "wss://1.2.3.4:9001/");
    assert_eq!(gateway_listeners.tls_fallback, None);
    assert_eq!(gateway_listeners.fallback.unwrap().as_str(), "ws://1.2.3.4:9000/");
}

#[test]
fn must_use_tls_keeps_both_tls_candidates_and_no_ws() {
    let node = routing_node(Some("gateway.example"), vec!["1.2.3.4"], vec!["1.2.3.4"], Some(9001));
    let SelectedGateway::Remote { gateway_listeners, .. } =
        SelectedGateway::from_topology_node(node, true, false).unwrap() else { panic!() };
    assert_eq!(gateway_listeners.primary.as_str(), "wss://1.2.3.4:9001/");
    assert_eq!(gateway_listeners.tls_fallback.unwrap().as_str(), "wss://gateway.example:9001/");
    assert_eq!(gateway_listeners.fallback, None);
}

#[test]
fn must_use_tls_rejects_a_gateway_without_wss() {
    let node = routing_node(None, vec!["1.2.3.4"], vec![], None);
    assert!(matches!(
        SelectedGateway::from_topology_node(node, true, false),
        Err(ClientCoreError::UnsupportedWssProtocol { .. })
    ));
}
```

`routing_node(hostname, ips, covered, wss_port)` is a test helper in the same module.

- [ ] **Step 2: Run them.** `cargo test -p nym-client-core init::types`. Expected: FAIL.

- [ ] **Step 3: Implement.** `from_topology_node` builds its three URLs from `entry_listeners(prefer_ipv6, no_hostname)` and sets `fallback` to `None` when `must_use_tls`. `gateways_for_init` and `NymApiTopologyProvider::try_get_extended_topology` fetch through the `_v4_or_v2` methods of Task 8 and convert with `TryFrom<&SkimmedNodeV3>`. Remove the deprecated wrapper from Task 9. The network-monitor-v3 route client (`nym-network-monitor-v3/nym-network-monitor-route-client/src/session.rs:63-75`) calls `from_topology_node` and needs no change.

- [ ] **Step 4: Run the tests and the workspace check.** `cargo test -p nym-client-core && cargo check --workspace --all-targets`. Expected: PASS, no error.

- [ ] **Step 5: End-to-end check against the Task 5 gateway.** With nym-api running Task 7: `nym-client init --id pq-ip --gateway <identity-of-the-hostless-gateway>` then `nym-client run --id pq-ip`. Expected: the log line `Attempting to establish connection to gateway at: wss://<ip>:9001`, and the client connects. Repeat with the IPv6 address preferred (a host with IPv6 only): expected `wss://[<ipv6>]:9001`. Repeat against a hostname gateway: expected `wss://<hostname>:9001` with no IP attempt in the log.

- [ ] **Step 6: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-client-core -p nym-topology
cargo clippy -p nym-client-core -p nym-topology -p nym-sdk -p nym-network-monitor-route-client --all-targets -- -D warnings
cargo test -p nym-client-core -p nym-topology
git add common sdk nym-network-monitor-v3
git commit -m "clients: connect over wss to a covered IP address first, then to the hostname"
```

### Task 12: nym-node-status-api, docs and `scripts/nym-node-setup`

**Files:**
- Modify: `nym-node-status-api/nym-node-status-api/src/db/models.rs:511-541`, `nym-node-status-api/nym-node-status-api/src/db/tests.rs:497-518`
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`, `scripts/nym-node-setup/nym-node-install.sh:265-310`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx`, `documentation/docs/content/operators/orchestration/ansible.mdx`

**Interfaces:**
- Consumes: the lego commands recorded in Task 3, and `install_lego` (Task 4).

- [ ] **Step 1: Write the failing test** in `db/tests.rs`, `test_scraper_node_info_contact_addresses_https_ports_and_ipv6`: hosts `["1.1.1.1", "2001:db8::1"]`, no custom port. Assert the list contains `https://1.1.1.1`, `https://1.1.1.1:8443`, `http://[2001:db8::1]:8080` and `https://[2001:db8::1]:8443`, and that `https://1.1.1.1` comes before `https://1.1.1.1:8443`.

- [ ] **Step 2: Run it.** `cargo test -p nym-node-status-api test_scraper_node_info_contact_addresses_https`. Expected: FAIL.

- [ ] **Step 3: Implement** in `contact_addresses`: wrap a host that parses as `Ipv6Addr` in brackets, and add `https://{host}:8443` directly after `https://{host}`. The scraper has no announced HTTPS port: it reads `NymNodeDescriptionV2` from nym-api, which is frozen. It therefore always uses the design's "443, then 8443" order.

- [ ] **Step 4: Run the test, then fmt, clippy, tests**

```bash
cargo fmt -p nym-node-status-api
cargo clippy -p nym-node-status-api --all-targets -- -D warnings
cargo test -p nym-node-status-api
```

- [ ] **Step 5: Scripts.** `setup-nginx-proxy-wss.sh` no longer requires `HOSTNAME` (`:31`). Without it, the script follows the role's IP path: `install_lego` (Task 4), the port 80 vhost with `/var/www/nym-ip`, the lego command recorded in Task 3 with the IPv4-only retry, and the lego timer units. `nym-node-install.sh` passes `--announce-wss-port 9001 --announce-wss-covered-ips <ips> --announce-https-port <port>` when the certificate exists and `nym-node run --help` lists the flags. Check: `bash -n` and `shellcheck` on both files, then a run on a fresh Ubuntu 24.04 host and on a fresh Debian 13 host, each followed by `tests/acceptance/phase2.sh`.

- [ ] **Step 6: Docs.** `proxy-configuration.mdx`: a how-to section "Get a certificate without a domain name", with the heading anchor `[#get-a-certificate-without-a-domain-name]` (Tasks 13 and 14 link to it), with the requirements (port 80 reachable on every address in the certificate; outgoing HTTPS to github.com for the lego download), where the lego binary comes from and how it is verified, the manual commands, the renewal timer, and the three `nym-node` flags. `ansible.mdx`: the variables `public_ipv6`, `ip_cert_enabled`, `lego_version` and `lego_sha256`, and the table "Gateway OS" from the design's "Upgrade paths" section. Both pages keep `diataxis: how-to` and hold commands only: the reasons live in the explanation page of Task 14, and each new section links to it (`/operators/nodes/nym-node/configuration/ip-certificates`). Verify with the commands of Task 14, step 5.

- [ ] **Step 7: Commit**

```bash
git add nym-node-status-api scripts/nym-node-setup documentation/docs
git commit -m "Status API, setup scripts and docs: IP certificates and https on 8443"
```

### Task 13: Manual-setup scripts for hostless gateways, and the operator upgrade guide

Task 14 writes the explanation page that this guide links to. Do Task 14 before step 4 of this task, so that no commit holds a link without a target. The task keeps its number because the README table "Operator upgrade guides" names it.

**Files:**
- Modify: `scripts/nym-node-setup/nym-node-cli.py:1105-1130` (`run_nginx_setup`), `:1234-1290` (arguments), `:845` (UFW list)
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh:127-165` (port 80 server block), `scripts/nym-node-setup/quic_bridge_deployment.sh:402-420` (`nginx_wants_443`)
- Modify: `ansible/nym-node/roles/nginx/tasks/templates/nginx-site.conf.j2:10-13`
- Modify: `documentation/docs/content/operators/changelog.mdx` (three imports after `:24`, one new section above `:38`)
- Modify: `documentation/docs/components/operators/snippets/ports-nym-node.mdx:5` (the comment on the `80/tcp` line)
- Create: `documentation/docs/components/operators/snippets/ip-certificate-changelog.mdx`, `ip-certificate-upgrade-manual.mdx`, `ip-certificate-upgrade-ansible.mdx`

**Interfaces:**
- Consumes: Tasks 1 to 6 and 12, and the page of Task 14 (route `/operators/nodes/nym-node/configuration/ip-certificates`). Format: the bridges guide (`documentation/docs/content/operators/changelog.mdx:38-65`, `documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a `##` section with a `Callout`, a **Changes** list that links each changed script and doc, a `###` heading with a `Tabs` block of two `MyTab`s ("Manual steps", "Ansible") that render the two snippets, each snippet a `<Steps>` list with `#### Title [#anchor]` headings and a last step "Validate".
- Produces: `nym-node-cli.py install --public-ipv6 <ADDR>`; environment variable `PUBLIC_IPV6` for `setup-nginx-proxy-wss.sh` and `nym-node-install.sh`.
- Produces, in the docs: the three snippets above, each with the prefix `ip-certificate-` so that no name collides with the snippets of the other phases; the changelog section `## IP Address Certificates: WSS Without a Domain Name [#ip-address-certificates]` with the sub-heading `### Steps to Get an IP Certificate [#steps-to-get-an-ip-certificate]`. Every anchor inside the two step snippets starts with `ip-certificate-manual-` or `ip-certificate-ansible-`.
- Placeholders in the operator copy, in the spelling the docs already use (`documentation/docs/lib/archetypes/placeholders.json`): `<EMAIL>`, `<MODE>`, `<HOSTNAME>`. This guide adds `<IP>` (the node's public IPv4 address), `<IPV6>` (its public IPv6 address), `<HTTPS_PORT>` (`8443` on a WireGuard gateway, `443` otherwise) and `<HOST>` (the inventory name). Each stays inside a code span or a code fence, because MDX reads a bare `<NAME>` as a component.

On WireGuard gateways the port 80 server block proxies the landing page to `127.0.0.1:8080` and does not redirect (`nginx-site.conf.j2:19-31`, `setup-nginx-proxy-wss.sh:149-160`). The http-01 challenge works only because `location ^~ /.well-known/acme-challenge/` comes with a `^~` prefix match that wins over `location /`. Both files have it today. The IP path must keep it, and a hand-made config that followed the bridges guide (`location / { proxy_pass http://127.0.0.1:8080; }` alone) does not have it.

- [ ] **Step 1: Pin the challenge location.** On the Task 2 host with `wireguard_enabled=true` (HTTPS on `8443`), and on a host set up with the script: `echo ok > /var/www/nym-ip/.well-known/acme-challenge/probe` then, from another machine, `curl -s http://<IP>/.well-known/acme-challenge/probe` and `curl -s -o /dev/null -w '%{http_code}' http://<IP>/.well-known/acme-challenge/missing`.
Expected: `ok` and `404` from nginx, not a response from nym-node. If either differs, move the `location ^~ /.well-known/acme-challenge/` block above every other `location` and keep the `^~`. Add a comment in both files: `must stay a ^~ match ahead of the proxy below: http-01 for hostname and IP certificates`. Add both `curl` checks to `tests/acceptance/phase2.sh`.

- [ ] **Step 2: `nym-node-cli.py`.** `run_nginx_setup` no longer returns early without a hostname: it runs `setup-nginx-proxy-wss.sh`, which takes the IP path of Task 12, step 5. It still needs an email. Add `--public-ipv6` (exported as `PUBLIC_IPV6` and saved to `env.sh`). The UFW list already has `80/tcp` and `9001/tcp`; no new port. Check: `python3 -m py_compile scripts/nym-node-setup/nym-node-cli.py`, then `nym-node-cli.py install` on a fresh Ubuntu 24.04 host with no `--hostname`, followed by `tests/acceptance/phase2.sh`.

- [ ] **Step 3: `quic_bridge_deployment.sh`.** `nginx_wants_443` reads the nginx config to decide who holds `443`. The IP vhost uses `listen 443 ssl default_server;`. On a hostless non-WireGuard-port setup (`HTTPS_PORT=443`) run `./quic_bridge_deployment.sh` and check `ss -ltnpH 'sport = :443'`.
Expected: `nginx` holds `443`. If the bridge took it, extend the pattern in `nginx_wants_443` to accept `default_server` after `ssl`. `network-tunnel-manager.sh` needs no change: `NETWORK_FIREWALL_TCP_PORTS` (`:564`) already has `80`, `443`, `8443` and `9001`.

- [ ] **Step 4: Write `ip-certificate-changelog.mdx`,** the changelog entry. It imports `Callout` from `nextra/components` and holds a `Callout` and a **Changes** list, in the shape of `changelog.mdx:40-53`.

The `Callout` has three paragraphs. Use this copy, and change a statement only where the built behaviour differs:

```mdx
<Callout>
**A gateway without a domain name can now have a trusted certificate.** Let's Encrypt issues certificates for IP addresses. The setup script and Ansible request one for the public addresses of your node. Your gateway then serves `wss://<IP>:9001` and HTTPS. A gateway that has a hostname keeps its hostname certificate and needs no change.

**Open `tcp/80` in the firewall or security group of your provider, for IPv4 and for IPv6.** Let's Encrypt connects to port `80` on each address when it issues the certificate and at every renewal. The certificate is valid for about six days and renews on its own.

**Please follow the [steps below](#steps-to-get-an-ip-certificate).** Read [IP address certificates](/operators/nodes/nym-node/configuration/ip-certificates) first. That page explains what changes on your server and what comes next.
</Callout>
```

The **Changes** list has one bullet for each line of this table, in this order. Link the scripts to `https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/<file>`, as the bridges guide does.

| Link text | Link target | Text after the colon |
|---|---|---|
| `setup-nginx-proxy-wss.sh` | the script on GitHub | runs without `HOSTNAME`, installs the pinned `lego` binary into `/usr/local/bin` after a checksum check, requests the IP certificate and sets up the renewal timer |
| `nym-node-install.sh` | the script on GitHub | passes `--announce-wss-port`, `--announce-wss-covered-ips` and `--announce-https-port` when the certificate exists |
| `nym-node-cli.py` | the script on GitHub | new `--public-ipv6`, nginx setup without `--hostname` |
| Ansible | `/operators/orchestration/ansible` | the `nginx` role runs without a hostname; new `public_ipv6`, `ip_cert_enabled`, `lego_version` and `lego_sha256` |
| `nym-node` | `/operators/nodes/nym-node` | from version `NYM_NODE_VERSION`, announces the addresses that the WSS certificate covers and the HTTPS port |
| Clients | no link | from release `CLIENT_RELEASE`, connect to `wss://<IP>:9001` first, then to `wss://<HOSTNAME>:9001` |
| Get a certificate without a domain name | `/operators/nodes/nym-node/configuration/proxy-configuration#get-a-certificate-without-a-domain-name` | the commands for a manual setup |
| IP address certificates | `/operators/nodes/nym-node/configuration/ip-certificates` | what changes on your server and what comes next. Read before you upgrade |
| Network Tunnel Manager and `quic_bridge_deployment.sh` | the scripts on GitHub | no change. If step 3 changed `nginx_wants_443`, replace this bullet with one that states that change |

`NYM_NODE_VERSION` and `CLIENT_RELEASE` are SUPPLIED DURING BUILDING: the `nym-node` version that ships Task 6 and the release that ships Task 11. Take them from the release branch. Do not invent a value. If the release has no number when this step runs, leave the marker `SUPPLIED DURING BUILDING` in the bullet and replace it before the release; step 8 finds every marker that is left. The proxy configuration link needs the anchor `get-a-certificate-without-a-domain-name` on the section of Task 12, step 6.

- [ ] **Step 5: Write `ip-certificate-upgrade-manual.mdx`.** First line under the import: `For gateways without a hostname. A gateway that has a hostname keeps its certificate. Run everything as root, in this order.` Then a `<Steps>` list with these six steps. Each heading has the form `#### Title [#ip-certificate-manual-<slug>]`.

1. "Open port 80 at your provider" (`#ip-certificate-manual-open-port-80`): open `tcp/80` in the firewall or security group of the provider, for IPv4 and, if the node has a public IPv6 address, for IPv6. Let's Encrypt connects to it at issue and at every renewal. Then `curl -sI https://github.com | head -1` prints an HTTP status line: the host can reach the `lego` download.
2. "Run the nginx script without a hostname" (`#ip-certificate-manual-run-the-nginx-script`): the download line of `bridge-upgrade-manual.mdx:9`, then `EMAIL=<EMAIL> PUBLIC_IPV6=<IPV6> bash setup-nginx-proxy-wss.sh` (leave `PUBLIC_IPV6` out without IPv6). One bullet states what the script does: it installs the pinned `lego` release into `/usr/local/bin` after a SHA-256 check, requests the certificate and installs `lego-renew.timer`. One bullet: WireGuard gateways get HTTPS on `8443`; `HTTPS_PORT=443` keeps `443`. One bullet: a checksum error stops the script before it installs anything, and the node stays as it was.
3. "Set up nginx by hand?" (`#ip-certificate-manual-nginx-by-hand`): the port `80` server block needs `location ^~ /.well-known/acme-challenge/ { root /var/www/nym-ip; default_type "text/plain"; try_files $uri =404; }` ahead of `location / { proxy_pass http://127.0.0.1:8080; }`; then a link to the how-to section of Task 12, step 6 for the `lego` install and certificate commands, and `ssl_certificate` paths that point at the new files.
4. "Announce the certificate" (`#ip-certificate-manual-announce`): `nym-node run --mode <MODE> -w --init-only --announce-wss-port 9001 --announce-wss-covered-ips <IP>,<IPV6> --announce-https-port <HTTPS_PORT>`, then `systemctl restart nym-node`. One bullet: list only the addresses that the certificate covers (step 6 shows them), and do not announce an address that clients cannot connect on.
5. "Open the ports on the host" (`#ip-certificate-manual-open-the-ports`): `./network-tunnel-manager.sh configure_network_firewall` (it already opens `80`, `8443` and `9001`), and open `tcp/9001` and `tcp/8443` or `tcp/443` at the provider next to `tcp/80`. Keep `tcp/9000` open: clients older than `CLIENT_RELEASE` reach a gateway without a hostname over `ws://` only.
6. "Validate" (`#ip-certificate-manual-validate`). On the node:

```sh
/usr/local/bin/lego --version
systemctl is-active lego-renew.timer
systemctl list-timers lego-renew.timer --no-pager
ss -lntup | grep nginx
openssl s_client -connect <IP>:9001 </dev/null 2>/dev/null | openssl x509 -noout -ext subjectAltName -enddate
openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
openssl s_client -connect <IP>:<HTTPS_PORT> -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
curl -s http://127.0.0.1:8080/api/v1/gateway/client-interfaces/mixnet-websockets
```

From another machine, for port `80`:

```sh
curl -s -o /dev/null -w '%{http_code}\n' http://<IP>/.well-known/acme-challenge/missing
curl -g -s -o /dev/null -w '%{http_code}\n' 'http://[<IPV6>]/.well-known/acme-challenge/missing'
```

The snippet lists the expected output as bullets, one for each command, in this order:

| Command | Expected output in the snippet |
|---|---|
| `lego --version` | `lego version LEGO_VERSION` followed by the platform. `LEGO_VERSION` is SUPPLIED DURING BUILDING: the value of `lego_version` from Task 1 |
| `systemctl is-active` | `active` |
| `systemctl list-timers` | one line for `lego-renew.timer`, with the next run at most seven hours ahead |
| `ss` | `nginx` on `tcp/80`, `<HTTPS_PORT>` and `9001` |
| `openssl x509` | a line `IP Address:<IP>`, with `IP Address:<IPV6>` next to it when the certificate covers IPv6, and `notAfter=` with a date about six days ahead. Copy the real output of the Task 3 host into the snippet with the addresses replaced, because OpenSSL prints an IPv6 address in its long form |
| `openssl s_client -verify_ip`, both ports | `Verify return code: 0 (ok)` |
| `curl` on `8080` | JSON with `"wss_port":9001`, `"wss_covered_ips":["<IP>"]` (and the IPv6 address when covered) and `"https_port":<HTTPS_PORT>` |
| `curl` on port `80` | `404`: nginx answered. `000` means that port `80` is closed. Open it at the provider |

After the table's bullets, three more bullets: for IPv6 use `[<IPV6>]:9001` and `-verify_ip <IPV6>`; an address that is missing from `wss_covered_ips` has port `80` closed, so open it and run the script again, or stop announcing that address; with `HTTPS_PORT=443`, `nginx` is on `tcp/443` in place of `8443` and `"https_port"` is `443`.

Run every command of this step on the Task 13, step 2 host before you write the expected output, and write what the host printed.

- [ ] **Step 6: Write `ip-certificate-upgrade-ansible.mdx`.** First line: `For gateways without a hostname. Other nodes keep their setup.` Then a `<Steps>` list, headings in the form `#### Title [#ip-certificate-ansible-<slug>]`:

1. "Update the playbooks" (`#ip-certificate-ansible-update-the-playbooks`): `git pull`, with the sentence of `bridge-upgrade-ansible.mdx:7`.
2. "Open port 80 at your provider" (`#ip-certificate-ansible-open-port-80`): the same text as step 1 of the manual tab, without the `curl` line. Also `tcp/9001`, and `tcp/8443` or `tcp/443`.
3. "Set the variables" (`#ip-certificate-ansible-set-the-variables`): leave `hostname=""`; optional `public_ipv6=<IPV6>` for each host that has a public IPv6 address with port `80` reachable. `ip_cert_enabled: false` keeps a host on `ws://` only.
4. "Run the node and nginx roles" (`#ip-certificate-ansible-run-the-roles`): from `ansible/nym-node/playbooks`, `ansible-playbook deploy.yml -l <HOST>`. The `nym` role must run too, because it announces the new fields, so `-t nginx` alone is not enough for a hostless node. Hostname nodes that only want the HTTPS port announced also run without `-t`. One bullet: read the end of the play output. A line `The WSS certificate does not cover ...` names an address that clients reach over `ws://` only (the message of Task 5, step 3).
5. "Validate" (`#ip-certificate-ansible-validate`). From the control machine:

```sh
ansible <HOST> -b -m shell -a "/usr/local/bin/lego --version; systemctl is-active lego-renew.timer; ss -lntup | grep nginx"
ansible <HOST> -m shell -a "curl -s http://127.0.0.1:8080/api/v1/gateway/client-interfaces/mixnet-websockets"
openssl s_client -connect <IP>:9001 </dev/null 2>/dev/null | openssl x509 -noout -ext subjectAltName -enddate
openssl s_client -connect <IP>:9001 -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
openssl s_client -connect <IP>:<HTTPS_PORT> -verify_return_error -verify_ip <IP> </dev/null 2>/dev/null | grep 'Verify return code'
curl -s -o /dev/null -w '%{http_code}\n' http://<IP>/.well-known/acme-challenge/missing
```

Expected output: the same bullets as the manual tab, with `nginx_https_port: 443` in place of `HTTPS_PORT=443`. Run the commands against the Task 5 host first and write what they printed.

Closing paragraph after `</Steps>`: a failed `lego` download or checksum check fails the play for that host and leaves the node unchanged. Run the playbook again.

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
grep -rn "SUPPLIED DURING BUILDING\|NYM_NODE_VERSION\|CLIENT_RELEASE\|LEGO_VERSION" documentation/docs/content/operators documentation/docs/components/operators/snippets
```

Expected: no output from `bash -n` and `shellcheck`; `3`; the line `## IP Address Certificates: WSS Without a Domain Name [#ip-address-certificates]`; and no line from the last `grep` once the release values are in. A line from the last `grep` before the release is a value that is still to be supplied: list each one in the commit message. Then run the docs verification of Task 14, step 5. Expected: the results that step gives.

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
lastUpdated: "LAST_UPDATED"
diataxis: explanation
---

import { Callout } from 'nextra/components';

# IP Address Certificates
```

`LAST_UPDATED` is SUPPLIED DURING BUILDING: the date on which the page is written, in the form `YYYY-MM-DD`.

- [ ] **Step 3: Write the eight sections.** One `##` heading each, with the anchor of the table. Each section states every fact of its row. Before you write a row, check it against the source in the last column. If the built behaviour differs from the row, write the built behaviour and note the difference in the commit message.

| Heading and anchor | The section states | Check against |
|---|---|---|
| `## Why a gateway without a domain can have a certificate [#why]` | Let's Encrypt issues certificates for IP addresses. A gateway needs no domain name for a publicly trusted certificate. The certificate uses the Let's Encrypt `shortlived` profile: valid for 160 hours, about six days. It renews on its own. The key is ECDSA P-384. A gateway that has a hostname keeps its hostname certificate from certbot and gets no IP certificate. With the certificate, the gateway serves `wss://<IP>:9001` and HTTPS on `443` or `8443`. Every supported distro can do this: Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13 | Design, phase 2, items 2 and 5; Task 3, step 1 record |
| `## How lego is installed [#lego]` | The ACME client for IP certificates is `lego`. The setup script and Ansible download one pinned release from the official GitHub releases (https://github.com/go-acme/lego/releases), for `amd64` or `arm64`. They check the SHA-256 of the download against the pinned value, which comes from the checksums file that the release publishes. Only then do they install the binary as `/usr/local/bin/lego`. A checksum mismatch or another CPU architecture stops the run before anything is installed, and the node keeps working as before. The pinned version is `LEGO_VERSION`. nginx, OpenSSL and certbot stay distro packages. The host needs outgoing HTTPS to `github.com` for the download. Link to the Ansible page for `lego_version` and `lego_sha256` | Task 1; Task 4, step 3; `roles/nginx/defaults/main.yml` |
| `## What port 80 must allow [#port-80]` | Let's Encrypt proves control of each address with an http-01 challenge: it connects to `tcp/80` on every address in the certificate and reads a file under `/.well-known/acme-challenge/`. Port `80` must accept inbound connections from any source, at issue and at every renewal, so it stays open. The operator opens it in the provider's firewall or security group, for IPv4 and for IPv6. This is in a `Callout type="warning"`. nginx serves the challenge from `/var/www/nym-ip` and still serves the landing page on port `80`. If port `80` closes, renewal fails and the certificate expires within about six days | Design, phase 2, item 1; Task 2; Task 13, step 1 |
| `## IPv4 and IPv6 [#ipv4-and-ipv6]` | The tooling requests one certificate for the IPv4 address and, when `public_ipv6` or `PUBLIC_IPV6` is set, the IPv6 address. If that request fails, for example because port `80` is closed on IPv6, it requests a certificate for the IPv4 address only. The node then still announces its IPv6 address, clients reach that address over `ws://` only, and the tooling prints a warning that names it. The rule: the addresses a gateway announces must match what clients and monitors can connect on. A gateway must not announce an address that no announced transport can reach. Three ways to resolve an uncovered address: open port `80` on it and run the setup again; stop announcing it; keep `ws://` public. A later release refuses to bind `ws://` to localhost while an announced address is not covered | Design, phase 2, item 3 and phase 4, item 9; Task 3, step 7; Task 5, step 3 |
| `## Renewal [#renewal]` | A systemd timer, `lego-renew.timer`, runs four times a day. Each run renews only when the certificate is near the end of its life, then reloads nginx. Most runs do nothing. No operator action is needed. Give the point at which renewal happens from the Task 3 record. Link to the Validate step of the upgrade guide for the commands that show the timer and the expiry date | Task 3, step 1 record and step 5 |
| `## What the gateway announces [#announced-fields]` | Two new fields in the `mixnet_websockets` section of the node's self-described API (`/api/v1/gateway/client-interfaces/mixnet-websockets`): `wss_covered_ips`, the IP addresses in the WSS certificate, and `https_port`, the port of the HTTPS vhost (`443` or `8443`). A table gives, for each field, the `nym-node` flag (`--announce-wss-covered-ips`, `--announce-https-port`), the environment variable (`NYMNODE_ENTRY_ANNOUNCE_WSS_COVERED_IPS`, `NYMNODE_ENTRY_ANNOUNCE_HTTPS_PORT`) and the `config.toml` key in `[gateway_tasks]` (`announce_wss_covered_ips`, `announce_https_port`). The node announces them only after the certificate exists. No bond change. A node on `nym-node` older than `NYM_NODE_VERSION` does not announce them, and the tooling then leaves the flags out. Monitors that find no announced HTTPS port try `443`, then `8443` | README, "Self-described fields"; Task 5; Task 6 |
| `## What clients do [#clients]` | A client from release `CLIENT_RELEASE` tries `wss://<IP>:9001` first, only for an address that the gateway lists in `wss_covered_ips` and also announces. An IPv6 address has brackets: `wss://[<IPV6>]:9001`. Next it tries `wss://<HOSTNAME>:9001` if the gateway has a hostname. Last it uses `ws://`. The client validates the certificate against the IP address. Older clients ignore the WSS port of a gateway without a hostname and connect over `ws://`, so port `9000` stays open for now. State what a client does on a certificate validation failure only after you read `connect_async_with_fallback` in the released client: the rule depends on whether phase 5, Task 1 shipped with this release | Design, phase 2, item 7 and "Client connection order across the phases"; Tasks 9 to 11 |
| `## What comes next [#what-comes-next]` | Two later changes, with no date. First, the config score gains two penalties for gateways: one for a gateway that still accepts `ws://` from the public internet, one for a gateway that does not negotiate ML-KEM key exchange (ML-KEM needs Ubuntu 26.04 or Debian 13). Both start at zero and change no score. Nym announces the values and the dates before they rise. An opt-in setting will bind `ws://` to localhost. Second, `ws://` is retired: clients stop using it, and a gateway without a certificate then drops out of client selection. Nym announces those dates too. End with the table "Gateway OS" from the design's "Upgrade paths" section, without the phase numbers | Design, phase 4, items 5 to 7, phase 5, and "Upgrade paths" |

Values in this page that are SUPPLIED DURING BUILDING: `LAST_UPDATED`, `LEGO_VERSION` (Task 1), `NYM_NODE_VERSION` and `CLIENT_RELEASE` (as in Task 13, step 4). The penalty values, the dates on which they rise and the dates of the `ws://` retirement are not known in this phase. The page gives no date and no value for them. It says "Nym announces the dates in the changelog". Do not write an estimate.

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
| A hostless gateway on any supported distro: trusted certificate, WSS on 9001, announces WSS, covered IPs, HTTPS port | Task 3, step 6; Task 5, step 4 |
| A lego binary that fails its checksum is not installed, and the node is unchanged | Task 1, step 7; Task 4, step 5 |
| Client connects over `wss://<ip>` for IPv4 and IPv6 with validation on | Task 11, step 5 |
| Client connects to a hostname gateway without an IP attempt | Task 9 test, Task 11, step 5 |
| IPv6 challenge fails: IPv4-only certificate, only IPv4 covered | Task 3, step 7; Task 5, step 4 |
| Three renewal cycles, no rate limit | Task 3, step 8 |
| The docs state that port 80 must be reachable on every address in the certificate (phase 2, item 1) | Task 12, step 6; Task 13, steps 4 to 6; Task 14, step 3 |
| Each operator-facing change ships an upgrade guide with a callout, a Changes list, two tabs and a Validate step (Constraints) | Task 13, steps 4 to 8 |
