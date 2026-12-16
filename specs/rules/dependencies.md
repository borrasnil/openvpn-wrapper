# Dependencies rules
Follow these instructions when adding a new dependency.

## Rules
Execute these tasks before adding a dependency.
Then prompt the user for approval with the answers to each question.

1. Is the dependency needed?
2. What will this dependency provide?
3. Can I execute the same functionality with my current crates and dependencies?
4. How much weight does it add to compile time?
5. What advantage do I gain from adding such dependency?
6. Do I gain speed or code readability? 

## Plan
Once the user has approved the dependency follow these tasks.

1. Add the crate with `cargo add`. Enable only the features the project needs.
2. Check for duplicate crates with `cargo tree -d`.
3. Run the quality gates from `specs/rules/code.md`.
4. Record the crate name, version, enabled features, and reason in the feature spec under Constraints.
5. If the crate adds heavy transitive dependencies or a restrictive license, stop and ask the user.

## Current dependencies

Current inventory from `Cargo.toml`, updated by the 002-daemon feature. No new crate is approved by this list alone.

| Crate | Version | Enabled features | Reason |
| --- | --- | --- | --- |
| `anstream` | 1.0.1 | default | Auto-stripping stdout and stderr prints, global color choice. Promoted to direct in 007 |
| `anstyle` | 1.0.14 | default | Style segments for pretty errors and status. Promoted to direct in 007 |
| `anyhow` | 1.0.104 | default | Error return at the binary boundary in `main` |
| `clap` | 4.6.8 | `derive` plus defaults including `color` | CLI parsing in `src/main.rs`. Clap strips its styling when output is piped |
| `dirs` | 6.0.0 | default | Config dir and runtime dir paths |
| `nix` | 0.32.0 | `fs`, `process`, `signal`, `term`, `user` | `fork`, `setsid`, and stdio redirect for daemon detach, SIGTERM to the OpenVPN child, uid for the fallback socket path, termios echo-off for hidden password input |
| `rand` | 0.8 | default | Random config choice for `start` in the daemon |
| `serde` | 1.0.230 | `derive` | Request and response types in `src/protocol.rs` |
| `serde_json` | 1.0.157 | default | JSON error conversion in `src/error.rs`, newline-delimited JSON encoding on the daemon socket |
| `thiserror` | 2.0.20 | default | `Error` enum in `src/error.rs` |
| `tokio` | 1.54.1 | `fs`, `io-util`, `macros`, `net`, `process`, `rt`, `signal`, `sync`, `time` | Async main, Unix socket server and client, OpenVPN child process, signals, timers |
| `tracing` | 0.1.45 | default | Logs and spans. Approved by the user for 002-daemon |
| `tracing-subscriber` | 0.3.24 | `env-filter` | Subscriber initialised once in `main`, controlled by `RUST_LOG` and the `-v` flag. Approved by the user for 002-daemon |
| `zeroize` | 1.9.2 | `derive` | `Creds` zeroizing in `src/daemon.rs` |

> Last modified: Wed Dec 16 11:46:45 CET 2026
