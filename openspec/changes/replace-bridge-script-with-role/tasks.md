# Tasks: Replace the Bridge Script with a Role

Starts after `add-node-setup-collection` is merged. Independent of `replace-ntm-with-nftables`.

## 1. Before the role

- [ ] 1.1 With the bridges team: list the `bridge-cfg` calls that are safe to repeat, and ask for a published SHA-256 with each release
- [ ] 1.2 Record the answers in `design.md`

## 2. Role

- [ ] 2.1 `roles/bridge`: host asserts (`amd64`, glibc 2.34), pinned download with `checksum`, install with `apt`
- [ ] 2.2 Config and keys on a first run; transports and extra listeners from variables, with the free-port check
- [ ] 2.3 Backup, `block` and `rescue`, QUIC key check
- [ ] 2.4 Service unit as a template, restart by handler
- [ ] 2.5 `nym_bridge_setup: script|role`, default `script`; tag `bridge` with `quic` as an alias

## 3. Tests

- [ ] 3.1 Run the bridge VM cases of `add-node-setup-baseline` with `nym_bridge_setup: role`
- [ ] 3.2 New cases: take-over of a script-managed bridge, wrong checksum, second run with `changed=0` and no restart
- [ ] 3.3 A test that the pin's version and SHA-256 are well formed, as `lego_pin.yml` does
- [ ] 3.4 Line budget check in CI

## 4. Canary and docs

- [ ] 4.1 Set `nym_bridge_setup: role` on the test fleet's WireGuard gateways and check the QUIC keys against the values from before
- [ ] 4.2 Docs: the bridge section, how to move the pin, a changelog entry
