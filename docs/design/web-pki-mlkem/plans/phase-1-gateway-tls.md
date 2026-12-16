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
- The node HTTPS site (landing page and node API) is on port `8443` on every node (decided 2026-12-08). It never conflicts with `nym-bridge`, which holds `443` on WireGuard gateways. `nginx_https_port` is `8443` with no condition, and the role stops with an error on any other value from an older inventory. `setup-nginx-proxy-wss.sh` uses `8443` and ignores an `HTTPS_PORT` from an earlier `env.sh`. There is no `443` opt-out and no `443` handover. A node that serves HTTPS on `443` today moves to `8443`: the role and the script allow `8443/tcp` in UFW where UFW manages the firewall, and render the HTTPS vhost on `8443` under its existing file name `<hostname>-ssl`, which replaces the `443` vhost. The port 80 vhost keeps the `^~ /.well-known/acme-challenge/` location for certbot and lego and redirects everything else to `https://$host:8443$request_uri`. Monitors and the node-status-api scraper try `8443` first and keep `443` for nodes that have not moved yet. #7501 at `7040dccbf2` still has the `443` opt-out and the handover; Task 3, step 10 and Task 4, step 1 remove them.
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
- Create `documentation/docs/components/operators/snippets/pq-tls-changelog.mdx`, `pq-tls-upgrade-manual.mdx` and `pq-tls-upgrade-ansible.mdx`: the changelog entry and the two upgrade tabs.
- Modify `documentation/docs/content/operators/changelog.mdx`: three imports and the "Post-Quantum TLS Upgrade Guide" section, above the bridges guide.
- Create `documentation/docs/content/operators/nodes/nym-node/configuration/post-quantum-tls.mdx`: the explanation page for operators.
- Modify `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js`: the sidebar entry for that page.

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

- [ ] **Step 5: Write `roles/nginx/tasks/openssl.yml`.** Three tasks: run `nginx -V` (`changed_when: false`, `check_mode: false`; the output is on stderr), `set_fact` `nginx_v_output` from `stderr`, then one `set_fact` with `nginx_openssl_version: "{{ nginx_openssl_version_expr }}"` and `nginx_openssl_pq: "{{ nginx_openssl_version_expr is version('3.5', '>=') }}"`. A `set_fact` task does not see a key that the same task sets, so `nginx_openssl_pq` reads the expression, not `nginx_openssl_version` (as built in #7501, `roles/nginx/tasks/openssl.yml:15-18`). This reads the binary itself, so it works where the binary is in `nginx-core` (see `playbooks/mitigate_nginx2root.yml:420`).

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

Run: `tests/acceptance/phase1.sh <debian13-host> 8443 pq`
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

In `main.yml`, the task that removes the HTTPS and WSS symlinks before certbot runs gets `when: not le_cert.stat.exists`, and with a certificate the role renders the TLS vhosts before the restart (`import_tasks: tls-vhosts.yml`, `when: le_cert.stat.exists`). A forced re-issue then runs while the old certificate still serves HTTPS and WSS, and the HTTP-stage `nginx -t` checks the TLS vhosts with the new SSL snippet. #7501 builds this in `roles/nginx/tasks/main.yml:129-143` and `tls-vhosts.yml` on `feature/nginx-mlkem-phase-1`.

Tasks 2 and 3 register the same name; a skipped task also registers, so set `certbot_result` with a `set_fact` after each command, guarded by `when: <command result> is not skipped`.

- [ ] **Step 3: Add `post_tasks` to `playbooks/deploy.yml`:** one `fail` task, `when: certbot_result is defined and certbot_result.rc | default(0) != 0`, message `certbot failed on {{ inventory_hostname }}: {{ certbot_result.stderr }}`, `tags: always`. With `-t nginx` Ansible runs only tasks with that tag or with `always`, so an untagged task would not run and a certbot failure would end the play as a success. It runs after the `tunnel` and `quic` roles, so a certificate error does not leave the host half configured.

- [ ] **Step 4: Syntax check**

Run: `ansible-playbook playbooks/deploy.yml --syntax-check -i playbooks/inventory/all`
Expected: `playbook: playbooks/deploy.yml`.

- [ ] **Step 5: Deploy to the five hosts and run the acceptance script**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local`, then `tests/acceptance/phase1.sh` per host as in Task 2.
Expected: all checks pass, including `NIST CURVE: P-384` on the hosts that started with RSA and P-256 certificates. `certbot certificates` on those hosts shows `Key Type: ECDSA`.

- [ ] **Step 6: Failure with no certificate.** Add a host to `tests/inventory.local` whose `hostname` has no DNS record. Run the playbook.
Expected: the `tunnel` and `quic` roles run for it, `/etc/nginx/sites-enabled/` has the HTTP vhost only, and the recap shows `failed=1` for that host with the certbot error text.

- [ ] **Step 7: Failure with an existing certificate.** On the Debian 12 host, restore an RSA certificate (`certbot certonly --nginx --key-type rsa --force-renewal -d <host>`), block outbound 443 to the ACME server (`iptables -I OUTPUT -p tcp -d acme-v02.api.letsencrypt.org --dport 443 -j REJECT`), and run the playbook.
Expected: `failed=1` with the certbot error, and `tests/acceptance/phase1.sh <host> 8443 classical` fails only on the P-384 line: both TLS vhosts still serve the RSA certificate. Remove the iptables rule.

- [ ] **Step 8: Second run.** Run the playbook again on a host that now has a P-384 certificate.
Expected: the re-issue task is skipped and certbot prints `Certificate not yet due for renewal`.

- [ ] **Step 9: Renewal keeps P-384.** On one host run `certbot renew --cert-name <host> --force-renewal`, then the acceptance script.
Expected: `NIST CURVE: P-384`.

- [ ] **Step 10: HTTPS on 8443 on every node.** Set `nginx_https_port: 8443` with no condition in `roles/nginx/defaults/main.yml:9-11`, remove the variable and the comment that offers `443` from `playbooks/group_vars/all.yml:31-34`, and add an `assert` in the role that fails on another value (built 2026-12-08: a `group_vars` value would hide the default, and an old inventory value of `443` would collide with `nym-bridge`). Remove the tasks "Check whether the bridge holds port 443" and "Release port 443 from the bridge" (`roles/nginx/tasks/main.yml:56-75` at `7040dccbf2`). In `nginx-site.conf.j2:15-31`, replace the `nginx_https_port == 443` branch and the landing page branch with one `location /` that returns `301 https://$host:8443$request_uri`, after the `^~ /.well-known/acme-challenge/` location. The `443` vhost of a node that had one goes because the role renders the `8443` vhost into the same file, `<hostname>-ssl`; no separate delete is needed, and a node with a certificate keeps HTTPS across the move (built 2026-12-08). Add `{ port: 8443, proto: tcp }` to the UFW rules in `roles/nym/defaults/main.yml` in place of `443`. The nginx role also allows `8443/tcp` in UFW on mixnodes and non-WireGuard entry gateways when UFW is installed, because the upgrade guide runs `-t nginx`, which skips the `nym` role. `roles/quic/tasks/main.yml:32` passes no `HTTPS_PORT` of `443` to the bridge script. Update the expected port in `tests/vm/run.sh`, `tests/vm/guest.sh`, `tests/vm/README.md` and `tests/acceptance/phase1.sh:6` to `8443`.

Check on a node that serves HTTPS on `443` today (a mixnode or a gateway without WireGuard): run the playbook, then `ss -ltnpH 'sport = :8443'` shows `nginx`, `ss -ltnpH 'sport = :443'` shows no `nginx`, `curl -sI http://<host>/` returns `301` with `Location: https://<host>:8443/`, and `tests/acceptance/phase1.sh <host> 8443 pq` (or `classical`) passes. On a WireGuard gateway the bridge still holds `443`. A second run reports no change.

- [ ] **Step 11: Commit**

```bash
git add ansible/nym-node/roles ansible/nym-node/playbooks ansible/nym-node/tests
git commit -m "nginx role: issue P-384 certificates, re-issue other key types once, fail on certbot errors, HTTPS on 8443"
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

In the same step, apply the HTTPS port rule of the Global Constraints to the scripts (decided 2026-12-08). `setup-nginx-proxy-wss.sh`: `HTTPS_PORT` is `8443`, with no `WIREGUARD` or `env.sh` condition and no override; remove `BRIDGE_HOLDS_443`, the staged `443` vhosts and the exit code `3` (the first build of #7501 had all of these; `feature/nginx-mlkem-phase-1` has none); the port 80 server block redirects to `https://$host:8443$request_uri` after the challenge location; a `443` vhost from an earlier run is rewritten on `8443` under the same file name, and the script allows `8443/tcp` when UFW is active. `nym-node-cli.py`: allow `8443/tcp` in the UFW list, remove the `rc == 3` branch and the handover check, and remove `--https-port`. `quic_bridge_deployment.sh`: remove the `HTTPS_PORT=443` path that hands `443` back to nginx; the bridge keeps `443`.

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

### Task 5: Operator upgrade guide and changelog entry

**Files:**
- Create: `documentation/docs/components/operators/snippets/pq-tls-changelog.mdx`
- Create: `documentation/docs/components/operators/snippets/pq-tls-upgrade-manual.mdx`
- Create: `documentation/docs/components/operators/snippets/pq-tls-upgrade-ansible.mdx`
- Modify: `documentation/docs/content/operators/changelog.mdx` (three imports after `:24`, a new section above `:38`, `lastUpdated` at `:6`)

**Interfaces:**
- Consumes: Tasks 1 to 4, and the verified `ssl_ecdh_curve` form from Task 2, step 1. The page path `/operators/nodes/nym-node/configuration/post-quantum-tls` from Task 6. The link to it resolves once Task 6 is done, and Task 7 checks it.
- Produces: the anchors `/operators/changelog#post-quantum-tls-upgrade-guide` and `/operators/changelog#steps-to-upgrade-gateway-tls`, which Task 6 links to.
- Format: the bridges guide (`documentation/docs/content/operators/changelog.mdx:38-65`, `documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`). A `##` section with a `Callout` and a **Changes** list that links each changed script and doc, then `### Steps to ...` with a `Tabs` block of two `MyTab`s ("Manual steps", "Ansible"). Each tab renders one snippet. Each snippet is a `<Steps>` list with `#### Title [#anchor]` headings and a last step "Validate".

Manual operators run `setup-nginx-proxy-wss.sh` directly or through `nym-node-cli.py`, which downloads it (`scripts/nym-node-setup/nym-node-cli.py:674`). Task 4, step 1 changes `nym-node-cli.py` and `quic_bridge_deployment.sh` for the `8443` rule. `network-tunnel-manager.sh` needs no change: `NETWORK_FIREWALL_TCP_PORTS` (`:564`) already has `443` and `8443`. Confirm on a WireGuard gateway after Task 4 that `./quic_bridge_deployment.sh` leaves the bridge on `443` and nginx on `8443` (`ss -ltnpH 'sport = :443'` shows `nym-bridge`).

Rules for the three snippets and the section. Use only the placeholders `<HOSTNAME>`, `<EMAIL>` and `<PORT>`, which `documentation/docs/lib/archetypes/placeholders.json` already knows. Write every other angle bracket inside backticks or a code fence, because MDX reads a bare `<WORD>` as a component. Copy command output from the Task 2 and Task 3 test hosts. Do not write expected output from memory. One paragraph per line.

- [ ] **Step 1: Write `pq-tls-changelog.mdx`.** This is the short changelog entry. Pinned copy:

````mdx
import { Callout } from 'nextra/components';

<Callout>
**Gateways now prefer post-quantum key exchange and serve an ECDSA P-384 certificate.** On HTTPS (`8443`) and WSS (`9001`), nginx prefers ML-KEM key exchange when it runs with OpenSSL 3.5 or later. Ubuntu 26.04 and Debian 13 have it. On older releases your gateway keeps the key exchange it has today and gets the P-384 certificate only.

**The landing page and node API move to port `8443` on every node.** A node that served them on `443` moves to `8443`, and port `80` redirects to `https://<HOSTNAME>:8443/`. On WireGuard gateways `nym-bridge` keeps `443`. Open `tcp/8443` in the firewall or security group of your provider.

**Read [Post-quantum TLS on gateways](/operators/nodes/nym-node/configuration/post-quantum-tls), then follow the [steps below](#steps-to-upgrade-gateway-tls).**
</Callout>

**Changes**

- [`setup-nginx-proxy-wss.sh`](https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/setup-nginx-proxy-wss.sh): sets `ssl_ecdh_curve` with the ML-KEM groups on OpenSSL 3.5 or later, requests a P-384 certificate, re-issues an RSA or P-256 certificate once, serves HTTPS on `8443` on every node, and exits with certbot's exit code when certbot fails
- [Ansible](/operators/orchestration/ansible): the `nginx` role does the same (`nginx_https_port` is `8443`), prints a message for each host without ML-KEM, and fails the play for a host where certbot failed
- [WSS & Reverse Proxy](/operators/nodes/nym-node/configuration/proxy-configuration): the manual nginx and certbot steps with the new settings
- [Post-quantum TLS on gateways](/operators/nodes/nym-node/configuration/post-quantum-tls): what changes on your server, what each distro gets, and what comes next
- `nym-node-cli.py`: opens `8443/tcp`; the `--https-port` option is removed
- `quic_bridge_deployment.sh`: the bridge keeps `443`; the `HTTPS_PORT=443` path is removed
- Network Tunnel Manager: no change, it already opens `8443`
````

- [ ] **Step 2: Write `pq-tls-upgrade-manual.mdx`.** First line after the `Steps` import: `For gateways that run nginx with a hostname. Mixnodes need no change. Run everything as root.` (with `root` in backticks). Steps, with anchors prefixed `pq-tls-upgrade-manual-`:

1. "Check your OpenSSL" `[#pq-tls-upgrade-manual-check-your-openssl]`: `nginx -V 2>&1 | grep -o 'OpenSSL [0-9.]*'`. `OpenSSL 3.5` or later: the gateway gets ML-KEM and the P-384 certificate. Lower: it gets the P-384 certificate only; upgrade the server to Ubuntu 26.04 or Debian 13 for ML-KEM, then run these steps again. Two lines of output mean nginx was built with one version and runs with another: the second line counts.
2. "Rerun the nginx script" `[#pq-tls-upgrade-manual-rerun-the-nginx-script]`: the `curl` download line of the bridges guide, then `HOSTNAME=<HOSTNAME> EMAIL=<EMAIL> bash setup-nginx-proxy-wss.sh`. Bullets:
   - The script serves HTTPS on `8443` on every node. A node that served HTTPS on `443` moves to `8443`, and port `80` redirects to `https://<HOSTNAME>:8443/`. Open `tcp/8443` at your provider before you run the script.
   - On OpenSSL below 3.5 the script prints the upgrade message of Task 2, step 6. Quote the message in a code fence.
   - A certificate with an RSA or P-256 key is re-issued once with a P-384 key. Later runs and renewals keep P-384.
   - When certbot fails, the script prints `certbot failed (exit code N); continuing with the certificate that exists, if any`, keeps the current certificate and vhosts, and exits with that code. Fix the cause (DNS record, port `80`, rate limit) and run the script again.
3. "Set up nginx by hand?" `[#pq-tls-upgrade-manual-set-up-nginx-by-hand]`: on OpenSSL 3.5 or later only, add the `ssl_ecdh_curve` line (the verified form from Task 2) to the `ssl` settings; on older versions `nginx -t` fails with it. Run `certbot certonly --nginx --cert-name <HOSTNAME> --key-type ecdsa --elliptic-curve secp384r1 --force-renewal -d <HOSTNAME>` once, then `nginx -t && systemctl reload nginx`. Link to the proxy configuration page for the full manual setup.
4. "Validate" `[#pq-tls-upgrade-manual-validate]`. Pinned copy:

````mdx
#### Validate [#pq-tls-upgrade-manual-validate]
- Check the ports:
```sh
ss -lntp | grep nginx
```
- Expect `nginx` on `tcp/80`, `9001` and `8443`. Use `8443` as `<PORT>` below
- Run the checks from a machine with OpenSSL 3.5 or later (`openssl version`). A gateway on Ubuntu 26.04 or Debian 13 can check itself:
```sh
openssl s_client -connect <HOSTNAME>:<PORT> -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep 'Negotiated TLS1.3 group'
openssl s_client -connect <HOSTNAME>:9001 -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep 'Negotiated TLS1.3 group'
openssl s_client -connect <HOSTNAME>:<PORT> -servername <HOSTNAME> </dev/null 2>/dev/null | openssl x509 -noout -text | grep 'NIST CURVE'
```
- On a gateway with OpenSSL 3.5 or later, expect:
```
Negotiated TLS1.3 group: X25519MLKEM768
Negotiated TLS1.3 group: X25519MLKEM768
                NIST CURVE: P-384
```
- On a gateway with OpenSSL below 3.5, the first two commands print nothing, because the gateway has no ML-KEM group. The third still prints `NIST CURVE: P-384`
- `certbot certificates` shows `Key Type: ECDSA` for your hostname
````

Before you commit, run the three commands against a PQ test host and a classical test host on `8443`, and replace the two expected-output blocks with the real output if it differs in spacing.

- [ ] **Step 3: Write `pq-tls-upgrade-ansible.mdx`.** First line: `For gateways with a hostname. Other nodes keep their setup.` Steps, with anchors prefixed `pq-tls-upgrade-ansible-`:

1. "Update the playbooks" `[#pq-tls-upgrade-ansible-update-the-playbooks]`: `git pull` in the clone, same wording as the bridges guide.
2. "Run the nginx role" `[#pq-tls-upgrade-ansible-run-the-nginx-role]`: from `ansible/nym-node/playbooks`, `ansible-playbook deploy.yml -t nginx`; `-l` limits the run. Bullets for what the run prints:
   - For each host below OpenSSL 3.5, the upgrade message of Task 2, step 6, in a code fence, copied from a real run.
   - For a host whose certificate had an RSA or P-256 key, the certbot task reports `changed` once. A second run reports `Certificate not yet due for renewal`.
   - For a host where certbot failed, the other roles still run, and the play ends with `failed=1` for that host and the line `certbot failed on <INVENTORY_HOST>: ` followed by certbot's error. The host keeps its current certificate and vhosts.
   - Custom templates in `playbooks/templates/` must not set `ssl_ecdh_curve`: `nginx -t` then reports a duplicate directive and the role stops before the restart.
3. "Ports" `[#pq-tls-upgrade-ansible-ports]`: the HTTPS site moves to `8443` on every node, with no `443` option. Remove `nginx_https_port` from the inventory and `group_vars`, or the role stops with a message (the assert of step 10). Open `tcp/8443` at your provider before the run. On WireGuard gateways the bridge keeps `443`, and `-t nginx` does not run the bridge setup: those gateways follow the bridge upgrade guide, which runs `-t nginx,ntm,quic`.
4. "Validate" `[#pq-tls-upgrade-ansible-validate]`. Pinned copy:

````mdx
#### Validate [#pq-tls-upgrade-ansible-validate]
```sh
ansible all -m shell -a "nginx -V 2>&1 | grep -o 'OpenSSL [0-9.]*'; ss -lntp | grep nginx"
```
- Expect `OpenSSL 3.5` or later on the hosts that get ML-KEM, and `nginx` on `tcp/80`, `9001` and `8443`. Use `8443` as `<PORT>` below
- From your own machine, with OpenSSL 3.5 or later (`openssl version`), for each gateway:
```sh
openssl s_client -connect <HOSTNAME>:<PORT> -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep 'Negotiated TLS1.3 group'
openssl s_client -connect <HOSTNAME>:9001 -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep 'Negotiated TLS1.3 group'
openssl s_client -connect <HOSTNAME>:<PORT> -servername <HOSTNAME> </dev/null 2>/dev/null | openssl x509 -noout -text | grep 'NIST CURVE'
```
- On a gateway with OpenSSL 3.5 or later, expect:
```
Negotiated TLS1.3 group: X25519MLKEM768
Negotiated TLS1.3 group: X25519MLKEM768
                NIST CURVE: P-384
```
- On a gateway with OpenSSL below 3.5, the first two commands print nothing and the third prints `NIST CURVE: P-384`
````

- [ ] **Step 4: Change `changelog.mdx`.** Add these three lines after the `BridgeUpgradeAnsible` import at `:24`:

```mdx
import PqTlsChangelog from 'components/operators/snippets/pq-tls-changelog.mdx';
import PqTlsUpgradeManual from 'components/operators/snippets/pq-tls-upgrade-manual.mdx';
import PqTlsUpgradeAnsible from 'components/operators/snippets/pq-tls-upgrade-ansible.mdx';
```

The page lists the newest entry first. Insert this section after `<VarInfo />` and above `## Nym Bridges Upgrade & Implementation Guide` (`:38` before the imports are added):

```mdx
## Post-Quantum TLS Upgrade Guide [#post-quantum-tls-upgrade-guide]

<PqTlsChangelog />

### Steps to Upgrade Gateway TLS [#steps-to-upgrade-gateway-tls]

<div>
  <Tabs items={[<>Manual steps</>, <>Ansible</>,]} defaultIndex="0">
    <MyTab>
<PqTlsUpgradeManual />
    </MyTab>
    <MyTab>
<PqTlsUpgradeAnsible />
    </MyTab>
  </Tabs>
</div>
```

Set `lastUpdated` in the frontmatter to the date of the edit. Leave `diataxis: reference` as it is.

- [ ] **Step 5: Link the guide from the release section.** The release that ships this change gets its own `## v...` section from the release process. Its version is the release that the changelog names: the release process sets it. Do not invent it and do not add a release section yourself. When that section exists, add one bullet under "Operator & Developer Updates": `[Post-Quantum TLS Upgrade Guide](/operators/changelog#post-quantum-tls-upgrade-guide): gateways prefer ML-KEM key exchange on OpenSSL 3.5 or later and serve a P-384 certificate`. If the section does not exist when this task runs, write the bullet text into the pull request description for the person who writes the release section.

- [ ] **Step 6: Build and commit**

Run: `cd documentation/docs && pnpm run build`
Expected: exit code 0, no MDX error. `pnpm dev`, then `http://localhost:3000/docs/operators/changelog` (use the path the dev server prints) shows the new section first, with two tabs.

```bash
git add documentation/docs/components/operators/snippets/pq-tls-changelog.mdx documentation/docs/components/operators/snippets/pq-tls-upgrade-manual.mdx documentation/docs/components/operators/snippets/pq-tls-upgrade-ansible.mdx documentation/docs/content/operators/changelog.mdx
git commit -m "Operator docs: post-quantum TLS upgrade guide and changelog entry"
```

### Task 6: Explanation page for operators

**Files:**
- Create: `documentation/docs/content/operators/nodes/nym-node/configuration/post-quantum-tls.mdx`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx` and `documentation/docs/content/operators/orchestration/ansible.mdx` (one link each)

**Interfaces:**
- Consumes: the messages and behaviour of Tasks 2 to 4, the changelog anchors of Task 5, and the design sections "Intent", "Non-goals", "Constraints", "Upgrade paths" and "Phase 4".
- Produces: the page at `/operators/nodes/nym-node/configuration/post-quantum-tls`, in the sidebar under Nodes & Validators Guides, Nym Node, Configuration, after "WSS & Reverse Proxy". Phases 2, 4 and 5 add to this page; they do not create a second one.

This page is Diataxis "explanation". It holds no procedure: every step lives in the upgrade guide of Task 5 and the how-to page of Task 4, and this page links to them. Address the operator as "you". State facts from the design only. The page is a plain content page, like its sibling `proxy-configuration.mdx`, so it has no `asIndexPage` field.

- [ ] **Step 1: Add the page to the navigation.** `configuration/_meta.js` becomes:

```js
export default {
  "proxy-configuration": "WSS & Reverse Proxy",
  "post-quantum-tls": "Post-Quantum TLS"
}
```

- [ ] **Step 2: Create `post-quantum-tls.mdx` with this frontmatter** and the imports `Callout` from `nextra/components` and `VarInfo` only if the page uses them:

```mdx
---
title: "Post-Quantum TLS on Nym Gateways"
sidebarTitle: "Post-Quantum TLS"
description: "What changes on a Nym gateway with ML-KEM key exchange and P-384 certificates, why Nym makes the change, what each Linux distribution gets, and what comes next."
schemaType: "TechArticle"
section: "Operators"
lastUpdated: "2026-12-07"
diataxis: explanation
---
```

- [ ] **Step 3: Write the page body** with these sections, in this order. The headings are fixed. The bullets are the facts each section must state.

`# Post-quantum TLS on gateways`. Two sentences: nginx on your gateway now prefers ML-KEM key exchange where the server's OpenSSL supports it, and serves an ECDSA P-384 certificate on every gateway with a hostname. A link to the upgrade steps: `/operators/changelog#steps-to-upgrade-gateway-tls`.

`## What changes on your gateway [#what-changes]`
- Key exchange: on OpenSSL 3.5 or later, the Nym SSL snippet (`/etc/nginx/snippets/nym-ssl-options.conf`) sets `ssl_ecdh_curve`. Show the line in a code fence, in the form verified in Task 2, step 1. The first group of names holds the ML-KEM groups `X25519MLKEM768`, `SecP384r1MLKEM1024` and `MLKEM1024`. The rest is the OpenSSL 3.5 default list, unchanged.
- A client that supports one of the ML-KEM groups gets it. A client that does not negotiates what it negotiates today. TLS 1.2 stays enabled; ML-KEM applies to TLS 1.3 only.
- Certificate: certbot requests an ECDSA P-384 key. A certificate with an RSA key (certbot 1.21 on Ubuntu 22.04) or a P-256 key (certbot 2.0 and later) is re-issued once. Renewals keep P-384. Each gateway re-issues once under its own ACME account.
- On OpenSSL below 3.5 nothing changes in the key exchange, and the tooling prints the upgrade message. Quote the message of Task 2, step 6 in a code fence.
- Ports: the landing page and node API move to `8443` on every node, so they never conflict with `nym-bridge` on `443`. Port `80` redirects to `8443`. `80` and `9001` stay.
- What stays the same: the hostname, the renewal schedule, the bridge, QUIC and WireGuard.

`## Why [#why]`
- Harvest-now-decrypt-later: someone who records the TLS traffic between clients and your gateway today could decrypt it later, once the key exchange can be broken. ML-KEM key exchange protects recorded traffic against that.
- The scope is one hop: the TLS connection between a client and nginx on your gateway, for WSS on `9001` and the REST API and landing page on `8443`. nginx proxies to nym-node on localhost.
- The P-384 certificate moves the gateway away from 256-bit curves and RSA. State this as the design does, without the claims the design marks as unverified.
- A `Callout` titled "Out of scope" with this list, taken from the design's non-goals: ed25519 node and client identity keys; x25519 in Sphinx packet headers and in the client-gateway shared-key handshake; secp256k1 signatures on the Nyx blockchain; the nym-bridge TLS listener and the QUIC transport; post-quantum signatures and certificates (ML-DSA). One sentence after the list: these stay as they are, and this change does not make them post-quantum.
- Nym ships no nginx or OpenSSL build of its own. Both come from your distribution, so ML-KEM arrives with the OS upgrade, and that upgrade covers everything else on the server that uses TLS.

`## What your distribution gets [#distributions]`. This table, then the three sentences under it:

| OS | OpenSSL | ML-KEM key exchange | P-384 certificate | Nodes that report this OS |
|---|---|---|---|---|
| Ubuntu 26.04 | 3.5.5 | Yes | Yes | 90 (12.3%) |
| Debian 13 | 3.5.10 | Yes | Yes | 37 (5.0%) |
| Ubuntu 24.04 | 3.0.13 | No | Yes | 460 (62.8%) |
| Ubuntu 22.04 | 3.0.2 | No | Yes | 106 (14.5%) |
| Debian 12 | 3.0.22 | No, and no backport | Yes | 32 (4.4%) |
| Ubuntu 25.04 | 3.4 | No | Expected, not tested | 5 (0.7%) |
| Debian 11 | 1.1.1 | No | Expected, not tested | 2 (0.3%) |

  - "The node counts are self-reported by 733 nodes in December 2026." Take the OpenSSL versions and counts from the design's "Constraints" section and do not refresh them from memory.
  - "127 nodes (17.3%) get ML-KEM with this change. 605 nodes (82.5%) get it after an OS upgrade to Ubuntu 26.04 or Debian 13."
  - "Nym tested Ubuntu 22.04, 24.04 and 26.04 and Debian 12 and 13." Change the two "Expected, not tested" cells only if someone ran Task 3 on those releases.

`## What you see during the upgrade [#what-you-see]`
- Ansible: the message for each host below OpenSSL 3.5; the certbot task reports `changed` once for a re-issue; a second run prints `Certificate not yet due for renewal`; a certbot failure does not stop the other roles, and the play ends with `failed=1` for that host and `certbot failed on` followed by the host and certbot's error. Copy each line from the runs of Task 2, step 7 and Task 3, steps 5 to 8.
- Script: the same upgrade message, and `certbot failed (exit code N); continuing with the certificate that exists, if any` with a non-zero exit code at the end.
- A failed re-issue leaves the current certificate and both TLS vhosts in place. A gateway with no certificate yet keeps its HTTP vhost only, as today.
- Clients: released Nym clients connect as before and negotiate X25519. Current Chrome and Firefox negotiate `X25519MLKEM768` with a gateway on OpenSSL 3.5 or later.
- One sentence with a link to the Validate steps: `/operators/changelog#pq-tls-upgrade-manual-validate`.

`## What comes next [#what-comes-next]`. No dates and no values other than the marked placeholders:
- IP address certificates for gateways without a hostname, so that they can serve `wss://`.
- Nym clients that negotiate `X25519MLKEM768` first and P-384 second. Until that client release, native Nym clients negotiate X25519 with every gateway.
- Config score: the network monitor checks the TLS configuration of each gateway, and the result feeds the config score. The main check: each announced IP address serves a valid, unexpired IP address certificate (an address that does not answer counts as no valid certificate, and so does a gateway with no WSS port). Smaller checks: the gateway offers `X25519MLKEM768`, and its certificate key is P-384 or stronger. A further penalty applies to a gateway that still accepts plain `ws://` from the public internet. A gateway on Ubuntu 22.04, 24.04 or Debian 12 gets the ML-KEM penalty until its OS is upgraded.
- This exact paragraph: `Penalty values: the main penalty is a warning only at first, then 10% of the config score four weeks later, then 25% eight weeks later. The ML-KEM penalty and the key type penalty are each one quarter of the main penalty: a warning only, then 2.5%, then 6.25%. These are starting values. The [changelog](/operators/changelog) announces each step before it applies.` The values come from the design (phase 4) and the phase 4 plan (decided 2026-12-08); if they change there, change them here.
- Plain `ws://` is deprecated and later removed. This exact sentence: `Plain ws:// is removed when 80% or more of entry gateways pass the IP address certificate check for four weeks in a row. The date is not set; the changelog announces it.`
- Closing sentence: to get ML-KEM before the penalties rise, plan the OS upgrade to Ubuntu 26.04 or Debian 13.

- [ ] **Step 4: Check the values.** The page holds no marker: `lastUpdated` is `2026-12-07`, the penalty values are the starting values of the design, and the `ws://` removal has a condition and no date (decided 2026-12-08). Before you publish, check the penalty values against the phase 4 plan and the coverage condition against the phase 5 plan. Do not write a date or a release version that neither plan holds.

- [ ] **Step 5: Link the page from the two how-to pages.** In `proxy-configuration.mdx`, next to the `ssl_ecdh_curve` statement that Task 4 added, and in `ansible.mdx`, next to the description of the upgrade message, add: `Background: [Post-quantum TLS on gateways](/operators/nodes/nym-node/configuration/post-quantum-tls).`

- [ ] **Step 6: Build and commit**

Run: `cd documentation/docs && pnpm run build`
Expected: exit code 0, no MDX error. In `pnpm dev`, the sidebar shows "Post-Quantum TLS" under Configuration, after "WSS & Reverse Proxy", and the page renders the table and the Callout.

```bash
git add documentation/docs/content/operators/nodes/nym-node/configuration documentation/docs/content/operators/orchestration/ansible.mdx
git commit -m "Operator docs: explanation page for post-quantum TLS on gateways"
```

### Task 7: Check the operator docs

**Files:**
- No new file. Fixes go into the files of Tasks 4, 5 and 6.

**Interfaces:**
- Consumes: every docs file of Tasks 4 to 6. The commands are the ones CI runs: `.github/workflows/ci-docs-test.yml` (runbook lint), `.github/workflows/ci-docs.yml` (build) and `.github/workflows/ci-docs-linkcheck.yml` (lychee).

- [ ] **Step 1: Runbook lint**

Run: `cd documentation/docs && pnpm i && pnpm lint:runbooks`
Expected: exit code 0. The lint checks `how-to` pages with the snippets they import, so it covers the Task 4 edits to `proxy-configuration.mdx` and `ansible.mdx`. Compare its per-rule counts with a run on `develop`: no new fault in a file this plan touched. The explanation page and the changelog have no archetype; the lint reads their `diataxis` field only.

- [ ] **Step 2: Build**

Run: `pnpm run build`
Expected: exit code 0, `next build` compiles with no MDX error, and pagefind and next-sitemap finish.

- [ ] **Step 3: Link check**, from the repository root, with lychee installed:

Run: `lychee documentation/docs/ --config lychee.toml --root-dir "$PWD/documentation/docs/content/"`
Expected: `0 Errors`. `lychee.toml` excludes `components/`, so it does not check links inside the three snippets. Check those by hand: in `pnpm dev`, open the changelog section and click each link in the Callout and the Changes list. Each one opens the right page or anchor, including `#steps-to-upgrade-gateway-tls` and `/operators/nodes/nym-node/configuration/post-quantum-tls`.

- [ ] **Step 4: Placeholders and style**

Run: `grep -rn "SUPPLIED DURING BUILDING" documentation/docs/content/operators documentation/docs/components/operators/snippets`
Expected: no output. A hit is a value that is still open: Task 6, step 4 is not finished.

Run: `grep -nE "—| -- " documentation/docs/components/operators/snippets/pq-tls-*.mdx documentation/docs/content/operators/nodes/nym-node/configuration/post-quantum-tls.mdx`
Expected: no output.

Read the three snippets and the page once more against the rules: British English, short active sentences, no marketing wording, no emojis, one paragraph per line, no person names.

- [ ] **Step 5: Commit any fix**

```bash
git add documentation/docs
git commit -m "Operator docs: fixes from the lint, build and link checks"
```

Skip the commit when the checks needed no fix.

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| `nginx -t` passes and each ML-KEM group connects on 8443 and 9001 | Task 2, step 7 |
| X25519 share first gets a HelloRetryRequest and ends on `X25519MLKEM768` | Task 2, step 2 (second row) and step 7 |
| Chrome and Firefox negotiate `X25519MLKEM768` | Task 2, step 8 |
| Unmodified `ring` client connects on old and new distros | Task 2, step 8, and the `X25519:secp256r1:secp384r1` row |
| Older distros pass `nginx -t` and report PQ unavailable | Task 2, step 7 |
| Leaf certificate is P-384, from RSA or P-256 | Task 3, step 5 |

## Operator documentation map

| Operator question | Answered in | Written by |
|---|---|---|
| What changes on my gateway, and why | `post-quantum-tls.mdx`, sections "What changes on your gateway" and "Why" | Task 6 |
| What does my distro get | `post-quantum-tls.mdx`, section "What your distribution gets" | Task 6 |
| What do I see during the upgrade | `post-quantum-tls.mdx`, section "What you see during the upgrade" | Task 6 |
| What comes next, and when do penalties start | `post-quantum-tls.mdx`, section "What comes next" | Task 6 |
| What changed in this release | `pq-tls-changelog.mdx`, rendered in `changelog.mdx` | Task 5 |
| How do I upgrade and check the result | `pq-tls-upgrade-manual.mdx`, `pq-tls-upgrade-ansible.mdx` | Task 5 |
| How do I set up nginx and certbot by hand | `proxy-configuration.mdx`, `ansible.mdx` | Task 4 |
