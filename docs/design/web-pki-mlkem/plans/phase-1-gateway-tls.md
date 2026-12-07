# Phase 1: Gateway ML-KEM Key Exchange and P-384 Certificate Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Gateways on OpenSSL 3.5 or later prefer ML-KEM key exchange, and every gateway with a hostname serves an ECDSA P-384 certificate.

**Architecture:** The nginx role reads the OpenSSL version from `nginx -V` and writes `ssl_ecdh_curve` into the Nym SSL snippet only when that version is 3.5 or later. certbot requests a P-384 key, and the role re-issues an existing certificate once when its key is not P-384. A certbot failure no longer stops the other roles, and the play fails for that host at the end with the certbot output.

**Tech Stack:** Ansible (builtin modules only), nginx, OpenSSL, certbot, bash.

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 1". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- Distro packages only. No Nym-built nginx or OpenSSL, no snap, pip or vendor repositories.
- The group list on OpenSSL 3.5 or later is exactly: `?*X25519MLKEM768:?SecP384r1MLKEM1024:?MLKEM1024 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072`
- On OpenSSL below 3.5 the snippet contains no `ssl_ecdh_curve` line.
- `ssl_protocols TLSv1.2 TLSv1.3;` stays.
- Re-issue command flags: `--cert-name <name> --key-type ecdsa --elliptic-curve secp384r1 --force-renewal`.
- The WSS and HTTPS vhosts deploy only when a certificate exists (today's behaviour, `roles/nginx/tasks/main.yml:163-209`). No new path removes a working vhost.
- All paths below are relative to `ansible/nym-node/` unless they start with `scripts/` or `documentation/`.
- British English, no emojis, no decorative separators in comments or messages.
- Commit messages are plain. No trailers. Never push.

## Review Focus

1. An nginx binary whose build-time and run-time OpenSSL differ (`nginx -V` prints both "built with" and "running with"). The role must use the run-time version. Pinned by the `running with` case in Task 1.
2. A host where the first certbot run fails (DNS not yet pointing at the host). Expected: HTTP vhost stays up, later roles run, the play ends failed for that host with certbot's stderr. Pinned by Task 3, step 6.
3. A host with a valid RSA certificate where the re-issue fails (rate limit). Expected: the old certificate and both TLS vhosts stay in place. Pinned by Task 3, step 7.
4. A second run on a host that already has a P-384 certificate. Expected: no `--force-renewal`, certbot output "Certificate not yet due for renewal". Pinned by Task 3, step 8.
5. A custom `nginx_site_ssl_template` from `playbooks/templates/` that sets its own `ssl_ecdh_curve`. Expected: `nginx -t` reports a duplicate directive and the role stops before the restart. No test: the docs task states that custom templates must not set the directive.

## File Structure

- Create `roles/nginx/tasks/openssl.yml`: detects the OpenSSL version and sets `nginx_openssl_version` and `nginx_openssl_pq`.
- Create `roles/nginx/tasks/certificate.yml`: the certbot request, key-type check and re-issue, moved out of `main.yml`.
- Modify `roles/nginx/tasks/main.yml`: include the two files, write the snippet from a template, print the upgrade message.
- Create `roles/nginx/tasks/templates/nym-ssl-options.conf.j2`: the SSL snippet.
- Modify `roles/nginx/defaults/main.yml`: `nginx_pq_groups`, `nginx_cert_key_type`, `nginx_cert_curve`.
- Modify `playbooks/deploy.yml`: `post_tasks` that fail on a certbot error.
- Create `tests/openssl_version.yml`: localhost playbook with `assert` tasks for the version parsing.
- Create `tests/acceptance/phase1.sh`: the `openssl s_client` acceptance checks, run from a machine with OpenSSL 3.5.
- Modify `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`: the same snippet logic and certbot flags.
- Modify `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx` and `documentation/docs/content/operators/orchestration/ansible.mdx`.

No molecule or other ansible test harness exists in the repository. The tests are `ansible-playbook --syntax-check`, the localhost assert playbook, and the acceptance script against real hosts.

Test hosts: one each of Ubuntu 22.04, Ubuntu 24.04, Ubuntu 26.04, Debian 12 and Debian 13, each with a DNS name, listed in an untracked inventory `tests/inventory.local`. At least one starts with an RSA certificate (issue it on Ubuntu 22.04 with the current role) and one with a P-256 certificate.

---

### Task 1: Detect the OpenSSL version that nginx runs with

**Files:**
- Create: `roles/nginx/tasks/openssl.yml`
- Create: `tests/openssl_version.yml`

**Interfaces:**
- Produces: facts `nginx_openssl_version` (string such as `3.5.5`, or `0` when not found) and `nginx_openssl_pq` (bool, true when the version is `>= 3.5`). The parsing expression lives in one variable, `nginx_openssl_version_expr`, in `roles/nginx/defaults/main.yml`, which reads the variable `nginx_v_output`.

- [ ] **Step 1: Write the failing test** in `tests/openssl_version.yml`: a play on `localhost`, `gather_facts: false`, that loads `../roles/nginx/defaults/main.yml` with `vars_files` and runs one `assert` per case, with `nginx_v_output` set through task `vars`:

| `nginx_v_output` | expected version | expected `is version('3.5', '>=')` |
|---|---|---|
| `nginx version: nginx/1.28.0\nbuilt with OpenSSL 3.5.5 8 Apr 2026\nTLS SNI support enabled` | `3.5.5` | true |
| `nginx version: nginx/1.18.0 (Ubuntu)\nbuilt with OpenSSL 3.0.2 15 Mar 2022\nTLS SNI support enabled` | `3.0.2` | false |
| `built with OpenSSL 3.0.13 30 Jan 2024 (running with OpenSSL 3.5.5 8 Apr 2026)` | `3.5.5` | true |
| `built with OpenSSL 3.5.10 1 Jul 2026` | `3.5.10` | true |
| `nginx version: nginx/1.22.1` (no OpenSSL line) | `0` | false |

- [ ] **Step 2: Run it to make sure it fails**

Run: `cd ansible/nym-node && ansible-playbook tests/openssl_version.yml`
Expected: FAIL, `nginx_openssl_version_expr` is undefined.

- [ ] **Step 3: Add `nginx_openssl_version_expr` to `roles/nginx/defaults/main.yml`.** It takes the version after `running with OpenSSL ` when that text is present, otherwise the version after `built with OpenSSL `, otherwise `0`. Use `regex_search` with a capture group `([0-9]+\.[0-9]+\.[0-9]+)`.

- [ ] **Step 4: Run the test**

Run: `ansible-playbook tests/openssl_version.yml`
Expected: `failed=0`, five assertions pass.

- [ ] **Step 5: Write `roles/nginx/tasks/openssl.yml`.** Three tasks: run `nginx -V` (`changed_when: false`, `check_mode: false`; the output is on stderr), `set_fact` `nginx_v_output` from `stderr`, then `set_fact` `nginx_openssl_version: "{{ nginx_openssl_version_expr }}"` and `nginx_openssl_pq: "{{ nginx_openssl_version is version('3.5', '>=') }}"`. This reads the binary itself, so it works where the binary is in `nginx-core` (see `playbooks/mitigate_nginx2root.yml:420`).

- [ ] **Step 6: Syntax check and commit**

Run: `ansible-playbook playbooks/deploy.yml --syntax-check -i playbooks/inventory/all`
Expected: `playbook: playbooks/deploy.yml`.

```bash
git add ansible/nym-node/roles/nginx/tasks/openssl.yml ansible/nym-node/roles/nginx/defaults/main.yml ansible/nym-node/tests/openssl_version.yml
git commit -m "nginx role: detect the OpenSSL version nginx runs with"
```

### Task 2: ML-KEM tuples in the SSL snippet and the upgrade message

**Files:**
- Create: `roles/nginx/tasks/templates/nym-ssl-options.conf.j2`
- Modify: `roles/nginx/tasks/main.yml:17-34` (snippet task), and add the include and message
- Modify: `roles/nginx/defaults/main.yml`
- Create: `tests/acceptance/phase1.sh`

**Interfaces:**
- Consumes: `nginx_openssl_pq`, `nginx_openssl_version` from Task 1.
- Produces: variable `nginx_pq_groups`; the snippet at `/etc/nginx/snippets/nym-ssl-options.conf`.

- [ ] **Step 1: Verify how nginx accepts the tuple list.** The design leaves this unverified. On the Debian 13 host, as root:

```bash
cat > /tmp/pq.conf <<'EOF'
events {}
http { server { listen 127.0.0.1:8444 ssl;
  ssl_certificate /etc/ssl/certs/ssl-cert-snakeoil.pem;
  ssl_certificate_key /etc/ssl/private/ssl-cert-snakeoil.key;
  ssl_ecdh_curve "?*X25519MLKEM768:?SecP384r1MLKEM1024:?MLKEM1024 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072";
} }
EOF
apt-get install -y ssl-cert && nginx -t -c /tmp/pq.conf
```

Expected: `syntax is ok` and `test is successful`. If nginx rejects it, repeat with the same list with every space removed (`.../?*X25519:?secp256r1/...`), still in double quotes. Repeat the accepted form on Ubuntu 26.04. Use the form both hosts accept as the default of `nginx_pq_groups`, and write the result of this step into the commit message.

- [ ] **Step 2: Write the failing acceptance script** `tests/acceptance/phase1.sh HOST HTTPS_PORT EXPECT` where `EXPECT` is `pq` or `classical`. It needs a local `openssl` 3.5 or later and exits non-zero on the first failed check. For each port in `HTTPS_PORT` and `9001`:

| `EXPECT` | Command | Passes when the output contains |
|---|---|---|
| `pq` | `openssl s_client -connect HOST:PORT -servername HOST -tls1_3 -groups G </dev/null` for `G` in `X25519MLKEM768`, `SecP384r1MLKEM1024`, `MLKEM1024` | `Negotiated TLS1.3 group: G` |
| `pq` | same with `-groups X25519:X25519MLKEM768` | `Negotiated TLS1.3 group: X25519MLKEM768` |
| `pq` | same with `-groups X25519:secp256r1:secp384r1` | `Negotiated TLS1.3 group: X25519` |
| `classical` | same with `-groups X25519MLKEM768:X25519` | `Negotiated TLS1.3 group: X25519` |
| both | `-tls1_2` with no `-groups` | `Protocol  : TLSv1.2` |
| both | `openssl s_client ... </dev/null \| openssl x509 -noout -text` | `NIST CURVE: P-384` |

- [ ] **Step 3: Run it against the unchanged Debian 13 host**

Run: `tests/acceptance/phase1.sh <debian13-host> 443 pq`
Expected: FAIL at `-groups SecP384r1MLKEM1024` (the OpenSSL default list does not contain it).

- [ ] **Step 4: Add to `roles/nginx/defaults/main.yml`:** `nginx_pq_groups` with the form verified in step 1.

- [ ] **Step 5: Create `nym-ssl-options.conf.j2`** with the current snippet content (`main.yml:23-33`) unchanged, plus one block at the end: when `nginx_openssl_pq` is true, the line `ssl_ecdh_curve "{{ nginx_pq_groups }}";` with a comment that the first tuple holds only ML-KEM groups and the rest is the OpenSSL 3.5 default. When false, no line.

- [ ] **Step 6: Change `main.yml`.** After "Install nginx and certbot" add `import_tasks: openssl.yml`. Replace the `copy` snippet task with a `template` task for `nym-ssl-options.conf.j2` (same `dest`, `mode` and `notify`). Add a `debug` task, `when: not nginx_openssl_pq`, with this message:

`This host has no post-quantum key exchange. nginx runs with OpenSSL {{ nginx_openssl_version }}, and ML-KEM in TLS needs OpenSSL 3.5 or later. Upgrade the host to Ubuntu 26.04 or Debian 13.`

The existing "Validate nginx configuration" tasks (`main.yml:135` and `:211`) already stop the role before the restart handler when `nginx -t` fails.

- [ ] **Step 7: Deploy and run the acceptance script**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local --tags nginx`, then for each host `tests/acceptance/phase1.sh <host> <port> pq` (Ubuntu 26.04, Debian 13) or `classical` (Ubuntu 22.04, 24.04, Debian 12).
Expected: every group check passes. The P-384 check still fails until Task 3. The play output shows the upgrade message on the three older hosts only.

- [ ] **Step 8: Check the old client and browsers.** On each of the five hosts: run a released `nym-client` (built with `ring`) with `init --gateway <id>` and `run` against the gateway, expected: it connects over `wss://`. On the two PQ hosts, open `https://<host>:<port>/` in current Chrome and Firefox, expected: the security panel shows `X25519MLKEM768`.

- [ ] **Step 9: Commit**

```bash
git add ansible/nym-node/roles/nginx ansible/nym-node/tests/acceptance/phase1.sh
git commit -m "nginx role: prefer ML-KEM groups on OpenSSL 3.5 and report hosts without them"
```

### Task 3: P-384 certificate and visible certbot failures

**Files:**
- Create: `roles/nginx/tasks/certificate.yml`
- Modify: `roles/nginx/tasks/main.yml:142-160` (replace with `import_tasks: certificate.yml`)
- Modify: `roles/nginx/defaults/main.yml`
- Modify: `playbooks/deploy.yml`

**Interfaces:**
- Consumes: `hostname`, `email`.
- Produces: `nginx_cert_key_type: ecdsa`, `nginx_cert_curve: secp384r1`; registered `certbot_result` (the result of the last certbot command that ran); `le_cert_after` as today.

- [ ] **Step 1: Add the two defaults** to `roles/nginx/defaults/main.yml`.

- [ ] **Step 2: Write `certificate.yml`** with these tasks in order:

1. Read the key type of an existing certificate, `when: le_cert.stat.exists`: `openssl x509 -in /etc/letsencrypt/live/{{ hostname }}/cert.pem -noout -text`, `changed_when: false`. Set fact `le_cert_is_p384` to true when stdout contains `NIST CURVE: P-384`.
2. Request or keep, `when: not le_cert.stat.exists or le_cert_is_p384`: `certbot certonly --nginx --non-interactive --agree-tos --keep-until-expiring --key-type {{ nginx_cert_key_type }} --elliptic-curve {{ nginx_cert_curve }} -m {{ email }} -d {{ hostname }}`. `register: certbot_result`, `failed_when: false`.
3. Re-issue once, `when: le_cert.stat.exists and not le_cert_is_p384`: `certbot certonly --nginx --non-interactive --agree-tos --cert-name {{ hostname }} --key-type {{ nginx_cert_key_type }} --elliptic-curve {{ nginx_cert_curve }} --force-renewal -m {{ email }} -d {{ hostname }}`. `register: certbot_result`, `failed_when: false`.
4. `debug` with `certbot_result.stderr`, `when: certbot_result.rc != 0`, message prefix `certbot failed; the role continues with the certificate that exists, if any:`.
5. The existing re-check `stat` into `le_cert_after`.

Tasks 2 and 3 register the same name; a skipped task also registers, so set `certbot_result` with a `set_fact` after each command, guarded by `when: <command result> is not skipped`.

- [ ] **Step 3: Add `post_tasks` to `playbooks/deploy.yml`:** one `fail` task, `when: certbot_result is defined and certbot_result.rc | default(0) != 0`, message `certbot failed on {{ inventory_hostname }}: {{ certbot_result.stderr }}`. It runs after the `tunnel` and `quic` roles, so a certificate error does not leave the host half configured.

- [ ] **Step 4: Syntax check**

Run: `ansible-playbook playbooks/deploy.yml --syntax-check -i playbooks/inventory/all`
Expected: `playbook: playbooks/deploy.yml`.

- [ ] **Step 5: Deploy to the five hosts and run the acceptance script**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local`, then `tests/acceptance/phase1.sh` per host as in Task 2.
Expected: all checks pass, including `NIST CURVE: P-384` on the hosts that started with RSA and P-256 certificates. `certbot certificates` on those hosts shows `Key Type: ECDSA`.

- [ ] **Step 6: Failure with no certificate.** Add a host to `tests/inventory.local` whose `hostname` has no DNS record. Run the playbook.
Expected: the `tunnel` and `quic` roles run for it, `/etc/nginx/sites-enabled/` has the HTTP vhost only, and the recap shows `failed=1` for that host with the certbot error text.

- [ ] **Step 7: Failure with an existing certificate.** On the Debian 12 host, restore an RSA certificate (`certbot certonly --nginx --key-type rsa --force-renewal -d <host>`), block outbound 443 to the ACME server (`iptables -I OUTPUT -p tcp -d acme-v02.api.letsencrypt.org --dport 443 -j REJECT`), and run the playbook.
Expected: `failed=1` with the certbot error, and `tests/acceptance/phase1.sh <host> 443 classical` fails only on the P-384 line: both TLS vhosts still serve the RSA certificate. Remove the iptables rule.

- [ ] **Step 8: Second run.** Run the playbook again on a host that now has a P-384 certificate.
Expected: the re-issue task is skipped and certbot prints `Certificate not yet due for renewal`.

- [ ] **Step 9: Renewal keeps P-384.** On one host run `certbot renew --cert-name <host> --force-renewal`, then the acceptance script.
Expected: `NIST CURVE: P-384`.

- [ ] **Step 10: Commit**

```bash
git add ansible/nym-node/roles/nginx ansible/nym-node/playbooks/deploy.yml
git commit -m "nginx role: issue P-384 certificates, re-issue other key types once, fail on certbot errors"
```

### Task 4: `scripts/nym-node-setup` and the operator docs

**Files:**
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh:64-78` (snippet) and `:173-178` (certbot)
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx`
- Modify: `documentation/docs/.nym-codex/snippets/operators/nodes/nym-node/configuration/proxy-configuration/get-an-ssl-certificate-using-certbot-and-restart-nym-node.mdx`
- Modify: `documentation/docs/content/operators/orchestration/ansible.mdx`

**Interfaces:**
- Consumes: the verified `ssl_ecdh_curve` form from Task 2, step 1.

- [ ] **Step 1: Change the script.** Before the snippet heredoc, read the version: take `running with OpenSSL X` from `nginx -V 2>&1` when present, else `built with OpenSSL X`. Compare with `dpkg --compare-versions "$ver" ge 3.5`. Append the `ssl_ecdh_curve` line to the snippet only when true; otherwise print the same upgrade message as the role. Add `--key-type ecdsa --elliptic-curve secp384r1` to the certbot command. Before it, when `/etc/letsencrypt/live/${HOSTNAME}/cert.pem` exists and `openssl x509 -noout -text` on it has no `NIST CURVE: P-384`, replace `--keep-until-expiring` with `--cert-name "${HOSTNAME}" --force-renewal`. Replace `|| true` on the certbot command with a branch that prints `certbot failed (exit code N); continuing with the certificate that exists, if any` to stderr and sets a flag; the script exits with that code at the very end.

- [ ] **Step 2: Check the script**

Run: `bash -n scripts/nym-node-setup/setup-nginx-proxy-wss.sh && shellcheck scripts/nym-node-setup/setup-nginx-proxy-wss.sh`
Expected: no syntax error, no new shellcheck finding.

- [ ] **Step 3: Run the script on a fresh Debian 13 host and a fresh Ubuntu 24.04 host**, then `tests/acceptance/phase1.sh <host> <port> pq` and `classical`.
Expected: all checks pass.

- [ ] **Step 4: Update the docs.** In `proxy-configuration.mdx` (how-to, Diataxis): add the `ssl_ecdh_curve` line to the manual SSL snippet, with the statement that it is valid only on OpenSSL 3.5 or later and that `nginx -t` fails with it on older versions; give the command `nginx -V 2>&1 | grep OpenSSL`. In the certbot snippet: add `--key-type ecdsa --elliptic-curve secp384r1` and the one-time re-issue command with `--force-renewal`. Add the table of distro versions from the design's "Constraints" section and the statement that operators on Ubuntu 22.04, 24.04 or Debian 12 get ML-KEM by upgrading to Ubuntu 26.04 or Debian 13. In `ansible.mdx`: describe the upgrade message, the failed play on a certbot error, and that custom templates in `playbooks/templates/` must not set `ssl_ecdh_curve`. One paragraph per line, no hard wraps.

- [ ] **Step 5: Build the docs**

Run: `cd documentation/docs && pnpm install && pnpm build`
Expected: the build completes with no MDX error.

- [ ] **Step 6: Commit**

```bash
git add scripts/nym-node-setup/setup-nginx-proxy-wss.sh documentation/docs
git commit -m "Node setup script and operator docs: ML-KEM groups and P-384 certificates"
```

### Task 5: Operator upgrade guide

**Files:**
- Modify: `documentation/docs/content/operators/changelog.mdx` (new section at `:38`, two imports after `:24`)
- Create: `documentation/docs/components/operators/snippets/pq-tls-upgrade-manual.mdx`, `pq-tls-upgrade-ansible.mdx`

**Interfaces:**
- Consumes: Tasks 1 to 4. Format: the bridges guide (`documentation/docs/content/operators/changelog.mdx:38-65`, `documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a `##` section with a `Callout`, a **Changes** list that links each changed script and doc, `### Steps to ...` with a `Tabs` block of two `MyTab`s ("Manual steps", "Ansible") that render the two snippets, each snippet a `<Steps>` list with `###### Title [#anchor]` headings and a last step "Validate". Import the two snippets after `changelog.mdx:24`. The newest guide goes first, above the bridges section.

Manual operators run `setup-nginx-proxy-wss.sh` directly or through `nym-node-cli.py`, which downloads it (`scripts/nym-node-setup/nym-node-cli.py:674`). `nym-node-cli.py`, `quic_bridge_deployment.sh` and `network-tunnel-manager.sh` need no change in this phase: no port and no flag changes. Confirm that `quic_bridge_deployment.sh` still detects the nginx port after the snippet change: on a WireGuard gateway run `HTTPS_PORT=443 ./quic_bridge_deployment.sh` after Task 4. Expected: it hands 443 back to nginx as before (`nginx_wants_443`, `quic_bridge_deployment.sh:402`).

- [ ] **Step 1: Write the changelog section** "Post-Quantum TLS Upgrade Guide". Callout: gateways now prefer ML-KEM key exchange on HTTPS (`443` or `8443`) and WSS (`9001`), and serve an ECDSA P-384 certificate. ML-KEM needs OpenSSL 3.5 or later, which means Ubuntu 26.04 or Debian 13; on older releases the node keeps today's key exchange and gets the P-384 certificate only. Changes list: `setup-nginx-proxy-wss.sh` (adds `ssl_ecdh_curve` on OpenSSL 3.5, requests P-384, re-issues an RSA or P-256 certificate once, reports certbot errors), Ansible (`nginx` role: the same, plus a failed play on a certbot error), the proxy configuration page. State that no port changes.

- [ ] **Step 2: Write `pq-tls-upgrade-manual.mdx`.** Steps:

1. "Check your OpenSSL": `nginx -V 2>&1 | grep -o 'OpenSSL [0-9.]*'`. `3.5` or later gives ML-KEM. Lower: upgrade the OS first, or continue for the P-384 certificate only.
2. "Rerun the nginx script": the `curl` download line of the bridges guide, then `HOSTNAME=<HOSTNAME> EMAIL=<EMAIL> bash setup-nginx-proxy-wss.sh`. `HTTPS_PORT` follows the saved value in `env.sh`; WireGuard gateways use `8443` unless `HTTPS_PORT=443` was chosen.
3. "Set up nginx by hand?": add the `ssl_ecdh_curve` line (the verified form from Task 2) to the `ssl` settings on OpenSSL 3.5 or later only, run `certbot certonly --nginx --cert-name <HOSTNAME> --key-type ecdsa --elliptic-curve secp384r1 --force-renewal -d <HOSTNAME>`, then `nginx -t && systemctl reload nginx`.
4. "Validate", from a machine with OpenSSL 3.5 or later:

```sh
openssl s_client -connect <HOSTNAME>:8443 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep -E 'Negotiated TLS1.3 group|Server Temp Key|Peer signature type'
openssl s_client -connect <HOSTNAME>:9001 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep 'Negotiated TLS1.3 group'
openssl s_client -connect <HOSTNAME>:8443 </dev/null 2>/dev/null | openssl x509 -noout -text | grep 'NIST CURVE'
```

Expect `Negotiated TLS1.3 group: X25519MLKEM768` on both ports and `NIST CURVE: P-384`. Landing page on `443` (`HTTPS_PORT=443`, or not a WireGuard gateway)? Use `<HOSTNAME>:443`. On OpenSSL below 3.5 the first two commands fail with a handshake error, which is expected, and the third still prints `NIST CURVE: P-384`. `ss -lntup | grep nginx` shows the same ports as before: `tcp/80`, `8443` or `443`, `9001`.

- [ ] **Step 3: Write `pq-tls-upgrade-ansible.mdx`.** Steps: "Update the playbooks" (`git pull`); "Run the nginx role" (`ansible-playbook deploy.yml -t nginx` from `ansible/nym-node/playbooks`, `-l` to limit; the run prints which hosts have no ML-KEM and fails for a host where certbot failed, with the certbot error); "Ports" (no new port; `nginx_https_port` still decides `443` or `8443`); "Validate" (`ansible all -m shell -a "nginx -V 2>&1 | grep -o 'OpenSSL [0-9.]*'"`, then the three `openssl s_client` commands of the manual tab from your own machine, with the same expected output and the same `443` versus `8443` note).

- [ ] **Step 4: Build and commit**

Run: `cd documentation/docs && pnpm build`
Expected: no MDX error; the section renders with two tabs.

```bash
git add documentation/docs
git commit -m "Operator docs: post-quantum TLS upgrade guide"
```

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| `nginx -t` passes and each ML-KEM group connects on 443/8443 and 9001 | Task 2, step 7 |
| X25519 share first gets a HelloRetryRequest and ends on `X25519MLKEM768` | Task 2, step 2 (second row) and step 7 |
| Chrome and Firefox negotiate `X25519MLKEM768` | Task 2, step 8 |
| Unmodified `ring` client connects on old and new distros | Task 2, step 8, and the `X25519:secp256r1:secp384r1` row |
| Older distros pass `nginx -t` and report PQ unavailable | Task 2, step 7 |
| Leaf certificate is P-384, from RSA or P-256 | Task 3, step 5 |
