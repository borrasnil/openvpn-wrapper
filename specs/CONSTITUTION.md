# AGENT CONSTITUTION
Treat this file as the absolute truth. Follow every guideline and rule through the project.
Every spec, feature, plan and implementation must comply with these standards.
Any plan that deviates from the constitution must explain why.


## Rules
Follow these rules. No exceptions.

- If you do not know something, ask the user. Never guess.
- Ask before a decision that is ambiguous, risky, or hard to undo.
- Routine and easy-to-undo decisions may proceed without asking. State the choice in your reply.
- Specs are living documents, not frozen template text. When code or a decision changes, update the affected spec or rule in the same feature. Remove template text that no longer applies to this project.



## Project

VPN Wrapper is a Rust CLI for OpenVPN `.ovpn` config files. It runs as one
binary with two processes:

- A short-lived CLI. It sends commands to the daemon and prints results.
- A detached POSIX daemon. It holds credentials and the OpenVPN pid in
  memory, and owns the OpenVPN child process.

The CLI and daemon communicate over a Unix socket. The daemon is the source
of truth for connection state. The CLI never runs OpenVPN itself.

Project-wide rules for this codebase:

- OpenBSD, Linux, and macOS only. No Windows. Platform-specific code is
  acceptable where these systems differ, for example in runtime dir paths.
  Do not add a Windows path without a feature spec that justifies it.
- Credentials live in daemon memory. Never persist them as wrapper state
  across daemon restarts, never print them, and never log them.
  Credential types must zeroize on drop. The daemon passes credentials to
  the OpenVPN child through a private auth file beside the socket, mode
  `0o600`, deleted when the child stops or exits. Child stdin feeding is
  not an alternative: OpenVPN refuses credential prompts without a TTY.
- The socket directory must be private to the user. Mode `0o700` is the
  current setting in `src/main.rs`.
- The `openvpn` binary is found by PATH lookup. Elevated privileges are
  required to run it. The CLI runs as the normal user and spawns the
  daemon through sudo, so only the daemon runs elevated. Socket paths
  and permissions must let the normal-user CLI connect to the elevated
  daemon.
- One daemon per user. A CLI that finds the socket must reuse the running
  daemon instead of spawning a second one.

Scope limits:

- The wrapper connects with existing `.ovpn` files. Installing OpenVPN,
  creating configs, and editing configs are out of scope.
- There is no GUI and no credential persistence across daemon restarts.

## Amendments
When modifying any of the spec files you must add the modification date at the end.
Follow this format `> Last modified: <output of date command>`

> Last modified: Tue Dec 15 14:01:37 CET 2026
