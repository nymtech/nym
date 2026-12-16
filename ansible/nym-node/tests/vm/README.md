# VM acceptance run for gateway TLS (phase 1)

`run.sh` runs the phase 1 acceptance checks of the post-quantum gateway TLS work on real VMs. It tests the `nginx` role and `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` with the distro packages of nginx, certbot and systemd, and with [Pebble](https://github.com/letsencrypt/pebble) as the ACME server in place of Let's Encrypt.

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
- `guest.sh setup` makes a CA for Pebble's HTTPS endpoint and adds it to the system trust store. certbot calls that the test makes itself also set `REQUESTS_CA_BUNDLE`.
- `/etc/letsencrypt/cli.ini` sets `server = https://localhost:14000/dir`. The role and the script call certbot without `--server`, so certbot reads the ACME server from this file. Neither needs a change for the test.
- The role runs as an operator runs it: `ansible-playbook deploy.yml -t nginx`, from `ansible/nym-node/playbooks`.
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
