# INSTRUCTIONS FOR SDD AI AGENTS

This file serves as an operational guide for any kind of AI agents working in this repo.
Keep it short. 

## Project
VPN Wrapper: a CLI handler for OpenVPN `.ovpn` config files, written in Rust.
One binary, two processes: a short-lived CLI and a detached POSIX daemon
started through a hidden `__daemon` command. The CLI talks to the daemon over
a Unix socket. The daemon holds credentials in memory and owns the OpenVPN
child process. Commands: `auth`, `connect <path>`, `start`, `stop`, `status`.
Status is WIP. See `specs/features/001-vpn-wrapper/spec.md`.

## Layout
```
src/                # code: main.rs (CLI), daemon.rs, protocol.rs, error.rs
tests/              # integration tests, created when needed
specs/              # specs
  CONSTITUTION.md   # project-wide rules
  rules/            # specific domain rules
  templates/        # document templates
  features/         # one folder per feature
```

## Workflow
1. Read `specs/CONSTITUTION.md`.
2. Use the templates when needed.
3. Each task is a feature.
4. Follow the rules on `specs/rules/*`.
5. If you do not know something, ask the user before you decide. Ask first when a choice is ambiguous, risky, or hard to undo. For routine and easy-to-undo choices, proceed and state your choice.
6. Keep specs current. When a feature changes code, structure, or a decision, update the affected spec files in the same change. Remove template text that no longer applies to this project.


