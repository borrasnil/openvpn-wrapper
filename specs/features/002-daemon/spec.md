# Spec: Daemon

- **ID**: 002-daemon
- **Status**: implemented
- **Last updated**: 2026-12-15

## Summary

Replace the stub in `src/daemon.rs`. The daemon binds the Unix socket, serves
newline-delimited JSON requests one state change at a time, holds credentials
and the OpenVPN child in memory, and owns the child process lifecycle. The
CLI in `src/main.rs` gains only the spawn wiring the daemon needs: tracing, a
verbosity flag, sudo spawn, and passing socket and config paths at spawn.
CLI user commands stay placeholders for a later feature.

## Problem and motivation

`daemon::run` sleeps for 10 seconds and exits without binding the socket, so
`connect_or_spawn` can never reach a daemon. Without a serving daemon there
is no place for credentials, the OpenVPN child, or connection state to live.

## User stories

- As a user, I want one daemon to hold my credentials and OpenVPN child, so CLI commands stay short-lived clients.
- As a user, I want `stop` to close OpenVPN cleanly, so connection settings revert before the next connect.

## Behavior

Daemon server:

- Remove a stale socket file at the socket path before binding. A stale file is one that no process accepts connections on. If a live daemon accepts connections, fail instead of removing its socket.
- Bind the Unix socket and set its file mode to `0o666`. The socket dir stays user-owned with mode `0o700`, so only that user and root can reach the dir. The wider socket mode lets the normal-user CLI connect to a socket bound by the elevated daemon.
- Accept connections until SIGTERM or SIGINT. On either signal, stop the OpenVPN child cleanly, remove the socket file, and exit.
- Serve each connection as newline-delimited serde JSON. Read one request per line, write one response per line, and keep the connection open for further lines.
- Handle requests from concurrent connections serially. One request at a time changes daemon state.

Requests:

- `auth`: store the credentials in memory, replacing any previous pair. Reply `ok`.
- `connect`: fail with an error and keep state unchanged when a connection is already running, when no credentials are stored, or when the config path does not exist. On success, reply need-auth for missing credentials, an error string for the other cases. Start the `openvpn` binary found on PATH with `--config <path>`, stdin null, stdout and stderr captured. When the config has a bare `auth-user-pass` directive, write the stored credentials to a mode `0o600` auth file beside the socket and pass it with `--auth-user-pass`. Delete the auth file when the child stops or exits. Missing `up` or `down` script paths in the config are replaced with a generated no-op fallback script in a sanitized config copy passed to OpenVPN (mechanism corrected by `specs/features/008-openbsd-resolvconf-updown/spec.md`: OpenVPN's parser aborts on the first missing `--up` script before CLI overrides are seen). Watch the child for a 1 second startup grace. A child that exits inside the grace fails the request with its captured output tail instead of a false success.
- `start`: same rules as `connect`, with the config picked by the daemon. Create the config dir if missing, consider only `.ovpn` files in it, and pick one at random. Fail with an error when no `.ovpn` file exists.
- `stop`: send SIGTERM to the OpenVPN child, wait up to 5 seconds for it to exit, then SIGKILL if it is still running. Clear child and config. Reply `ok` also when no child is running.
- `status`: discard a child that has already exited, then report connected, the config path, and the child pid when connected.
- `kill`: reply `ok`, then run the same graceful shutdown as SIGTERM and SIGINT. Added by `specs/features/006-kill-daemon/spec.md`.

Spawn wiring in the CLI:

- The CLI runs as the normal user. When it spawns the daemon, it re-executes the daemon through `sudo` with the socket path and the config dir as arguments, so only the daemon runs elevated.
- A global `-v` and `--verbose` flag enables debug tracing in the CLI.
- Tracing is initialised once in `main` for both processes only when debug builds, the `-v` flag, or a `RUST_LOG` filter turn it on. Otherwise no subscriber is installed.
- When tracing is on, the CLI traces the final error once where `main` handles it. When tracing is off, `main` prints one plain `error: <message>` line to stderr instead. Errors returned by the daemon in responses are the CLI client feature's job to report when that feature sends requests.

### Edge cases and failure modes

- Malformed JSON line: reply with an error response and keep the connection open for the next line.
- Empty line: skip it without a reply.
- Child exits on its own: the next request that checks state discards it. `status` then reports not connected.
- Child ignores SIGTERM: SIGKILL after the 5 second wait.
- `openvpn` not found on PATH: reply with an error and keep no child state.
- Credentials: never logged, never printed, never included in tracing fields or error strings.

## Acceptance criteria

- **AC-1**: Given a stale socket file at the socket path, when the daemon starts, then it removes the file, binds the socket, and answers requests.
- **AC-2**: Given a valid JSON request line, when the daemon handles it, then it writes exactly one JSON response line and keeps the connection open.
- **AC-3**: Given malformed JSON, when the daemon reads it, then it replies with an error response and still answers the next valid request on the same connection.
- **AC-4**: Given `auth`, when the daemon handles it, then `status` still reports disconnected and no credentials are logged or returned.
- **AC-5**: Given no stored credentials, when `connect` runs, then the reply is need-auth and no child starts.
- **AC-6**: Given stored credentials and a missing config path, when `connect` runs, then the reply is an error and no child starts.
- **AC-7**: Given stored credentials and an existing config, when `connect` runs, then one child starts with that config, `status` reports connected with its pid, and a second `connect` returns an error while the first child keeps running.
- **AC-8**: Given `.ovpn` files in the config dir, when `start` runs with stored credentials, then the child starts with one of those files. Given a missing config dir, when `start` runs, then the dir is created and the reply is an error.
- **AC-9**: Given a running child, when `stop` runs, then the child gets SIGTERM and exits, `status` reports disconnected, and a second `stop` still replies `ok`.
- **AC-10**: Given a child that exits on its own, when `status` runs, then it reports disconnected with no pid.
- **AC-11**: Given SIGTERM to the daemon, when it lands, then the child is stopped, the socket file is removed, and the daemon exits.

## Non-goals

- CLI user commands sending requests. `auth`, `connect`, `start`, `stop`, and `status` in `src/main.rs` stay placeholder prints.
- Hidden password prompting in the CLI. That belongs to the CLI client feature.
- Reading OpenVPN output, detecting its auth prompts, or logging child output.
- Daemon idle timeout or exit on `stop`. The daemon runs until killed or a terminating signal.

## Constraints

- Decisions recorded 2026-12-15 before implementation: full daemon scope, credentials passed through a private auth file, child output captured for startup failures, `connect_or_spawn` spawns through sudo in this feature, socket path and config dir are passed to `__daemon` at spawn, stop uses SIGTERM with a 5 second wait then SIGKILL, SIGTERM and SIGINT clean up gracefully, stale socket files are removed after checking that no live daemon accepts connections.
- Tracing deviation from `specs/rules/code.md` section 3 instrument guidance: the user asked on 2026-12-15 for tracing on many functions for a clear runtime view. Instrument entry points, request handling, spawn, and connect paths. Always skip credential-bearing arguments so passwords never enter traces.
- New crates approved by the user on 2026-12-15 for tracing: `tracing` 0.1.45 with default features and `tracing-subscriber` 0.3.24 with the `env-filter` feature. Needed because code rules require structured tracing and user-visible debug mode. No current crate provides logging. Compile weight is moderate. Gain is debuggability of CLI and daemon paths.
- Feature additions to existing crates in this feature: `tokio` gained `fs`, `io-util`, `signal`, and `sync`. `nix` gained `signal`. Adding features to existing approved crates needs no separate crate approval.
- Unix platforms only in this feature: OpenBSD, Linux, macOS. Socket mode and signal handling use Unix APIs.
- Credentials zeroize on drop through the existing `Creds` type. Replacing credentials drops the old pair.

## Open questions

None. All questions for this feature were asked and answered on 2026-12-15.

## Post-implementation fixes

Recorded 2026-12-15 after real ProtonVPN config testing:

- Child stdin credential feeding does not work with OpenVPN 2.7. Without a TTY it exits fatally with `can't ask for 'Enter Auth Username:'`, which the CLI surfaced as a false `Connected.` followed by disconnected status. Replaced with the private auth file flow in Behavior above.
- Child stdout and stderr are now captured, bounded to the last 50 lines. A 1 second startup grace turns immediate child exits into request errors carrying the output tail.
- Missing `up` or `down` scripts referenced by a config are replaced with a generated no-op fallback script at `<config_dir>/scripts/openvpn-fallback.sh`, passed as CLI overrides. No config shipped in the test Downloads folder referenced any script. Plugin references are out of scope for the fallback.
- Correction 2026-12-17 (008): the CLI-override form above never survived a real OpenVPN binary — its parser verifies each `--up` script when parsed and aborts on the first missing one. Substitution now rewrites the targeted lines in a sanitized config copy (mode `0o600` beside the socket, deleted with child state) and appends `--script-security 2`. See `specs/features/008-openbsd-resolvconf-updown/spec.md` H3.
- The CLI creates the config dir as the CLI user with mode `0o700` on startup. Before this fix the daemon created it as root on `start`, leaving it root-owned and unwritable for adding config files.
- Daemon survival hardening: an `accept()` error no longer exits the daemon. It logs a warning, waits 100 ms, and keeps accepting. Child `try_wait` errors during startup grace and stop now kill and reap the child before returning, instead of dropping it untracked. Verified survival across abrupt client disconnects, child SIGKILL, SIGHUP to pid and process group, rapid reconnect cycles, and launcher exit. A running daemon keeps the binary it was started with. Restart it after upgrading the binary, because the CLI reuses any daemon that answers the socket.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [x] Every acceptance criterion has a test. Tests reference the AC ID.
- [x] Quality gates pass for touched code. See `specs/rules/code.md`. Known deviations outside the touched area stay listed in `specs/rules/architecture.md`.

> Last modified: Thu Dec 17 11:51:41 CET 2026
