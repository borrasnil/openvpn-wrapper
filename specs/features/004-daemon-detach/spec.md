# Spec: Fix daemon detach (setsid EPERM)

- **ID**: 004-daemon-detach
- **Status**: implemented
- **Last updated**: 2026-12-15

## Summary

Reported 2026-12-15 from a real terminal run of `cargo run -- auth` on
macOS. sudo prompted and accepted the password, then the daemon printed
`setsid failed; continuing attached error=EPERM: Operation not permitted`,
the CLI printed its placeholder, and the shell prompt came back corrupted
with a lone `%` marker. The daemon stays attached to the terminal session,
so it does not survive properly and it interferes with the prompt. This
plan fixes daemon detach with the standard approach for this exact failure.
setsid fails with EPERM when the calling process is already a process group
leader, which is the state sudo leaves its command in. The fix is to fork
first, then call setsid in the child, which is no longer a group leader.

## Problem and motivation

`setsid` only works when the caller is not a process group leader. Under
sudo the daemon starts as a process group leader, so `daemon::detach`
always fails on this path, logs a warning to the still-attached terminal,
and continues serving in the user's terminal session and job process group.
Consequences visible in the report:

- The daemon cannot fully run as a detached daemon. It stays tied to the
  terminal session that launched it.
- Terminal output interleaves with the shell prompt. zsh shows a `%`
  partial-line marker and the prompt layout breaks.
- Closing the terminal or ending the session can kill the daemon with
  SIGHUP, because it never left the session.

The socket connection itself worked in the report. The CLI connected and
printed its placeholder. Detach is the broken step, not binding.

## Diagnosis evidence

From the user report on 2026-12-15:

```text
$ cargo run -- auth
Password:
2026-12-15T... WARN run{args=Cli { ... command: __Daemon { ... } }}:detach: vpn::daemon: setsid failed; continuing attached error=EPERM: Operation not permitted
Default path "/Users/kam/Library/Application Support/openvpn-wrapper"
%
```

`nix` 0.32 provides `fork` behind its already-enabled `process` feature,
and `setsid` plus the `dup2` stdio helpers are already in use. No new crate
is needed.

## User stories

- As a user, I want the first `vpn` command to prompt for sudo, start a daemon that fully detaches, and give me a clean terminal prompt back.
- As a user, I want the daemon to survive terminal close, so my VPN stays up.
- As a user, I want one obvious way to stop a manually started daemon, since Ctrl-C will no longer reach it after detach.

## Behavior

Daemon startup after this fix:

1. The CLI spawns the daemon through sudo with inherited stdio, as in 003. sudo prompts on the terminal and execs the daemon as root.
2. Before any tokio runtime starts, the daemon forks once. This happens synchronously at process start, in `main`, on the `__daemon` path only.
3. The fork child calls `setsid`. Its pid differs from the inherited process group id, so it is not a group leader and `setsid` succeeds. It then redirects stdin, stdout, and stderr to `/dev/null`, and ignores SIGHUP as a belt-and-braces fallback.
4. The fork parent waits until the socket accepts a connection, polling every 50 ms up to 10 seconds, checking with `waitpid` that the child has not exited. On socket-ready it exits 0. On child exit or timeout it exits 1. sudo therefore exits only after the socket is bound, so the CLI connect loop in 003 never races a dead sudo against a starting daemon.
5. The child builds the tokio runtime, binds the socket, writes its pid to a pidfile next to the socket, and serves requests as in 002. The parent probe succeeds as soon as the child has bound the socket.
6. On SIGTERM or SIGINT the daemon stops the OpenVPN child, removes the socket and pidfile, and exits 0, as in 002.

Terminal behaviour:

- No warning line in a normal successful run. The shell prompt returns clean, with no `%` marker and no interleaved daemon output, because the daemon holds no terminal stdio and belongs to no terminal session.
- Direct manual `__daemon` runs detach the same way. Ctrl-C in the launching terminal will not stop them. Stop them with SIGTERM to the pid in the pidfile.

## Acceptance criteria

- **AC-1**: Given a terminal run with no daemon running, when the correct sudo password is entered, then no `setsid failed` warning appears, the CLI connects, and the shell prompt returns clean with no `%` marker.
- **AC-2**: Given the daemon started by the CLI, when the CLI exits and then the terminal window closes, then the daemon keeps running and still accepts socket connections.
- **AC-3**: Given a running daemon, when SIGTERM is sent to the pid from the pidfile, then the daemon exits 0 and removes both socket and pidfile.
- **AC-4**: Given a direct `__daemon` run, when the socket accepts a connection, then the intermediate parent has exited 0 and the pidfile pid is a different, detached process that serves requests.
- **AC-5**: Given a daemon start failure before binding, when the fork child exits, then the parent exits non-zero promptly and the CLI reports `error: failed to start daemon` through the 003 path.

## Plan

1. Confirm on a real terminal before coding: run the current build, and from a second terminal record `ps -o pid,pgid,sid,tty,command` for the daemon. Expect pgid equal to pid, which proves the group-leader cause of EPERM.
2. Restructure `main`. Parse args in a plain `fn main` before any runtime. On the `__daemon` path, run the fork step synchronously. Replace the `#[tokio::main]` macro with a manual current-thread runtime built only in the processes that continue past detach.
3. Add the fork step in `src/daemon.rs` replacing the current `detach`. Use `nix::unistd::fork` with a `// SAFETY:` comment justifying the fork point: single-threaded process start, no runtime or threads exist yet, child only calls `setsid`, stdio redirect, then builds its own runtime. Parent: poll socket connect every 50 ms up to 10 seconds with `waitpid` WNOHANG checks. Exit 0 on ready, 1 on child exit or timeout. Child: `setsid`, warn only if it still fails, install SIGHUP ignore, redirect stdio to `/dev/null`.
4. Pidfile: child writes its pid to the socket path with the extension replaced by `pid`, mode `0o644`, before serving. Remove it in the existing SIGTERM and SIGINT cleanup next to socket removal. A stale pidfile is overwritten on start, like the stale socket handling in 002.
5. Update the signal integration test. It currently signals the spawned pid. After detach that pid is the exited parent. Read the pidfile pid instead, SIGTERM it, and assert socket and pidfile removal plus a served request before the kill.
6. Manual terminal verification for AC-1 and AC-2 on macOS, plus the `ps` sid and pgid check showing the daemon in its own session.
7. Docs in the same change: architecture process model and deviations, 001 current state daemon spawn row, 002 detach note superseded by this spec.
8. Run every quality gate from `specs/rules/code.md`.

## Alternatives considered

- Keep `setsid` where it is and ignore SIGHUP on failure. Smaller change, but the daemon stays in the terminal session and job process group. Prompt interference and session lifetime problems remain possible. Rejected as the main fix, kept only as the fork child's fallback if `setsid` still fails.
- Wrap sudo in a `setsid` command from the CLI. A new session loses the controlling terminal before sudo starts, so sudo cannot prompt. This is the original 003 bug shape. Rejected.
- Run the whole CLI under sudo. Reverses the 001 decision that only the daemon runs elevated. Rejected unless the user reopens that decision.

## Non-goals

- CLI request handling, `auth` prompting, and placeholder removal. That stays the next feature after 003 and this fix.
- A `stop` command for the daemon itself, launchd or systemd units, and pidfile locking beyond overwrite-on-start.
- Changing sudo prompt behaviour beyond inheriting the terminal as in 003.

## Constraints

- No new crates. `nix` `fork`, `setsid`, `waitpid`, signal ignore, and `dup2` helpers cover the plan.
- Fork happens before the tokio runtime exists. Never fork from inside async code or after threads spawn.
- Only the daemon runs elevated. The intermediate parent and the detached child both run as root under sudo. The CLI stays the normal user.
- Platforms stay OpenBSD, Linux, and macOS. Fork, setsid, and SIGHUP ignore are POSIX across all three.

## Open questions

None. The user said proceed on 2026-12-15, confirming the plan defaults: pidfile beside the socket with the `pid` extension, direct `__daemon` runs fully detach with the pidfile as the stop path, and a 10 second parent wait cap.

## Verification record

Recorded 2026-12-15 during implementation:

- Simulated sudo process-group-leader start: a Python harness set the daemon process as its own group leader before exec, the exact state where direct `setsid` fails. Result: fork parent exited 0 with empty stderr and no `setsid failed` warning, detached daemon pid differed from the parent, `getsid(daemon)` equalled the daemon pid, controlling terminal was none, and the daemon answered a status request after SIGHUP. SIGTERM cleanup removed socket and pidfile.
- AC-3 and AC-4 verified by the updated signal integration test, which reads the pidfile, checks the detached pid differs from the spawned parent, then SIGTERMs the pidfile pid.
- AC-5 verified by the existing failure-path behaviour from 003 plus the parent wait loop returning non-zero on child exit or timeout.
- AC-1 and AC-2 not yet verified on the user's real terminal with a correct sudo password. Expected result: no warning line, clean shell prompt with no `%` marker, daemon keeps running after terminal close.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [ ] Every acceptance criterion has a test or a recorded manual terminal check. AC-1 and AC-2 wait for one manual terminal run by the user.
- [x] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Tue Dec 15 13:28:27 CET 2026
