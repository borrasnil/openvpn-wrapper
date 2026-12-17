# ARCHITECTURE RULES

## Rules

This file is the map of the project. Read it first for any code task. Then read only the current feature spec, the one rule file for the domain you touch, and the module you will change. Do not read other features or unrelated modules unless this map or the spec sends you there.

### 1. Process model

- One binary, two processes. The CLI is short-lived. The daemon is detached and survives CLI exit.
- The CLI starts the daemon by re-running the same binary with the hidden `__daemon` subcommand, through an elevation program (doas preferred on OpenBSD, sudo elsewhere, each falling back to the other) with stdio inherited, passing the socket path and config dir as arguments. Only the daemon runs elevated. In the daemon process, before any runtime starts, it forks. The parent waits for the socket then exits. The child calls `setsid`, redirects stdio to `/dev/null`, and serves. See `connect_or_spawn` in `src/main.rs` and `daemon::daemonize` in `src/daemon.rs`.
- The fork child gets a new session with `setsid`. Its stdin, stdout, and stderr are redirected to `/dev/null`.
- The daemon owns credentials and the OpenVPN child process. The CLI only sends requests and prints responses.
- `stop` kills the OpenVPN child. The daemon stays alive and waits for the next `start` or `connect`.
- The daemon runs until killed or a terminating signal. No idle timeout and no exit on `stop`.
- Several CLIs can connect at once. The daemon serializes state-changing requests.
- Credentials go to the OpenVPN child through a mode `0o600` auth file beside the socket when the config has a bare `auth-user-pass` directive. The file is deleted on stop, reap, and shutdown. OpenVPN refuses credential prompts over stdin pipes without a TTY. Only `auth` prompts for them, with hidden password input.

### 2. Crate layout

- Current state: binary-only crate named `vpn`. There is no `src/lib.rs` and no `tests/` folder.
- Reason for the exception: the same binary must act as both CLI and daemon, and the CLI re-executes itself to spawn the daemon.
- Accepted cost: integration tests in `tests/` cannot use a public API until a library exists. Unit tests live in the module under test for now.
- Decision: stay binary-only for now. Revisit only when a feature needs a public API for integration tests. Do not split without a feature that asks for it.

### 3. Module map

| File | Owns |
| --- | --- |
| `src/main.rs` | Clap CLI, command dispatch, config dir discovery, socket path, daemon spawn and socket connect retry |
| `src/daemon.rs` | Daemon state. `Creds` with zeroize on drop, `State` with credentials, OpenVPN child, and config path. `run` is the daemon entry point |
| `src/protocol.rs` | Wire types. `Request` and `Response` derive `Serialize` and `Deserialize` |
| `src/error.rs` | The `thiserror` `Error` enum used across the crate |

No other modules exist yet. Add a module only when a feature spec needs it, and update this map in the same change.

### 4. IPC and paths

- Transport: Unix socket via Tokio `UnixListener` and `UnixStream`. The daemon binds and serves the socket in `src/daemon.rs`. The CLI in `src/main.rs` connects as a spawn probe and does not send requests yet.
- Wire types: `Request::{Auth, Connect, Start, Stop, Status, Kill}` and `Response::{Ok, NeedAuth, Status, Err}` in `src/protocol.rs`. The daemon handles them and the CLI sends them.
- Socket file mode is `0o666` inside the user-owned `0o700` socket dir, so the normal-user CLI can connect to a socket bound by the elevated daemon. The daemon writes its pid to the socket path with the `pid` extension and removes socket and pidfile on signal cleanup.
- Encoding and framing: serde JSON, newline-delimited. One JSON object per line, request then response, on a persistent connection.
- Platforms: OpenBSD, Linux, and macOS. No Windows. Platform-specific code is acceptable where systems differ, for example runtime dir paths.
- OpenVPN binary: PATH lookup. Elevated privileges are required. The CLI runs as the normal user and spawns the daemon through an elevation program, so only the daemon runs elevated. Socket dir paths and permissions must let the normal-user CLI connect to a socket bound by the elevated daemon.
- Config selection: `connect` takes the path the user passes. `start` picks a random `.ovpn` file from the config dir and creates that dir if it is missing.
- Config dir: XDG-style on every platform. `$XDG_CONFIG_HOME/openvpn-wrapper` when `XDG_CONFIG_HOME` is absolute, otherwise `$HOME/.config/openvpn-wrapper`. Do not use `dirs::config_dir()` here. On macOS it returns the Library Application Support path, which users do not expect. The CLI resolves the path, migrates the legacy macOS folder by rename when the new folder is missing, creates it as the CLI user with mode `0o700` on startup, and passes it to the daemon at spawn. The daemon lists `.ovpn` files there for `start`. Generated fallback up/down scripts live in `<config_dir>/scripts/`. When an up/down directive is substituted (missing script on any platform, or the Linux `update-resolv-conf` script on OpenBSD — feature 008), the daemon spawns OpenVPN with a sanitized config copy (mode `0o600` beside the socket auth file, deleted with the child state) whose only changes are those rewritten lines (quoted absolute generated-script paths) plus a `--script-security 2` CLI arg, because OpenVPN's parser aborts on the first missing `--up` script before CLI overrides are seen. The OpenBSD DNS script proposes pushed nameservers to `resolvd(8)` via `route nameserver`, records the device in `scripts/openbsd-resolvconf.state`, and the daemon withdraws that proposal on stop/reap/shutdown if the down script did not.
- Socket dir: `dirs::runtime_dir()` when available. Fallback is a per-user path under `/tmp` built with the uid. The socket file is named `vpn.sock`.
- Socket dir creation uses mode `0o700`.
- Spawn wait: after spawning, the CLI retries the socket connect every 50 ms while the elevation child lives, up to a 60 second cap for password typing. If the child exits before the socket accepts, or the cap passes, it returns `Error::DaemonSpawnFailed` at once. If no elevation program is on PATH it returns `Error::ElevationNotFound` before spawning; a missing `openvpn` binary likewise returns `Error::OpenVpnNotFound` from the daemon, instead of a bare io error.

### 5. CLI with clap

- Clap derive types live in `src/main.rs` today: `Cli` and the `Commands` enum. There is no `src/cli.rs` split yet.
- The hidden `__Daemon` variant must stay hidden. It is an internal process entry point, not a user command.
- Let clap handle parse errors, help, and version output.
- New subcommands: add one variant to `Commands`, one match arm in `main`, and one `Request` variant in `src/protocol.rs` when the daemon must act on it.
- Command handlers in `src/main.rs` send requests on one persistent connection per invocation and return plain output strings. Prompts go to stderr. Results go to stdout. The `auth` password read disables echo through `nix` termios when stdin is a terminal.
- App-level errors exit non-zero. The final error is reported once at the `main` boundary. See `specs/rules/code.md`.

### 6. Where to change what

- A flag, help text, or command dispatch: `src/main.rs`.
- Daemon spawn, socket path, or connect retry: `connect_or_spawn` and `App` in `src/main.rs`.
- Daemon state or OpenVPN child handling: `src/daemon.rs`.
- A wire type: `src/protocol.rs`.
- An error variant or message: `src/error.rs`.
- A log event or span: the module that emits it. Tracing setup belongs in `main` only.

### 7. Known deviations and bugs

Current code does not meet every rule in `specs/rules/code.md`. Fix deviations inside the feature that touches the area. Do not claim compliance in a spec until the gates pass.

- The dispatch match in `src/main.rs` still has an `unreachable!()` arm for `__daemon`, which the early-return branch already handled.
- Binary-level CLI integration tests are missing. On macOS the CLI socket path is a fixed per-user `/tmp` path, so a test daemon would collide with a real user daemon. Client logic is covered by in-process socket pair tests instead.
- First run prompts for the elevation password on the terminal by design. Elevation lookup prefers `doas` on OpenBSD and `sudo` elsewhere, falling back to the other. A doas-only OpenBSD setup (no sudo installed) failed every command at spawn with a bare io ENOENT on 2026-12-17; the fallback is not yet manually verified on OpenBSD hardware.
- Up/down substitution scans only the top-level config file the user passed; directives inside included files (nested `config` directives) are not rewritten (008). Manual OpenBSD verification of the resolvd DNS proposal flow is still pending; search domains from pushed `DOMAIN`/`DOMAIN-SEARCH` options are ignored by design (008 Q1).
- Direct manual `__daemon` runs detach fully, so Ctrl-C no longer stops them and logs after detach go to `/dev/null`. Stop them with SIGTERM to the pid in the pidfile.
- A running daemon keeps the binary it was started with. The CLI reuses any daemon answering the socket, so restart the daemon after upgrading the binary or fixes in the daemon will not take effect. `vpn kill` handles pre-Kill daemons through the pidfile sudo fallback from 006.
- `.gitignore` lists `openvpn.auth`. The wrapper auth file is named `vpn.auth` beside the socket at runtime, outside the repo. The ignore entry is stale.
- Quality gates pass as of `specs/features/005-cli-client/spec.md`: `cargo fmt --check`, clippy with `-D warnings`, and `cargo test`.

### 8. Keep this map current

- Update this file in the same feature when modules, commands, or ownership change. One line per module is enough.
- Remove lines for code that no longer exists. A stale map costs more tokens than no map.

> Last modified: Thu Dec 17 11:51:41 CET 2026
