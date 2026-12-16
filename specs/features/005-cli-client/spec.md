# Spec: CLI client commands

- **ID**: 005-cli-client
- **Status**: implemented
- **Last updated**: 2026-12-15

## Summary

Wire the five user commands in `src/main.rs` to the daemon from
`specs/features/002-daemon/spec.md`. Today `connect_or_spawn` returns a
stream that is thrown away and every command prints a placeholder. After
this feature each command sends real `Request` lines on one persistent
connection, prints the daemon response as plain user output, and removes
the placeholders. No daemon or protocol changes are planned.

## Problem and motivation

The daemon side is complete and tested: it accepts commands, stores
credentials, manages the OpenVPN child, and reports status. The CLI side
cannot use any of it. `vpn auth`, `vpn connect`, `vpn start`, `vpn stop`,
and `vpn status` all fail to do their job even when the daemon is running.
This feature makes the binary usable end to end.

## User stories

- As a user, I want `vpn auth` to ask for my username and a hidden password and store them in the daemon, so later commands connect without prompting.
- As a user, I want `vpn connect <path>` to start OpenVPN with my chosen config and tell me it worked.
- As a user, I want `vpn start` to connect through a random config and tell me which config was picked.
- As a user, I want `vpn stop` to end the connection and tell me whether anything was stopped.
- As a user, I want `vpn status` to show connected state, config path, and pid in plain lines.
- As a user, I want daemon errors as plain `error: ...` lines with exit code 1, and tracing detail only in debug builds or with `-v`.

## Behavior

Shared client flow for every command:

1. Reuse `connect_or_spawn` from 003 and 004. One CLI invocation opens one persistent connection. Commands that need a follow-up request reuse the same connection.
2. Send each `Request` as one serde JSON line. Flush. Read one response line. Parse it as `Response`.
3. Command handlers return a plain output string. `run` prints it to stdout. Errors return through the existing `main` boundary: plain `error: <message>` on stderr with exit 1 when tracing is off, a tracing error line when tracing is on.
4. No ANSI styling anywhere. Prompts and errors go to stderr. Confirmations and status output go to stdout.

Response handling, shared:

- `Response::Ok`: command succeeded. Print the command confirmation defined below.
- `Response::NeedAuth` on `connect` or `start`: fail with `error: authentication required; run 'vpn auth' first`, exit 1. Never prompt outside `auth`.
- `Response::Err(message)`: fail with `error: <message>`, exit 1. The message comes from the daemon unchanged. When tracing is on, the existing `main` error log carries it.
- Connection closed before a full response line, or a malformed response line: fail with `error: daemon closed the connection` or `error: invalid response from daemon`, exit 1. No panic, no hang.

### auth

1. Print `Username: ` to stderr and read one line from stdin. Trim surrounding whitespace.
2. Print `Password: ` to stderr. Read one line with echo disabled when stdin is a terminal. Restore the terminal, then print a newline to stderr.
3. Empty username fails before the password prompt with `error: username must not be empty`, exit 1, and sends nothing.
4. Send `Request::Auth` with both values. Passwords keep internal and surrounding spaces. Only the trailing newline and carriage return are removed.
5. On `Ok`, print `Credentials stored.` to stdout.
6. The password never appears in stdout, stderr prompts after entry, errors, or tracing fields.

Hidden password input:

- Use termios through the already-present `nix` crate with its `term` feature enabled. Save the stdin termios, clear `ECHO`, read the line, restore the saved termios on every exit path from the read, then print a newline to stderr. No new crate.
- When stdin is not a terminal, read the line plainly with no termios change. This keeps scripts and tests working. Trim only the trailing newline and carriage return from the password in all paths.
- A Ctrl-C during hidden input kills the process by signal. Restoring echo from a signal handler is out of scope for the first version.

### connect

1. Convert the given path to an absolute path against the CLI working directory before sending. The daemon may have been spawned from an earlier working directory, so a relative path sent as-is could resolve in the wrong place.
2. Send `Request::Connect` with the absolute path.
3. On `Ok`, send `Request::Status` on the same connection and print only the status output from 007. A disconnected follow-up fails with `ERROR: failed to connect`, exit 1.
4. Daemon-side failures keep their 002 meanings: already connected, missing config, and spawn failure arrive as `Err` messages.

### start

1. Send `Request::Start`.
2. On `Ok`, send `Request::Status` on the same connection and print only the status output from 007.
3. If the follow-up status reports disconnected, the child died right after starting. Fail with `error: failed to connect`, exit 1.

### stop

1. Send `Request::Status` first on the connection.
2. If disconnected, print `Not connected.` and finish with exit 0 without sending stop.
3. If connected, send `Request::Stop`. On `Ok`, print `Stopped.`

### status

1. Send `Request::Status`.
2. Connected output, exactly three lines:

```text
Status: connected
Config: <path>
PID: <pid>
```

3. Disconnected output, exactly one line:

```text
Status: disconnected
```

### Exit codes

| Case | Exit | Output channel |
| --- | --- | --- |
| Success | 0 | stdout |
| Daemon `Err`, need-auth, transport, validation | 1 | stderr, plain or traced per tracing mode |
| Clap parse error, help, version | 2 or 0 | clap, no ANSI |
| Signal death | 128 plus signal | shell default |

## Acceptance criteria

- **AC-1**: Given a running daemon, when `vpn auth` reads a username and password, then it sends one `Auth` request, prints `Credentials stored.`, and the password bytes never appear in captured stdout or stderr after entry.
- **AC-2**: Given an empty username, when `vpn auth` runs, then it exits 1 with `error: username must not be empty` and sends no request.
- **AC-3**: Given a relative config path, when `vpn connect <path>` runs, then the request sent to the daemon carries the absolute path resolved against the CLI working directory.
- **AC-4**: Given daemon `Ok` for connect with a connected follow-up status, when `vpn connect` completes, then stdout is only the status output, and exit is 0.
- **AC-5**: Given daemon `Err` for connect, when `vpn connect` completes, then stderr is `error: <daemon message>`, exit is 1, and with `-v` the tracing error line carries the same message.
- **AC-6**: Given daemon `NeedAuth` for connect or start, when the command completes, then stderr is `error: authentication required; run 'vpn auth' first`, exit is 1, and no prompt was printed.
- **AC-7**: Given daemon `Ok` for start with a connected follow-up status, when `vpn start` completes, then stdout is only the status output, including the config from the status response.
- **AC-8**: Given daemon `Ok` for start with a disconnected follow-up status, when `vpn start` completes, then it fails with `error: failed to connect`, exit 1.
- **AC-9**: Given a connected daemon, when `vpn stop` runs, then it sends status then stop and prints `Stopped.`
- **AC-10**: Given a disconnected daemon, when `vpn stop` runs, then it prints `Not connected.`, sends no stop request, and exits 0.
- **AC-11**: Given a connected daemon, when `vpn status` runs, then stdout is exactly the three connected lines with the daemon config and pid.
- **AC-12**: Given a disconnected daemon, when `vpn status` runs, then stdout is exactly `Status: disconnected`.
- **AC-13**: Given a daemon that closes the connection without a response, when any command runs, then it exits 1 with `error: daemon closed the connection` and does not hang.
- **AC-14**: Given a daemon that sends a malformed response line, when any command runs, then it exits 1 with `error: invalid response from daemon` and does not panic.
- **AC-15**: Given a terminal on stdin, when `vpn auth` reads the password, then the typed password is not echoed, the prompt still ends on a fresh line, and the next shell command types and echoes normally.

## Plan

1. `src/main.rs`: split the stream from `connect_or_spawn` into read and write halves. Add a small client helper that writes one JSON request line, flushes, reads one response line, and parses `Response`. Map closed connection and malformed JSON to new error variants in `src/error.rs`: `ConnectionClosed` and `BadDaemonResponse`. Map `Response::Err` to a `Daemon(String)` variant and `Response::NeedAuth` to a `NeedAuth` variant with the fixed message from Behavior. No daemon message text is constructed in the CLI except the need-auth wording.
2. `src/main.rs`: replace the five placeholder arms with calls to per-command handler functions. Handlers take the split stream, plus plain inputs for `connect`, and return `Result<String, Error>`. `run` prints the string with `println!` only on success. Delete the `_stream` discard.
3. `src/main.rs`: auth handler. Print prompts to stderr with flush. Read username from a locked stdin handle with `read_line`. Trim username with `trim()`. Read the password through a `read_password` helper: if stdin is a terminal, apply the `nix` termios echo-off guard, read the line, restore termios, print a newline to stderr. Otherwise read plainly. Trim only trailing `\r` and `\n` from the password. Factor the pure password trimming and response mapping so unit tests cover them without a tty.
4. `src/main.rs`: connect handler absolutizes the path with `std::path::absolute` before sending. Start and stop handlers implement the follow-up status flows from Behavior. Status handler formats the exact output lines through a pure formatting function.
5. Enable the `term` feature on the existing `nix` dependency. No new crate.
6. Tests:
   - Unit tests beside the handlers: output formatting for connected and disconnected status, password trim rules, username validation, response-to-error mapping through a fake in-memory exchange where practical.
   - In-process client tests with `UnixStream::pair`: a scripted fake daemon task reads requests and writes canned responses. Cover AC-1 request contents, AC-4, AC-5, AC-6, AC-7 including both requests on one connection, AC-9 and AC-10 request sequences, AC-13 closed connection, and AC-14 malformed response.
   - Existing daemon tests stay green. No protocol changes means no daemon test changes.
   - Manual PTY check for AC-15 with the real binary in zsh: type a fake password, confirm it does not echo, confirm the prompt and next command behave.
   - A binary-level integration test against a spawned `__daemon` is blocked on macOS socket path selection: `dirs::runtime_dir()` is always `None` there, so the CLI socket path is a fixed per-user `/tmp` path shared with any real daemon. Revisit only if a socket-path override is ever added for other reasons. In-process pair tests plus the PTY check cover the client logic without a fake override.
7. Docs in the same change: 001 current-state rows for commands and wire protocol, architecture CLI section and deviation list (placeholder bullet removed), README usage outputs gain the exact confirmation lines.
8. Run every quality gate from `specs/rules/code.md`, then manual smoke against a directly started daemon: auth with a fake `openvpn` on PATH, connect, status, stop, status, and a second stop.

## Non-goals

- Any daemon change. The 002 handler behaviour and wire types stay as-is.
- Choosing or listing configs in the CLI. Random choice stays daemon-side for `start`.
- Credential persistence, multiple profiles, or prompting outside `auth`.
- Colour, spinners, or progress display. Output stays plain lines.
- A socket path override for tests. Noted as a blocker for binary-level integration tests, not solved here.

## Constraints

- Output styling was plain in this feature. Superseded by `specs/features/007-user-display/spec.md`, which governs colors and formatting. Prompts go to stderr, results to stdout.
- Passwords never enter tracing fields, error messages, or handler return strings. Instrument handlers that touch credentials with `skip_all`.
- No new crate. Hidden input uses `nix` termios through its `term` feature on the already-present `nix` dependency. The user removed the earlier `rpassword` approval on 2026-12-15.
- Unix only, as before. Termios handling goes through `nix` calls shared by macOS, Linux, and OpenBSD.
- One connection per CLI invocation. The daemon already serializes state-changing requests across connections.

## Decisions

Recorded from the user on 2026-12-15:

- Confirmation strings stay as planned: `Credentials stored.`, `Connected.`, `Connected using <config>.`, `Stopped.`, `Not connected.`
- Empty username is rejected locally. An empty password is allowed and sent.
- Stop checks status first. Idle stop prints `Not connected.` and sends no stop request.
- Hidden password input uses `nix` termios. The earlier `rpassword` approval was removed by the user on 2026-12-15. No new crate.
- Prompts go to stderr. Username input comes from stdin. Stdout stays clean.

## Open questions

None.

## Verification record

Recorded 2026-12-15 during implementation:

- AC-1 to AC-14 covered by in-process socket pair tests beside the handlers in `src/main.rs`. The fake daemon records raw request lines, so tests assert request contents and sequences, not just outputs.
- AC-15 verified in a PTY against the running daemon: username echoed, password bytes absent from captured output, prompt ended on a fresh line, success printed, exit 0.
- Manual smoke against the running daemon in release mode: `status` printed `Status: disconnected`, idle `stop` printed `Not connected.`, `connect` with a missing path printed `error: config '/tmp/does-not-exist.ovpn' not found` with exit 1.
- Successful `connect` and `start` against a real OpenVPN config remain untested here by design. That smoke needs a user-supplied config and network, and would spawn a real VPN child from the test account.
- Post-005 daemon spawn fix: child stdin credential feeding fails on OpenVPN 2.7 without a TTY. The daemon now passes credentials through a private auth file, captures child output for startup failures, and falls back for missing up/down scripts. See the 002 post-implementation fixes. CLI behaviour here is unchanged.
- Post-005 display fix: `specs/features/007-user-display/spec.md` supersedes the exact success strings and status format here. Success phrases are lowercase and plain, prompts use aligned colons, status uses aligned gray labels with white values, and pretty errors use a red uppercase `ERROR:` prefix with a dark-gray message.
- Post-005 QoL fix: successful `connect` and `start` print only the status output, executing the same status formatting as `status`, so the user sees config and pid without running `status` separately. No confirmation line precedes it. Verified end to end with a fake OpenVPN child, and a disconnected follow-up for connect fails with `failed to connect`.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [x] Every acceptance criterion has a test or a recorded manual check.
- [x] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Wed Dec 16 12:39:33 CET 2026
