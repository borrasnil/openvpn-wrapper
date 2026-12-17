# Spec: Fix socket connection

- **ID**: 003-socket-connection
- **Status**: implemented
- **Last updated**: 2026-12-15

## Summary

Every real CLI run fails with `error: failed to connect to socket` before any
command does anything. Diagnosis on 2026-12-15 shows the daemon never starts:
the CLI spawns it through sudo from a detached, stdio-null child, so sudo can
never prompt for its password. This plan fixes the spawn path so sudo prompts
on the terminal, the daemon detaches itself after sudo hands it control, and
the CLI waits for the socket while sudo is still running.

## Problem and motivation

`connect_or_spawn` in `src/main.rs` spawns `sudo <exe> __daemon ...` with:

- stdin, stdout, and stderr set to null
- a `pre_exec` hook that calls `setsid` in the child before exec

`setsid` removes the controlling terminal. sudo then refuses to prompt:

```text
sudo: a terminal is required to read the password; either use the -S option
to read from standard input or configure an askpass helper
sudo: a password is required
```

That message is invisible in the real spawn because stderr is null. sudo
exits, the daemon never runs, no socket file appears, and the CLI retries for
2 seconds before printing the generic socket error. The daemon itself is
healthy. Manual direct runs of `__daemon` bind and serve correctly, and
`src/daemon.rs` tests pass.

Secondary defects found during diagnosis:

- The CLI discards the spawned child handle. It never learns that sudo
  exited, so every spawn failure looks identical and takes the full retry
  window.
- The 2 second retry window is shorter than a human needs to type a sudo
  password, so even a promptable spawn could outlive the retry loop.
- Socket path and client permissions are not the problem. The CLI computes
  the path and passes it as an argument, the socket dir is user-owned with
  mode `0o700`, and the daemon sets the socket file mode to `0o666`.

## User stories

- As a user, I want the first `vpn` command to ask for my sudo password in the terminal, so the daemon can start elevated.
- As a user, I want a wrong password to fail fast with a clear message, so I am not left guessing.
- As a user, I want later commands to reuse the running daemon with no password prompt.

## Behavior

First run, no daemon:

1. The CLI tries the socket, fails, and spawns `sudo <exe> __daemon <sock> <config_dir>` with stdio inherited from the terminal and no `setsid` in the CLI child.
2. sudo prompts for the password on the terminal and, on success, execs the daemon as root in the same session.
3. The daemon process detaches itself first thing: it calls `setsid`, then redirects its stdin, stdout, and stderr to `/dev/null`. A failed `setsid` is logged while stdio is still attached, then the daemon redirects stdio and keeps serving.
4. The CLI polls the socket every 50 ms while the sudo child is alive, up to a 60 second cap for password typing. A successful connect returns the stream.
5. Because the daemon detached its own session, it survives CLI exit and terminal close.

Later runs:

1. The CLI connects to the running elevated daemon over the existing socket.
2. No sudo runs and no password is promptable or needed.
3. The command proceeds past connection. CLI request handling is still the next feature, so placeholder output remains.

Failure cases:

- Wrong password, sudo missing, or daemon exits before binding: the CLI notices the spawn child exit, stops retrying at once, and prints one plain error in the form `error: failed to start daemon`. sudo's own message stays visible on the inherited stderr.
- sudo still running at the 60 second cap: stop retrying and print the same plain error. A daemon that binds later will serve the next run.
- Direct `__daemon` runs for development and tests keep working. Detach runs there too, so manual foreground daemon logs go to `/dev/null` after startup. Use `-v` tracing output before detach only for startup failures, and the socket responses for request debugging.

## Acceptance criteria

- **AC-1**: Given no daemon running, when a CLI command runs in a terminal, then sudo prompts on that terminal, a correct password starts the elevated daemon, and the CLI connects and proceeds.
- **AC-2**: Given a wrong or cancelled sudo password, when the CLI spawns the daemon, then the CLI exits non-zero promptly after the sudo child exits, prints `error: failed to start daemon`, and leaves no socket file and no daemon process.
- **AC-3**: Given a daemon already running from an earlier command, when a CLI command runs, then it connects with no sudo prompt and no new daemon process.
- **AC-4**: Given the daemon started by the CLI, when the CLI exits, then the daemon keeps running and still accepts socket connections.
- **AC-5**: Given a direct `__daemon` run, when SIGTERM lands, then existing cleanup removes the socket file and exits 0. Existing daemon tests keep passing.

## Plan

1. `src/main.rs`: remove the `pre_exec` `setsid` block and the `unsafe` import use. Spawn sudo with inherited stdio. Keep the spawned `Child` handle.
2. `src/main.rs`: rewrite the retry loop in `connect_or_spawn`. Poll the socket every 50 ms. Poll the child with `try_wait` each round. Return the stream on connect. Break to a spawn failure as soon as the child exits. Cap the whole wait at 60 seconds while the child lives.
3. `src/error.rs`: add a `DaemonSpawnFailed` variant with message `failed to start daemon`. Return it from `connect_or_spawn` when the child exits early or the cap passes. Trace the child exit status at error level inside `connect_or_spawn` so `-v` runs show it.
4. `src/daemon.rs`: add a `detach` step run at the start of the `__daemon` path in `main`. Call `nix::unistd::setsid`. Warn on failure while stdio is attached. Open `/dev/null` for read and write, then use `nix::unistd::dup2_stdin`, `dup2_stdout`, and `dup2_stderr` to redirect all three stdio streams. Continue serving on any detach failure.
5. `src/main.rs`: factor the sudo command construction into a small helper so a unit test can assert the program and arguments without running sudo.
6. Tests: unit test the spawn command shape. Keep all existing daemon and signal tests green. No automated test can type a real sudo password, so AC-1 to AC-4 need one manual terminal run each before this spec closes.
7. Docs in the same change: update `specs/features/001-vpn-wrapper/spec.md` current state, remove the sudo prompting bullet from `specs/rules/architecture.md` section 7, and note daemon-side detach there.
8. Run every quality gate from `specs/rules/code.md`.

## Non-goals

- CLI commands sending requests, prompting for VPN credentials, or printing responses. That is the next feature after this fix.
- Reading the sudo password in wrapper code, piping it with `sudo -S`, or configuring an askpass helper.
- Changing the user's sudoers file, including NOPASSWD rules or timestamp settings.
- Daemon pidfiles or lock files. The socket itself is the liveness check.

## Constraints

- Only the daemon runs elevated, as decided in `specs/features/001-vpn-wrapper/spec.md`. The CLI stays the normal user.
- No new crates. `nix` already provides `setsid` and the `dup2` helpers.
- The `unsafe` `pre_exec` block goes away. Daemon detach uses safe calls in the daemon process itself.
- Platforms stay OpenBSD, Linux, and macOS, with `sudo` assumed present. A missing `sudo` binary surfaces as the spawn failure error path, not a panic.

## Open questions

None. The user said proceed on 2026-12-15, confirming the plan defaults: 60 second cap for password typing, `sudo` everywhere including OpenBSD, and the plain error wording `failed to start daemon`.

## Remaining work after this fix

- CLI client feature: send `Request` lines, read `Response` lines, implement `auth` with hidden password input (new crate needs approval), print daemon responses and errors in plain form, and trace daemon errors in the CLI when tracing is on.
- Remove the placeholder command prints in `src/main.rs` once the client sends real requests.
- `status` output polish once responses reach the terminal.

## Verification record

Recorded 2026-12-15 during implementation:

- AC-2 verified: with no daemon running, release `vpn status` shows sudo's own terminal message on inherited stderr, then `error: failed to start daemon`, exits 1 in under a second, and leaves no socket or daemon.
- AC-3 and AC-4 verified with a directly started daemon on the real socket path: two CLI runs connected with no sudo prompt, the daemon survived the first CLI exit, and it still answered a raw status request after the second run.
- AC-5 verified by the existing test suite, including the SIGTERM integration test.
- AC-1 not yet verified: entering a correct sudo password needs the user's real terminal. The spawn shape is unit tested, and the failure path proves sudo now runs attached to the terminal instead of detached with null stdio.
- Superseded detach detail: the direct `setsid` step in Behavior item 3 failed with EPERM under sudo in real terminal use. `specs/features/004-daemon-detach/spec.md` replaces it with fork-before-setsid daemonize. The sudo prompt and CLI wait behaviour above stays.

- Update 2026-12-17: supersedes the "`sudo` everywhere including OpenBSD" decision above, which stays as historical record. Reported failure: a doas-only OpenBSD machine (`/usr/bin/doas`, no `sudo`; `openvpn` present at `/usr/local/sbin/openvpn`) failed every command at start with `ERROR: io error: No such file or directory`. Cause: the hardcoded `sudo` spawn propagated a bare spawn ENOENT. Fix: elevation lookup prefers `doas` on OpenBSD and `sudo` elsewhere, falling back to the other when present; no elevation program returns `Error::ElevationNotFound`, a missing `openvpn` returns `Error::OpenVpnNotFound`, and config/socket dir creation failures return `Error::IoAt` naming the path. Manual verification on OpenBSD hardware is still pending.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [ ] Every acceptance criterion has a test or a recorded manual terminal check. AC-1 waits for one manual terminal run by the user.
- [x] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Thu Dec 17 11:24:09 CET 2026
