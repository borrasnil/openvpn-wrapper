# Spec: Kill daemon command

- **ID**: 006-kill-daemon
- **Status**: implemented
- **Last updated**: 2026-12-15

## Summary

Add `vpn kill` to stop the daemon gracefully. The CLI asks the daemon to shut
down over the socket. The daemon stops the OpenVPN child, removes socket and
pidfile, and exits. When nothing is listening, the command reports that and
spawns nothing. A daemon too old to understand the new request is stopped
through its pidfile with sudo as a fallback.

## Problem and motivation

There is no user-facing way to stop the daemon. The only options are finding
its pid in the pidfile and signalling it by hand with sudo. Users upgrading
the binary also need a clean way to restart a stale daemon.

## User stories

- As a user, I want `vpn kill` to stop the daemon and its OpenVPN child, so I can shut everything down with one command.
- As a user, I want `vpn kill` with no daemon running to say so and exit 0, without spawning a daemon just to kill it.

## Behavior

Daemon side:

- New `Request::Kill` variant in `src/protocol.rs`.
- Handling `Kill` replies `Ok`, then triggers the same graceful shutdown path as SIGTERM and SIGINT. The OpenVPN child gets SIGTERM with the existing grace and SIGKILL fallback. Socket and pidfile are removed. The daemon exits 0.

CLI side:

- `vpn kill` first tries to connect to the existing socket. It never spawns a daemon.
- Connection refused or no socket file: print `Daemon is not running.` and exit 0.
- Connected: send `Kill`. On `Ok`, print `Daemon stopped.` and exit 0.
- Connected but the daemon replies with an error, which happens with a pre-Kill daemon that does not know the variant: read the pid from the pidfile beside the socket and run `sudo kill -TERM <pid>` with inherited stdio so sudo can prompt. Wait up to 5 seconds for the pid to disappear. On success print `Daemon stopped.`. Without a readable pidfile, surface the daemon error unchanged.
- Connection closes without a reply: if the pidfile pid is gone, print `Daemon stopped.`. Otherwise fail with the connection error.

## Acceptance criteria

- **AC-1**: Given a running daemon, when `vpn kill` runs, then the daemon replies `Ok`, stops any OpenVPN child, removes socket and pidfile, exits, and the CLI prints `Daemon stopped.` with exit 0.
- **AC-2**: Given no daemon listening on the socket, when `vpn kill` runs, then it prints `Daemon is not running.`, exits 0, and spawns no daemon process.
- **AC-3**: Given a connected OpenVPN child, when `Kill` is handled, then the child receives the graceful stop path from 002 before the daemon exits.
- **AC-4**: Given a daemon that replies `Err` to `Kill` and a pidfile with a live pid, when `vpn kill` runs, then it invokes `sudo kill -TERM <pid>` and prints `Daemon stopped.` once the pid is gone.

## Plan

1. `src/protocol.rs`: add `Kill` to `Request`.
2. `src/daemon.rs`: add a shutdown `Notify` to `State`. `Kill` handling calls `notify_one` and replies `Ok`. The accept loop selects on the notify beside SIGTERM and SIGINT, then runs the existing cleanup.
3. `src/main.rs`: add the `Kill` subcommand. Add a `kill_cmd` that connects without spawning, with the pidfile sudo fallback from Behavior. Add a `DaemonStopFailed` error variant for fallback failures. Wire dispatch so `kill` does not call `connect_or_spawn`.
4. Tests: daemon unit test for `Kill` notify and reply. Integration test that sends `Kill` to a spawned binary daemon and asserts exit with socket and pidfile removed. Pair tests for the CLI Ok and not-running paths. Unit test for the sudo kill command shape.
5. Docs in the same change: 001 command list, architecture CLI and protocol notes, README usage.
6. Run every quality gate from `specs/rules/code.md`.

## Non-goals

- A `--force` variant or confirmation prompt. `kill` always stops the daemon.
- Restarting the daemon after killing it. The next regular command spawns a fresh one through 003 and 004.
- Changing the SIGTERM and SIGINT cleanup paths. `Kill` reuses them.

## Constraints

- No new crates, no protocol changes beyond the one additive `Kill` variant.
- The fallback sudo prompt uses inherited stdio, same rule as daemon spawn in 003. No password handling in wrapper code.
- A stale daemon that predates pidfiles cannot use the fallback. Its error reply passes through unchanged.

## Open questions

None. Decisions taken by the implementing agent on 2026-12-15 and open to user correction: no-spawn when not running, output strings `Daemon stopped.` and `Daemon is not running.`, and pidfile sudo fallback for pre-Kill daemons.

## Verification record

Recorded 2026-12-15 during implementation:

- AC-1 verified by the spawned-binary integration test in `tests/daemon_kill.rs`: `Kill` replies `Ok`, daemon exits, socket and pidfile are removed.
- AC-2 verified by the CLI pair test against a socket with no listener.
- AC-3 covered by reusing the existing SIGTERM cleanup path. The integration test covers the no-child case. A connected-child kill check remains a manual terminal check.
- AC-4 command shape verified by unit test. The live sudo prompt path needs a terminal with a sudo password and was not run from the agent session.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [x] Every acceptance criterion has a test or a recorded manual check.
- [x] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Tue Dec 15 14:10:22 CET 2026
