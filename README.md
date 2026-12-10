# VPN Wrapper
A CLI VPN handler that uses openvpn (.ovpn) config files.

# WIP

## Usage

- Auth          : Asks the user via stdin for a username and password, this gets stored in memory.
- Connect       : Pass a .opvn path and connect using it.
- Start         : Connects using a random config file.
- Stop          : Stops the current VPN connection.
- Status        : Displays what config is being used + some other data.

## Installation
```bash
cargo install --path .
```

## How it works
The work is splited into two modules.
- The CLI app
- A POSIX daemon 

When the CLI app is used it checks if the daemon is running. If that
is not the case it creates the process and asks the user for credentials.

The daemon holds the pid of openvpn and the credentials in memory.
When the user executes the stop command it kills the child process
closing the connection. Then it waits for a Start/Connect to
create a new child again.

So the CLI is really only a way to comunicate with the daemon.

