# VPN Wrapper

A CLI VPN handler that uses OpenVPN (`.ovpn`) config files.

WIP. The daemon serves the Unix socket and manages the OpenVPN child
process. The CLI spawns the daemon through sudo and sends it requests for
every command. See `specs/features/001-vpn-wrapper/spec.md` for the
baseline spec and `specs/features/005-cli-client/spec.md` for the CLI
client. Add `-v` to any CLI command for debug tracing.

## Usage

- **Auth**: Asks for a username and a hidden password. Stored by the daemon and passed to OpenVPN through a private auth file while connected. Deleted on stop or exit. Prints `Credentials stored.`
- **Connect**: Pass a `.ovpn` path and connect using it. Prints `Connected.`
- **Start**: Connects using a random `.ovpn` file from the config dir. Prints `Connected using <config>.`
- **Stop**: Stops the current VPN connection. Prints `Stopped.`, or `Not connected.` when idle.
- **Status**: Prints connection state, config path, and pid when connected.
- **Kill**: Stops the daemon gracefully, including any running OpenVPN child. Prints `Daemon stopped.`, or `Daemon is not running.` when nothing is listening.

```sh
vpn auth
vpn connect /path/to/config.ovpn
vpn start
vpn stop
vpn status
vpn kill
```

## Installation

```sh
cargo install --path .
```

## How it works

The work is split into two processes from one binary:

- The CLI app
- A POSIX daemon, started by the CLI through the hidden `__daemon` command

When the CLI app is used it checks if the daemon is running. If that is not
the case it creates the process and asks the user for credentials.

The daemon holds the pid of OpenVPN and the credentials in memory. While a
child runs, credentials also live in a mode `0o600` auth file beside the
socket, deleted when the child stops or exits. When the user executes the
stop command it kills the child process, closing the connection. Then it
waits for a Start/Connect to create a new child again.

The CLI is only a way to communicate with the daemon over a Unix socket.

## Development

Specs and rules live in `specs/`. Read `specs/CONSTITUTION.md` and
`specs/rules/architecture.md` first. Quality gates are in
`specs/rules/code.md`.
