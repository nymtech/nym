# VM acceptance runs for gateway TLS (phases 1 and 2)

`run.sh` runs the phase 1 acceptance checks of the post-quantum gateway TLS work on real VMs. It tests the `nginx` role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` with the distro packages of nginx, certbot and systemd, and with [Pebble](https://github.com/letsencrypt/pebble) as the ACME server in place of Let's Encrypt.

`run-phase2.sh` runs the phase 2 checks: the IP address certificate from lego, its renewal unit and lock, and the coverage check. See [Phase 2](#phase-2). Both scripts take the VM, Pebble and SSH code from `lib.sh`, and the helpers that run inside the VM from `guest.sh`.

## Requirements

- macOS on Apple silicon with QEMU (`brew install qemu`). The VMs use HVF acceleration, the arm64 cloud images that Lima's templates use, and QEMU user-mode networking.
- `uvx` (from [uv](https://docs.astral.sh/uv/)). The script runs `ansible-core` 2.18 through it and installs `community.general` into `VMTEST_DIR`.
- A local `openssl` 3.5 or later, for `tests/acceptance/phase1.sh`.
- About 3 GB of disk for the five cloud images, and up to 3 GB for the VM that runs. The script runs one VM at a time and deletes its disk at the end.
- Free local TCP ports 9001, 10022 and 10443.

The script starts QEMU directly and not through Lima. The Lima host agent needs a Unix socket, and the sandbox that the first run used did not allow one. QEMU needs only TCP.

## Usage

```sh
ansible/nym-node/tests/vm/run.sh                        # all five distros
ansible/nym-node/tests/vm/run.sh debian-13 ubuntu-22.04 # some of them
```

Each argument is one of `debian-12`, `debian-13`, `ubuntu-22.04`, `ubuntu-24.04` or `ubuntu-26.04`.

Environment variables:

| Variable | Default | Meaning |
|---|---|---|
| `VMTEST_DIR` | `$TMPDIR/nym-nginx-vmtest` | Cloud images, the Pebble binary, the SSH key, the collections, logs and `results.tsv` |
| `SCRIPT_DISTROS` | `debian-13 ubuntu-22.04` | Distros on which the setup script is also tested |
| `PEBBLE_VERSION` | `v2.10.3` | Pebble release to download |
| `QEMU_FIRMWARE_DIR` | `/opt/homebrew/share/qemu` | Directory with `edk2-aarch64-code.fd` and `edk2-arm-vars.fd` |
| `KEEP_VM` | `0` | `1` keeps the VM running after its checks, for debugging. It needs exactly one distro, because a kept VM holds the forwarded ports. Reach it with `ssh -p 10022 -i $VMTEST_DIR/id_ed25519 nymtest@127.0.0.1`, and stop it with `kill $(cat $VMTEST_DIR/<distro>/qemu.pid)`. A later run for the same distro also stops it |

## How the test environment works

- Each VM boots from a qcow2 overlay on the cloud image. cloud-init reads its NoCloud seed from a `cidata` ISO that the script makes with `hdiutil`, and creates the user `nymtest` with the SSH key.
- QEMU forwards local port 10022 to SSH, 10443 to the HTTPS port 8443 of the VM, and 9001 to 9001. `phase1.sh` always checks 9001, so only one VM runs at a time.
- Pebble runs inside each VM as the `pebble` systemd unit, on `https://localhost:14000/dir`. It validates `http-01` on port 80 of the VM. The test hostname `gw.nymtls.test` resolves to `127.0.0.1` through `/etc/hosts`.
- Pebble has two profiles: `default` (90 days) and `shortlived` (40 days). lego asks for `shortlived`. Pebble gives an order without a profile, such as one from certbot, a random profile, so both last longer than the 30 days before expiry at which certbot renews.
- `guest.sh setup` makes a CA for Pebble's HTTPS endpoint and adds it to the system trust store. certbot calls that the test makes itself also set `REQUESTS_CA_BUNDLE`.
- `/etc/letsencrypt/cli.ini` sets `server = https://localhost:14000/dir`. The role and the script call certbot without `--server`, so certbot reads the ACME server from this file. Neither needs a change for the test.
- The role runs as an operator runs it: `ansible-playbook deploy.yml -t nginx`, from `ansible/nym-node/playbooks`.
- Every node also gets an IP address certificate from lego. The inventory sets `public_ip=10.0.2.15` and `lego_server=https://localhost:14000/dir`, and the setup script gets `PUBLIC_IP` and `LEGO_SERVER`, so lego orders from Pebble for the VM's own address (see [Phase 2](#phase-2)). The nym-node stub (`nym-node-stub.py`) receives the WSS announcement.
- `phase1.sh` runs on the Mac against `127.0.0.1`. The address takes the place of the hostname for the connection and for SNI. Each vhost listens on its own port, so nginx serves the test certificate.
- Every VM serves HTTPS on 8443. Ubuntu 26.04 runs as a WireGuard gateway (`wireguard_enabled=true`), the others as entry gateways that ufw manages, so both branches of the ufw task in the role run.
- The probes during a re-issue run `openssl s_client` against both TLS ports every 0.2 s. A probe counts against the check only when it starts inside the certbot run, which is the time between the first and the last line of the newest `/var/log/letsencrypt/letsencrypt.log`. The setup script restarts nginx before and after certbot by design. Those restarts show in the `down` count, not in `down_during_certbot`.

## Checks

| Check | What the script does | Pass condition |
|---|---|---|
| `1-first-deploy` | Runs the role on a fresh VM | Recap `failed=0`; the certificate is `secp384r1` and nginx serves it on the HTTPS port and on 9001; `phase1.sh` passes |
| `6-groups` | Reads the first run | OpenSSL 3.5 distros: `phase1.sh pq` passes, the snippet has `ssl_ecdh_curve`, no upgrade message. Older distros: `phase1.sh classical` passes, no `ssl_ecdh_curve`, the upgrade message is printed |
| `2a-second-run` | Runs the role again | The request task reports `ok`, the re-issue task is skipped, the certificate is unchanged |
| `3-renewal` | `certbot -q renew --force-renewal --no-random-sleep-on-renew` | A new certificate, still `secp384r1`, served on both ports |
| `2b-reissue` | Replaces the certificate with an RSA one (`certbot certonly --nginx --key-type rsa --force-renewal`), then runs the role while `guest.sh` probes TLS on both ports | The re-issue task reports `changed`; the certificate is `secp384r1`; no failed probe during certbot; `phase1.sh` passes |
| `2c-no-second-reissue` | Runs the role again | The request task reports `ok`, the re-issue task is skipped, the certificate is unchanged |
| `8-move-to-8443` | Turns the HTTPS vhost back into a `443` vhost and the port 80 redirect back into a redirect to `https://$host`, as the role wrote them before the move, restarts nginx, then runs the role | nginx listened on `443` before; recap `failed=0`; nginx listens on `8443` and not on `443`; port 80 answers with `Location: https://gw.nymtls.test:8443/`; ufw has an allow rule for `8443/tcp` on the entry gateways that ufw manages (when ufw is installed) and none on the WireGuard gateway; `phase1.sh` passes |
| `7-kept-key` | Replaces the certificate with an RSA one and installs a test fault: a `certbot` wrapper in `/usr/local/sbin` that runs the real certbot with `--key-type rsa`. Runs the role twice, then removes the wrapper and the marker `/var/lib/nym-node/p384-reissue-<hostname>` and runs the role again | First run: the re-issue task reports `changed`, the key stays RSA, the marker exists, and the play fails with `certbot kept the old key`. Second run: certbot does not run, the certificate is unchanged, and the play fails with the same message. Third run: the re-issue gives a P-384 key, `failed=0`, and the marker is gone |
| `4-failure` | Replaces the certificate with an RSA one, stops Pebble, runs the role | Recap `failed=1` with `certbot failed on <host>`; the same RSA certificate is still in place and served on both ports; nginx is active |
| `5-script` | Resets the VM (no certificate, no Nym nginx files, a new Pebble), then runs the setup script through the same steps: first run, second run, renewal, re-issue from RSA with probes, failure with Pebble stopped | Exit code 0 except in the failure step, where it is non-zero with `certbot failed (exit code N)`; the same P-384, probe and certificate conditions as above; the upgrade message only on older distros |
| `8s-script-move-to-8443` | The `8-move-to-8443` steps with the setup script, after `7s-script-kept-key` | Exit code 0; the same port, redirect and `phase1.sh` conditions as `8-move-to-8443` |
| `7s-script-kept-key` | The `7-kept-key` steps with the setup script, after the `5-script` re-issue step | First run: exit code 1, RSA key, marker, `certbot kept the old key`. Second run: exit code 1, `not forcing another one`, the same certificate. Third run: exit code 0, P-384, no marker |

## Output

`results.tsv` in `VMTEST_DIR` has one line per check of the current run: distro, check, `PASS`, `FAIL`, `SKIP` or `INFO`, and the details. The script empties it at the start, and exits with 1 when a check fails or a VM does not start. The directory for each distro holds the play logs, the certbot and script logs, the probe results, the serial console and the `phase1.sh` output.

## Phase 2

`run-phase2.sh` tests the IP address certificate code of the `nginx` role, the `nym` role's `announce_tls.yml`, `deploy.yml` and `setup-nginx-proxy-wss.sh` on one VM per distro.

```sh
ansible/nym-node/tests/vm/run-phase2.sh                          # debian-13 and ubuntu-24.04
ansible/nym-node/tests/vm/run-phase2.sh debian-13 ubuntu-24.04 ubuntu-26.04
```

It uses `VMTEST_DIR`, `PEBBLE_VERSION`, `QEMU_FIRMWARE_DIR` and `KEEP_VM` as `run.sh` does, and the same local ports. It does not use `SCRIPT_DISTROS`: the setup script runs on every distro. The VM needs network access to download lego from GitHub.

### Test environment

- The announced addresses are the VM's own: `10.0.2.15` and the `fec0::/64` address that QEMU user networking gives it by router advertisement. Pebble runs in the VM and validates `http-01` on port 80 of each address, so both validate. `fec0::dead:beef` is in the same prefix but no host holds it, so its challenge fails.
- The inventory sets `public_ip`, `public_ipv6` and `lego_server=https://localhost:14000/dir`. The setup script gets `PUBLIC_IP`, `PUBLIC_IPV6`, `LEGO_SERVER` and `MODE=entry-gateway`. `lego_server` (role default) and `LEGO_SERVER` (script default) are the Let's Encrypt production directory; the test only overrides them.
- lego trusts Pebble's HTTPS endpoint through the system trust store, where `guest.sh setup` installs the test CA. Go reads that store, so `LEGO_CA_CERTIFICATES` is not needed, and `lego-renew.service` also trusts Pebble without a change to the unit.
- The role runs with `-t nginx`, as for phase 1, with `hostname=gw.nymtls.test`, so each run also has the certbot hostname certificate.
- nym-node is a stub, `nym-node-stub.py`, installed at `/root/nym-binaries/nym-node` with a `nym-node` systemd unit. `nym-node run ... --init-only` writes `--public-ips`, `--hostname` and `--announce-wss-port` to `/root/.nym/nym-nodes/default-nym-node/config/config.toml` in the format of nym-node's config template (`public_ips = [...]`, `announce_wss_port = N`). `nym-node run` serves `/api/v1/host-information` and `/api/v1/gateway/client-interfaces/mixnet-websockets` on port 8080, from the config as it was at start, so a change shows in the API only after a restart. It logs every call and every start in `/var/log/nym-stub/`. It does not run a mixnet or WebSocket listener, so the WSS proxy on 9001 has no backend; the TLS checks on 9001 still pass because nginx terminates TLS.
- `tests/acceptance/phase2.sh` runs inside the VM against both addresses, with `CA_FILE` set to Pebble's root (`https://localhost:15000/roots/0`) and `GATEWAY_HOSTNAME=gw.nymtls.test`.
- The ML-KEM check runs on the Mac with `openssl s_client -noservername` through the forwarded port 10443, so nginx serves the IP address site.
- `guest.sh lock_hold` holds `/run/lock/lego.lock` in a transient systemd unit, as another lego run would. `guest.sh renew_force on` adds a drop-in with `LEGO_RENEW_FORCE=true` to `lego-renew.service`, so the unit renews a certificate that is not due. The unit has no `--no-random-sleep`, so a forced renewal waits for lego's random delay before it orders, which can take several minutes.

### Checks

| Check | What the script does | Pass condition |
|---|---|---|
| `1b-pin-mismatch` | Runs the role with a wrong `lego_sha256` (`-e`) | The play fails at `Download the lego release tarball and check its SHA-256`; no `/usr/local/bin/lego` |
| `1-ip-cert` | Runs the role on a fresh VM with both addresses | Recap `failed=0`; the download task reports `changed`; `lego --version` is 5.10.3; the certificate has a `secp384r1` key, both addresses and a 40-day lifetime; nginx serves it without SNI on 8443 and 9001 of both addresses; ML-KEM (OpenSSL 3.5 distros) or X25519 (older ones) without SNI; port 80 redirects `http://<address>/` to `https://<address>:8443/` for both; nginx does not listen on 443; the stub config and API announce WSS port 9001, with one restart; no lock wait message |
| `6a-phase2-good` | `phase2.sh 10.0.2.15 <IPv6> 8443` | Exit code 0 |
| `3a-second-run` | Runs the role again | `failed=0`; the order task is skipped; Pebble issued no certificate; the renewal unit is unchanged; no nym-node restart |
| `3b-noncanonical` | Runs the role with the IPv6 address in upper case and uncompressed, as an extra var (`-e`) | As `3a-second-run`; the node config holds the canonical form |
| `2-renew-unit` | Reads `lego-renew.service` and the timer, starts the unit, starts it with `LEGO_RENEW_FORCE=true`, then starts it while another process holds the lock | `ExecStart=flock -n -E 0 /run/lock/lego.lock /usr/local/bin/lego run ... -d <IPv4> -d <IPv6>`, `ExecStartPost=systemctl reload nginx`, timer enabled and active. First start: exit 0, lego output, one nginx reload. Forced start: a new certificate, served on both ports. Start with the lock held: exit 0, `Result=success`, no lego output |
| `2b-role-waits` | Holds the lock for 25 s, deletes the certificate, runs the role | `failed=0`; the task `Report the wait for the lego lock` runs and prints `Waiting for the lego lock /run/lock/lego.lock`; lego wrote the new certificate after the lock holder released the lock; nginx serves it |
| `6b-phase2-broken` | Serves a self-signed certificate for 10.0.2.15 in place of the lego one, then stops nginx, then restores both | `phase2.sh` fails in both broken states and passes after the restore |
| `4-partial` | Runs the role with `public_ipv6=fec0::dead:beef` on the node that announces WSS | Recap `failed=1` with `does not cover ... fec0::dead:beef` and the write-back text; one stub call, `--public-ips 10.0.2.15` without `--announce-wss-port`; the config holds `10.0.2.15` and WSS port 9001; one nym-node restart, and the API then has only `10.0.2.15` |
| `5a-script-first` | Resets the VM (no Nym nginx files, no lego state, a new Pebble, a new stub config without WSS) and runs the setup script | Exit code 0 and the conditions of `1-ip-cert`; `phase2.sh` passes |
| `5b-script-noncanonical` | Runs the script with the IPv6 address in upper case and uncompressed | Exit code 0; no new order; the renewal unit is unchanged; no nym-node restart |
| `5c-script-renew-unit` | Starts the script's `lego-renew.service`, then starts it with the lock held | As in `2-renew-unit` |
| `5d-script-waits` | Holds the lock for 25 s, deletes the certificate, runs the script | Exit code 0; the script prints `Waiting for the lego lock /run/lock/lego.lock`; the certificate is written after the lock is released; nginx serves it |
| `5e-script-partial` | Runs the script with `PUBLIC_IPV6=fec0::dead:beef` | Exit code 1 with `does not cover`; the same write-back and restart conditions as `4-partial` |
| `5f-script-partial-fresh` | Resets the VM, installs a stub config with `10.0.2.15,fec0::dead:beef` and no WSS port, runs the script with `PUBLIC_IPV6=fec0::dead:beef` | Exit code 1 with `did not announce WSS`; the IPv4-only retry gave a certificate for `10.0.2.15`; no stub call; WSS port still 0 |
| `5g-script-custom-id` | Resets the VM, installs a stub node with the id `custom` whose unit runs with `--id custom`, next to an old `default-nym-node` config, and runs the setup script | Exit code 0; the config of `custom` holds both addresses and WSS port 9001, and the node API announces 9001; the `default-nym-node` config has the same SHA-256 as before; every stub call passes `--config-file` for `custom` and none passes `--id` |

### Not tested

- The real nym-node binary. The stub covers only the config keys and API paths that the role and the script read and write.
- Let's Encrypt itself: its rate limits, ARI answers and the real `shortlived` profile (160 hours). lego's renewal timing for a certificate that is due is not tested; `2-renew-unit` forces the renewal.
- An IPv6 address that the Internet can reach, and the role's `curl -4 canhazip.com` lookup: the inventory sets `public_ip`.
- The `nym` role tasks other than `announce_tls.yml` (`-t nginx` skips them), the tunnel and quic roles, and nym-node-cli.py.
