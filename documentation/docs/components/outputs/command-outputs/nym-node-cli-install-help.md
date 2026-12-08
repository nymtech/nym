```sh
usage: nym-node-cli install [-h] [-V] [-d BRANCH] [-v]
                            [--mode {mixnode,entry-gateway,exit-gateway}]
                            [--wireguard-enabled {true,false}]
                            [--hostname HOSTNAME] [--location LOCATION]
                            [--email EMAIL] [--moniker MONIKER]
                            [--description DESCRIPTION]
                            [--public-ip PUBLIC_IP]
                            [--public-ipv6 PUBLIC_IPV6]
                            [--host-ssh-port HOST_SSH_PORT]
                            [--nym-node-binary NYM_NODE_BINARY]
                            [--uplink-dev UPLINK_DEV]
                            [--uplink-dev-v4 UPLINK_DEV_V4]
                            [--uplink-dev-v6 UPLINK_DEV_V6] [--env KEY=VALUE]

options:
  -h, --help            show this help message and exit
  -V, --version         show program's version number and exit
  -d, --dev BRANCH      Define github branch (default: develop)
  -v, --verbose         Show full error tracebacks
  --mode {mixnode,entry-gateway,exit-gateway}
                        Node mode: 'mixnode', 'entry-gateway', or 'exit-
                        gateway'
  --wireguard-enabled {true,false}
                        WireGuard functionality switch: true / false
  --hostname HOSTNAME   Node domain / hostname
  --location LOCATION   Node physical country: ISO 3166 alpha-2 (CH), alpha-3
                        (CHE), numeric (756) or name (Switzerland)
  --email EMAIL         Contact email for the node operator
  --moniker MONIKER     Public moniker displayed in explorer & NymVPN app
  --description DESCRIPTION
                        Short public description of the node
  --public-ip PUBLIC_IP
                        External IPv4 address (autodetected if omitted)
  --public-ipv6 PUBLIC_IPV6
                        Public IPv6 address to announce and to put in the IP
                        address certificate (set it only when port 80 is
                        reachable on it)
  --host-ssh-port HOST_SSH_PORT
                        Host SSH port to allow in the firewall (default: 22)
  --nym-node-binary NYM_NODE_BINARY
                        URL for nym-node binary (autodetected if omitted)
  --uplink-dev UPLINK_DEV
                        Backward-compatible override for both IPv4 and IPv6
                        uplinks, e.g. 'eth0'
  --uplink-dev-v4 UPLINK_DEV_V4
                        Override IPv4 uplink interface used for NAT/FORWARD,
                        e.g. 'eth0'
  --uplink-dev-v6 UPLINK_DEV_V6
                        Override IPv6 uplink interface used for NAT/FORWARD,
                        e.g. 'eth1'
  --env KEY=VALUE       (Optional) Extra ENV VARS, e.g. --env CUSTOM_KEY=value
```
