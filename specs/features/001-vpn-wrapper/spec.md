# Spec: VPN Wrapper baseline

- **ID**: 001-vpn-wrapper
- **Status**: draft
- **Last updated**: 2026-12-15

## Summary

Baseline spec for VPN Wrapper, a Rust CLI for OpenVPN `.ovpn` config files.
This spec records the design from the project README and the current code
skeleton, so later features build on one shared definition. Implementation
is partial. The daemon serves the socket and manages the OpenVPN child,
see `specs/features/002-daemon/spec.md`. The CLI parses commands, spawns
the daemon through sudo, connects to its socket, and sends requests for
every user command. See `specs/features/005-cli-client/spec.md`.

## Problem and motivation

Running OpenVPN by hand means picking a config file, entering credentials,
and tracking the process for every connection. VPN Wrapper keeps one daemon
that holds credentials in memory and runs the OpenVPN child process. The CLI
sends commands to the daemon over a Unix socket, so the user manages the
connection through short commands instead of managing processes by hand.

## User stories

- As a user, I want to give the daemon my username and password once, so later connections reuse them from memory.
- As a user, I want to connect with a specific `.ovpn` path, so I choose the exact server config.
- As a user, I want to connect with a random config from my config dir, so I do not need to pick one each time.
- As a user, I want to stop the current connection without stopping the daemon, so the next start is fast.
- As a user, I want to see which config is in use and the OpenVPN pid, so I can confirm the real connection state.

## Behavior

The same binary runs two processes. The CLI is short-lived. The daemon is
detached and survives CLI exit. The daemon holds credentials and the OpenVPN
child in memory. The CLI is only a way to communicate with the daemon.

Commands:

- `auth`: ask the user on stdin for a username and password. Password input is hidden. Store them in the daemon. This is the only command that prompts for credentials.
- `connect <path>`: start OpenVPN with the path the user passes. The user can pass the config they want.
- `start`: pick a random `.ovpn` file from the config dir and connect with it. Create the config dir first if it is missing. The difference between `connect` and `start` is that `start` uses a random config.
- `stop`: kill the OpenVPN child process. The daemon stays alive and waits for the next `start` or `connect`.
- `status`: report the connection state, namely connected or not, the config in use, and the OpenVPN pid when known.
- `kill`: ask the daemon to shut down gracefully, stopping any OpenVPN child first. Spawns nothing when no daemon is running. See `specs/features/006-kill-daemon/spec.md`.

OpenVPN execution:

- The wrapper finds the `openvpn` binary by PATH lookup.
- Elevated privileges are required to run OpenVPN. The user runs `vpn` normally. When the CLI spawns the daemon, it re-executes the daemon through sudo, so only the daemon runs elevated.

Credentials:

- The daemon passes the stored username and password to the OpenVPN child through a private auth file beside the socket, mode `0o600`, deleted when the child stops or exits. OpenVPN refuses credential prompts over a stdin pipe without a TTY, so stdin feeding does not work.
- `connect` and `start` never prompt. If the daemon holds no credentials, it replies need-auth and starts no child. The user runs `auth` first.

Daemon lifecycle:

- On each CLI run, the CLI tries to connect to the daemon socket.
- If the connect succeeds, a daemon is already running. The CLI uses it and spawns nothing.
- If the connect fails, the CLI spawns the same binary with the hidden `__daemon` command through sudo with stdio inherited. The daemon forks before its runtime starts, detaches in the fork child, and serves in its own session.
- After spawning, the CLI retries the socket connect every 50 ms while the sudo child lives, up to 60 seconds. If the spawn child exits before the socket accepts, the CLI fails at once with a start-daemon error.
- The daemon runs until it is killed or receives a terminating signal. It does not exit on `stop` and has no idle timeout.
- Several CLIs can talk to one daemon at the same time. The daemon handles state-changing requests one at a time, in order.

Wire protocol:

- Requests and responses use serde. Encoding is JSON. Framing is newline-delimited: one JSON object per line, request then response, on a persistent connection.

### Edge cases and failure modes

- Config dir missing or unreadable at CLI startup: fail with a clear error. Current code panics through `.expect()`. That is a known deviation to fix.
- Runtime dir unavailable: the socket path falls back to a per-user path under `/tmp`.
- Socket directory creation fails: fail instead of continuing silently. Current code discards the creation result.
- Given config path does not exist: report a config-not-found error and start no child process. The `ConfigNotFound` error variant exists and is not used yet.
- `connect` or `start` while a connection is already running: return an error and keep the current connection and child process unchanged.
- `stop` when no connection is running: succeed as a no-op and report that nothing is connected.
- `connect` or `start` with no credentials stored in the daemon: reply need-auth, start no child, and prompt for nothing. The user runs `auth` first.
- `start` with a missing config dir: create the dir, then fail with a no-configs error because the new dir holds no `.ovpn` files.

### Current implementation state

| Area | State |
| --- | --- |
| CLI parsing with clap | Done in `src/main.rs`. Commands are `auth`, `connect`, `start`, `stop`, `status`, plus hidden `__daemon` |
| Daemon spawn | Done in `connect_or_spawn` per `specs/features/003-socket-connection/spec.md` and `specs/features/004-daemon-detach/spec.md`. Spawns through sudo with inherited stdio so sudo can prompt, polls the socket while the sudo child lives, and the daemon forks then detaches itself in the child. It writes a pidfile beside the socket |
| Config dir | XDG-style on every platform: `$XDG_CONFIG_HOME/openvpn-wrapper` when `XDG_CONFIG_HOME` is absolute, otherwise `$HOME/.config/openvpn-wrapper`. The CLI resolves it, migrates the legacy macOS Library folder by rename when the new folder is missing, creates it as the CLI user with mode `0o700`, and passes it to the daemon at spawn. The daemon lists `.ovpn` files there for `start` |
| Socket path | Built from `dirs::runtime_dir()/openvpn-wrapper` or a per-user `/tmp/openvpn-wrapper-<uid>` fallback. Passed to the daemon at spawn |
| Wire protocol | Serde JSON, newline-delimited, persistent connection. The daemon serves it. The CLI does not send requests yet |
| Daemon server | Done in `src/daemon.rs`, see `specs/features/002-daemon/spec.md`. Binds the socket, handles requests serially, cleans up on SIGTERM and SIGINT |
| Commands | Done per `specs/features/005-cli-client/spec.md`. `auth` prompts with hidden password, `connect` absolutizes the path and prints only the status output on success, `start` prints only the status output on success, `stop` checks status first, `status` prints plain lines, `kill` stops the daemon |
| Credentials | `Creds` with zeroize on drop is stored by the daemon on `auth`. On `connect` and `start` the daemon writes them to a mode `0o600` auth file beside the socket and passes it with `--auth-user-pass` when the config asks for credentials. The file is deleted on stop, reap, and shutdown |
| OpenVPN child | Started by the daemon with `--config <path>`, found on PATH, stdin null, stdout and stderr captured for startup failures. A 1 second startup grace reports immediate exits as errors with the child output tail. Missing `up` or `down` scripts from the config are replaced with a generated no-op fallback script. `stop` sends SIGTERM |
| Tests | Daemon unit tests in `src/daemon.rs` and a signal integration test in `tests/daemon_signal.rs` |

## Acceptance criteria

These criteria describe the finished baseline. The daemon side is done by `specs/features/002-daemon/spec.md`, spawn and detach fixes by 003 and 004, and the CLI client by 005. A real OpenVPN connection smoke test with a user config is still outstanding.

- **AC-1**: Given no daemon is running, when any CLI command runs, then the CLI spawns one detached daemon and the command reaches it over the Unix socket.
- **AC-2**: Given a daemon is already running, when a CLI command runs, then the CLI reuses that daemon and spawns no second daemon.
- **AC-3**: Given a username and password entered through `auth`, when the command completes, then the daemon holds them in memory and neither value appears in CLI output or logs.
- **AC-4**: Given a valid `.ovpn` path, when `connect <path>` runs with credentials stored, then the daemon starts one OpenVPN child process using that config.
- **AC-5**: Given `.ovpn` files in the config dir, when `start` runs with credentials stored, then the daemon starts one OpenVPN child process using one of those `.ovpn` files, found by PATH lookup of the `openvpn` binary.
- **AC-6**: Given a running OpenVPN child, when `stop` runs, then the daemon kills the child, the connection closes, and the daemon stays alive for the next `start` or `connect`.
- **AC-7**: Given a connection state in the daemon, when `status` runs, then the output reports connected or not, the config in use, and the OpenVPN pid when a child is running.
- **AC-8**: Given a config path that does not exist, when `connect <path>` runs, then the CLI reports an error and no OpenVPN child is started.
- **AC-9**: Given a daemon that never accepts a socket connection, when the CLI spawns it, then the CLI fails with a socket connection error after the retry limit instead of hanging.
- **AC-10**: Given a running connection, when `connect` or `start` runs, then it returns an error and the current child process keeps running unchanged.
- **AC-11**: Given no running connection, when `stop` runs, then it exits successfully as a no-op.
- **AC-12**: Given no credentials stored in the daemon, when `connect` or `start` runs, then the daemon replies need-auth, no child starts, and the CLI prompts for nothing.
- **AC-13**: Given a missing config dir, when `start` runs, then the wrapper creates the config dir and fails with a no-configs error instead of picking a config.

## Non-goals

- Installing OpenVPN for the user.
- Creating or editing `.ovpn` config files.
- Saving credentials to disk as wrapper state, or restoring them after a daemon restart.
- A GUI or a system service installed outside the per-user daemon started by the CLI.

## Constraints

- OpenBSD, Linux, and macOS only. No Windows. Platform-specific code is acceptable where these systems differ, for example in runtime dir paths. The design uses Unix sockets, `setsid`, per-user runtime paths, and the `nix` crate.
- One binary named `vpn`, binary-only for now. The daemon is the same binary under the hidden `__daemon` command.
- Credentials stay in daemon memory. Never print or log them. Credential types zeroize on drop. The daemon passes them to the OpenVPN child through a private auth file deleted on child exit.
- Hidden password input may need a new crate. That needs user approval under `specs/rules/dependencies.md` before any feature adds it.
- Known code-rule deviations get fixed area by area, inside the feature that touches the area. No dedicated cleanup feature runs first.
- The socket directory is per-user with mode `0o700`.
- Existing dependencies are recorded in `specs/rules/dependencies.md` under Current dependencies. No new crate is approved by the baseline. Follow `specs/rules/dependencies.md` for each addition.
- Code must follow `specs/rules/code.md`. Known deviations in the migrated skeleton are listed in `specs/rules/architecture.md` section 7, and quality gates do not pass yet.

## Decisions

Recorded from the user on 2026-12-15, before any feature work:

- Credentials reach OpenVPN through a private auth file. Child stdin feeding was tried first and fails on OpenVPN 2.7 without a TTY: `can't ask for 'Enter Auth Username:'`. Superseded after the 002 implementation. See the 002 verification record.
- Only `auth` prompts for credentials. Password input is hidden.
- `connect` or `start` while connected: error, keep the current connection.
- `stop` while idle: success, no-op.
- Daemon runs until killed or a terminating signal. No idle timeout, no exit on `stop`.
- Several CLIs may connect at once. The daemon serializes state-changing requests.
- Socket encoding is serde JSON. Framing is newline-delimited on a persistent connection.
- Platforms are OpenBSD, Linux, and macOS. No Windows. Platform-specific code is acceptable where needed.
- `connect` takes the config path the user passes. `start` picks a random `.ovpn` file from the config dir, using the config dir code that already exists. A missing config dir gets created.
- The `openvpn` binary is found by PATH lookup.
- Elevated privileges are required for OpenVPN. The CLI spawns the daemon through sudo. Only the daemon runs elevated. The CLI runs as the normal user, so socket dir paths and permissions must let the CLI connect to a socket bound by the elevated daemon.
- The crate stays binary-only for now.
- Code-rule deviations get fixed area by area inside each feature.

## Open questions

None. All baseline questions were asked and answered on 2026-12-15.

## Definition of done

- [ ] Every open question is resolved.
- [ ] Status is `approved` before implementation starts.
- [ ] Every acceptance criterion has a test. Tests reference the AC ID.
- [ ] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Wed Dec 16 12:39:33 CET 2026
