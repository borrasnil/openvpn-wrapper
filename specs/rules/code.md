# CODE RULES

## Rules

### 1. Quality gates
- Use `cargo fmt --all -- --check`
- Use `cargo clippy --all-targets --all-features -- -D warnings`
- Use `cargo test --all-features`

### 2. Code safety and error handling
- Do not use `unsafe` unless a plan justifies an exception and has a `// SAFETY:` comment.
- Do not use `.unwrap()`, `.expect()` or `panic!`.
- Do not use indexing that might panic on runtime.
- Use the `anyhow` and `thiserror` crates for strong error handling.
- Use `src/error.rs` to store the error struct that derives from `thiserror::Error`.
- Use the `Derive` trait from other error types when possible, like `std::io::error` among other variants.

### 3. Tracing

- Use the `tracing` crate for logs and spans. It is maintained by the Tokio project.
- Do not log with `println!` or `eprintln!`.
- Library code never initializes a tracing subscriber. Library code only emits events and spans.
- Binary code initializes tracing once at startup in `main`. Use `tracing-subscriber` with the `fmt` layer and `EnvFilter`.
- Tracing stays off by default. It turns on in debug builds, with the `-v` verbosity flag at debug level, or when `RUST_LOG` sets a filter through `EnvFilter::try_from_default_env()`.
- Color decisions come from clap `ColorChoice` and anstream only. The global `--color` flag uses clap’s type. The anstream global choice is seeded from argv before parsing and set from the parsed flag after parsing. Our prints go through anstream macros, which strip styling for pipes and standard env switches. The tracing ansi boolean comes from `AutoStream::choice` for stderr. Do not hand-roll env parsing.
- Our own styling stays minimal. Pretty errors use a red `ERROR:` prefix and a dark-gray message. Prompts and single-phrase outputs are plain. Status labels are dark gray, colon and values white, no bold. Every styled segment resets before its newline. The CRLF tracing writer stays regardless of styling, because raw-mode terminals during sudo relay drop the carriage return that ONLCR would have added.
- Tracing writes to stderr, never stdout. Stdout carries only command results.
- Span close events are enabled in the subscriber. Without them a successful `-v` run prints no tracers at all, because most instrumented functions only open spans and log nothing on success.
- The tracing writer translates line endings to CRLF. While sudo relays through its pty, the terminal sits in raw mode with ONLCR off, so plain `\n` walks down the screen without returning to column 0 and corrupts the shell prompt. The CLI also waits for the sudo monitor to exit after the daemon socket accepts, before printing anything else.
- `main` always prints one pretty error line to stderr and exits 1. When tracing is on, tracing lines print in addition, so `-v` shows both. Users must not see tracing-format lines unless tracing is on.
- Before adding `tracing` or `tracing-subscriber` to a project, ask the user for approval. Follow `specs/rules/dependencies.md`.
- Add `#[instrument]` only to entry points and major operations. Entry points are `main`, command handlers, and public functions called from outside the crate. Do not instrument every function.
- Use named spans for long operations. Add stable fields to events instead of formatting values into the message. Example: `info!(user_id = %id, "login succeeded")`.
- Log a final error once, where it is handled. Do not log the same error at every layer.
- Never log secrets, passwords, tokens, or private data. Log identifiers and counts instead.

### 4. Dependencies
- When adding a new crate read `specs/rules/dependencies.md`.
- Prefer `std` and existing dependencies before adding a new crate.

### 5. Current deviations

- The binary-only layout means there is no library code yet. The tracing rule for library code applies when a library is split out. Until then, initialize tracing once in `main`, before the `__daemon` dispatch, so CLI and daemon logs share one setup.
- Existing code breaks sections 2 and 3 in places. The known list lives in `specs/rules/architecture.md` section 7. New and touched code must follow this file. Decision: fix deviations area by area, inside the feature that touches the area. No dedicated cleanup feature runs first.

> Last modified: Wed Dec 16 12:39:33 CET 2026
