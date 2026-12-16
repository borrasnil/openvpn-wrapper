# VPN Wrapper

Connect to OpenVPN servers using `.ovpn` config files.

## Usage

```console
$ vpn --help
A openvpn config file wrapper

Usage: vpn [OPTIONS] <COMMAND>

Commands:
  auth
  connect
  start
  stop
  status
  kill
  help     Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose
      --color <COLOR>  [default: auto] [possible values: auto, always, never]
  -h, --help           Print help
  -V, --version        Print version
```

## Installation

```sh
cargo install --path .
```

## How it works

VPN Wrapper is one program with two parts:

- CLI tool that the user interacts with
- A daemon that handles the VPN

1. The CLI launches the daemon on the first command, running it with elevated privileges so OpenVPN can set up the tunnel.
2. The CLI interacts with the daemon over a local socket to run your commands. The daemon keeps the connection state and your credentials in memory, and runs or stops OpenVPN for you.
3. While connected, your credentials are also kept in a private temporary file that OpenVPN reads. The file is deleted when the connection ends.

Your config files live in `~/.config/openvpn-wrapper`: `start` picks one at random, and `connect` uses the file path you pass.

## Development

Specs and rules live in `specs/`. Read `specs/CONSTITUTION.md` and
`specs/rules/architecture.md` first. Quality gates are in
`specs/rules/code.md`.
