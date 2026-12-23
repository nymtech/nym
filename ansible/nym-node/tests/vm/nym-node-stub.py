#!/usr/bin/env python3
"""Test stand-in for nym-node in the phase 2 VM run. See README.md.

`nym-node run ... --init-only` writes --public-ips, --hostname and --announce-wss-port to
the config file in the format of nym-node's config template and exits. The config file is
the one nym-node would use: --config-file (or NYMNODE_CONFIG), else the config of --id (or
NYMNODE_ID, else default-nym-node) under ~/.nym/nym-nodes. As nym-node does, it refuses an
id next to a config file, and creates a missing config only for an id. `nym-node run`
without --init-only serves the two node API paths that the nginx role and the setup script
read, from the config as it was at start, so a config change shows in the API only after
a restart, as with the real node. Every call and every start is logged.
"""
import ipaddress
import json
import os
import re
import socket
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

LOG_DIR = Path(os.environ.get("NYM_STUB_LOG_DIR", "/var/log/nym-stub"))
OPTIONS_WITH_VALUE = {
    "--id", "--config-file",
    "--mode", "--public-ips", "--hostname", "--announce-wss-port", "--http-bind-address",
    "--mixnet-bind-address", "--location", "--wireguard-enabled", "--landing-page-assets-path",
    "--wireguard-bind-address",
}


def log(name, line):
    LOG_DIR.mkdir(parents=True, exist_ok=True)
    with open(LOG_DIR / name, "a") as f:
        f.write(f"{time.time():.3f} {line}\n")


def config_path(options):
    """The config file nym-node uses, or None when it is given an id and a config file."""
    config_file = options.get("--config-file") or os.environ.get("NYMNODE_CONFIG")
    node_id = options.get("--id") or os.environ.get("NYMNODE_ID")
    if config_file and node_id:
        return None
    if config_file:
        return Path(config_file)
    return Path.home() / ".nym" / "nym-nodes" / (node_id or "default-nym-node") / "config" / "config.toml"


def read_config(path):
    text = path.read_text() if path.exists() else ""
    ips = re.search(r"public_ips\s*=\s*\[([^\]]*)\]", text)
    hostname = re.search(r"^hostname\s*=\s*'([^']*)'", text, re.M)
    wss = re.search(r"announce_wss_port\s*=\s*(\d+)", text)
    return {
        "public_ips": re.findall(r"'([^']+)'", ips.group(1)) if ips else [],
        "hostname": hostname.group(1) if hostname else "",
        "announce_wss_port": int(wss.group(1)) if wss else 0,
    }


def write_config(path, config):
    ips = "".join(f"'{ip}'," for ip in config["public_ips"])
    wss = config["announce_wss_port"]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "[host]\n"
        f"public_ips = [\n{ips}\n]\n"
        f"hostname = '{config['hostname']}'\n\n"
        "[gateway_tasks]\n"
        f"announce_wss_port = {f' {wss} ' if wss else ' 0 '}\n"
    )


def parse(args):
    options, flags, i = {}, set(), 0
    while i < len(args):
        if args[i] in OPTIONS_WITH_VALUE:
            options[args[i]] = args[i + 1]
            i += 2
        else:
            flags.add(args[i])
            i += 1
    return options, flags


def init(path, options):
    config = read_config(path)
    if "--public-ips" in options:
        # nym-node rejects an address it cannot parse
        ips = [ip for ip in options["--public-ips"].split(",") if ip]
        for ip in ips:
            ipaddress.ip_address(ip)
        config["public_ips"] = ips
    if "--hostname" in options:
        config["hostname"] = options["--hostname"]
    if "--announce-wss-port" in options:
        config["announce_wss_port"] = int(options["--announce-wss-port"])
    write_config(path, config)


def serve(path):
    config = read_config(path)
    log("starts.log", json.dumps(config))
    websockets = {"ws_port": 9000, "wss_port": config["announce_wss_port"] or None}
    host = {
        "data": {"ip_address": config["public_ips"], "hostname": config["hostname"] or None, "keys": {}},
        "signature": "stub",
    }
    routes = {
        "/api/v1/gateway/client-interfaces/mixnet-websockets": websockets,
        "/api/v1/host-information": host,
    }

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            body = routes.get(self.path)
            if body is None:
                self.send_error(404)
                return
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    class DualStackServer(ThreadingHTTPServer):
        address_family = socket.AF_INET6

        def server_bind(self):
            self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
            super().server_bind()

    DualStackServer(("::", 8080), Handler).serve_forever()


def main():
    args = sys.argv[1:]
    log("calls.log", " ".join(args))
    if not args or args[0] != "run":
        print("nym-node stub: only `run` is supported", file=sys.stderr)
        return 2
    options, flags = parse(args[1:])
    path = config_path(options)
    if path is None:
        print("nym-node stub: --id and --config-file (or NYMNODE_ID and NYMNODE_CONFIG) together", file=sys.stderr)
        return 2
    # nym-node initialises a missing config only from an id: a config file alone is MissingInitArg
    if not path.exists() and (options.get("--config-file") or os.environ.get("NYMNODE_CONFIG")):
        print(f"nym-node stub: no config at {path}, and no id to create one", file=sys.stderr)
        return 1
    if "--init-only" in flags:
        init(path, options)
        return 0
    serve(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
