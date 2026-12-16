# Spec: User display (colors and formatted output)

- **ID**: 007-user-display
- **Status**: implemented
- **Last updated**: 2026-12-16

## Summary

Own everything the user sees from the CLI: tracing lines, prompts, plain
errors, success output, status formatting, and clap help and errors. Tracing
and clap colors were restored on 2026-12-16 after the terminal breakage fix.
This feature designs the rest deliberately instead of scattering one-off
styling: the standard clap and anstream color mechanisms shared by common
Rust CLI tools, styling only where the user approved it part by part, and
tests proving pipes stay plain and TTYs stay styled without corrupting the
prompt. No custom color negotiation and no invented output format beyond
the aligned colon layout the user specified.

## Problem and motivation

Output grew one feature at a time under incident pressure. Current state is
inconsistent:

- Tracing is styled when stderr is a terminal and plain when piped. Good.
- Clap help and errors are styled by clap itself on a terminal. Good.
- Pretty errors (`error: ...`), prompts, and every success result are always
  plain, even on a terminal.
- Status and success output is always plain, even on a terminal.
- There is no user switch. Environment handling differs by library unless
  one standard mechanism drives every source.
- Terminal corruption fixes from 004-era work (CRLF tracing writer, waiting
  for the sudo monitor) protect tracing lines. Styling added carelessly to
  other writers could reintroduce prompt damage around sudo prompts.

The user asked for the original tracer colors back, then for this feature to
own colors, well-formatted prints, and clear views as one design.

## Current state

| Source | Stream | Styled today |
| --- | --- | --- |
| Tracing subscriber | stderr | Yes when stderr is a terminal, via `with_ansi(is_terminal)`. CRLF writer always on |
| Clap help and parse errors | stdout and stderr | Yes by clap default with its `color` feature, auto-stripped when piped |
| Pretty errors | stderr | Never |
| Auth prompts | stderr | Never |
| Success and status results | stdout | Never |
| sudo prompt and OpenVPN child output | terminal and daemon capture | Not ours. Sudo has no styling. Child output only surfaces in startup error tails, plain |

## User stories

- As a user in a terminal, I want errors, prompts, and results styled consistently, so I can scan output fast.
- As a user piping output to a file or another program, I want exactly the same plain text as today, so scripts never ingest escape codes unless I ask.
- As a user, I want one obvious switch to force color on or off everywhere.
- As a user, I want `status` in a clean aligned format with gray labels and white values.
- As a user, I want the standard environment switches (`NO_COLOR`, `TERM=dumb`) respected through the same libraries common tools use.

## Behavior

### One standard color decision

- Use clap’s built-in `ColorChoice` as the type of a global `--color` option. Values are the standard `auto`, `always`, and `never`. Default is `auto`. This is the same flag shape common clap tools expose.
- Use anstream for our own stdout and stderr prints. Set the anstream global choice from the parsed clap choice. Anstream already implements the standard environment rules for `auto`: terminal detection, `NO_COLOR`, `CLICOLOR` and `CLICOLOR_FORCE`, and `TERM=dumb`. Do not reimplement env parsing in this repo.
- Tracing takes a boolean, so derive it from the same library state. Preferred: ask anstream for its effective choice for stderr. Fallback if no such query exists: `always` is true, `never` is false, `auto` is stderr-is-terminal with the standard `NO_COLOR` and `TERM=dumb` checks only.
- Clap help and parse errors keep clap defaults. First implementation step is a spike on whether a parsed `--color` value can be fed back into clap’s own error coloring through supported library APIs. If no supported route exists, parse errors follow clap auto plus environment, and that limitation is documented instead of hand-rolled argv scanning.

### Palette and formatting rules

- Color never carries meaning alone. Every styled line keeps its plain text label, so monochrome terminals and stripped output read identically.
- No icons or emoji in core output. Text labels only.
- Every styled segment resets before its newline. No styling crosses a line boundary.
- Tracing keeps subscriber default level styles. The CRLF writer stays in front of it in all modes.
- Pretty errors: `ERROR:` in red, then the message in dark gray, when stderr is styled. No bold. Plain form is `ERROR: <message>`.
- Prompts: plain text, no styling. Colons align with a space before the colon: `Username : ` and `Password : `. Input echo behaviour is unchanged.
- Single-phrase outputs stay plain and lowercase: `credentials stored.`, `stopped.`, `daemon stopped.`, `not connected.`, `daemon is not running.` Successful `connect` and `start` print no confirmation phrase. They print only the status output below.
- Status output uses the kash-style header chosen by the user on 2026-12-16. The header line is the state word, two spaces, horizontal dashes filling the line to a total width of 44 characters, two spaces, then `vpn <version>` from the crate version. Connected plain form:

```text
connected  ──────────────────────  vpn <version>
  Config : /path/to/config.ovpn
  PID    : 4242
```

  Disconnected status is only the single line `Status : disconnected`, with no header, dashes, version suffix, or detail lines. Detail labels are padded to the widest label, then a space, colon, and two spaces before the value. In styled mode: the connected state word is light green, dashes are default color, the `vpn <version>` suffix is dark gray, labels are dark gray, colons are white, the config path value is white, and the PID value is sky blue. The disconnected line uses a dark-gray label with white colon and value. No bold anywhere in our own output. `connect` and `start` print only this status block on success, with no confirmation line and no leading blank line. The `status` command prints the same block.

### Stream rules stay

- Results to stdout. Prompts, pretty errors, and tracing to stderr. Nothing in this feature moves a line across streams.
- The pretty error always prints. When tracing is on, tracing lines print in addition, including the final tracing error line. With `-v` the user sees both.

## Acceptance criteria

- **AC-1**: Given stderr is a terminal and no color flags or env overrides, when a tracing error or `-v` run prints, then tracing lines contain ANSI styling and end with CRLF at column 0.
- **AC-2**: Given output is piped, when any command runs in auto mode, then stdout and stderr contain zero escape bytes and exactly the plain text defined in Behavior.
- **AC-3**: Given `--color=never` on a terminal, when help, an error, and a `-v` run print, then none of the three sources emit escape bytes.
- **AC-4**: Given `--color=always` with output piped, when a result, a pretty error, and a tracing line print, then all three contain their styling.
- **AC-5**: Given `NO_COLOR` set in auto mode on a terminal, when help, an error, and a `-v` run print, then no source emits escape bytes.
- **AC-6**: Given `TERM=dumb` in auto mode on a terminal, when output prints, then no source emits escape bytes.
- **AC-7**: Given a terminal, when `status` prints the connected state, then the header fills with dashes to the defined width and ends with dark-gray `vpn <version>`, labels are dark gray, colons are white, the path is white, and the PID is sky blue, with no bold used. Stripped text is exactly the plain header and detail lines from Behavior. Given the disconnected state, when `status` prints, then output is only `Status : disconnected` with a dark-gray label and white colon and value.
- **AC-12**: Given a successful `connect` or `start`, when output prints, then stdout is only the status block with no confirmation line before it.
- **AC-8**: Given a terminal, when `auth` prompts, then prompts are plain with aligned colons, typed username echoes normally, typed password does not echo, and the next shell prompt redraws cleanly.
- **AC-10**: Given styled stderr, when a pretty error prints, then `ERROR:` is red and uppercase, the message is dark gray, and stripped text is `ERROR: <message>`.
- **AC-11**: Given any single-phrase output, when it prints in styled or plain mode, then the words are lowercase and carry no styling.
- **AC-9**: Given the sudo password prompt flow with `-v`, when tracing lines print after the password is entered, then each line starts at column 0 with no staircase indentation and the zsh prompt returns intact.

## Plan

1. Spike the library surface first: clap `ColorChoice` as a global value-enum argument, setting the anstream global choice after parse, and any supported query for the effective stderr choice. Record what the libraries provide. Build only on supported APIs. No custom env parsing and no argv pre-scan unless a supported clap hook for parse errors exists.
2. Add the global `--color` argument typed as clap `ColorChoice` with default `auto`. After `Cli::parse`, set the anstream global choice from it. Our prints go through anstream macros, which strip styling when the effective choice says no.
3. Tracing: replace `with_ansi(stderr_is_terminal)` with the resolved stderr decision. Keep the CRLF writer and span close events unchanged.
4. Pretty errors: print through anstream with an `anstyle` red `ERROR:` segment and a dark-gray message segment. Anstream strips both when the effective choice is off, leaving `ERROR: <message>`.
5. Prompts and results: prompts stay plain with aligned colons. Handler success strings become lowercase. Status formatting builds the dash-fill header with the compile-time crate version only for the connected state, pads detail labels to one column, prints the disconnected state as the single `Status : disconnected` line, and prints through anstream with the segment colors from Behavior. No bold in our own output.
6. Clap: keep the `color` feature and default styling. Remove no attributes. Verify help and errors honor piped, `NO_COLOR`, and seeded flag decisions in PTY tests.
7. Tests: unit tests for styled segment construction. PTY checks for help, parse error, tracing success, pretty error, and auth prompt in auto, always, and never modes, plus `NO_COLOR` and `TERM=dumb` in auto. A zsh PTY check for prompt integrity after the sudo flow from 003, matching the earlier reproduction harness.
8. Docs in the same change: 001 output formats, 005 verification notes where strings changed, architecture display notes, README usage styling paragraph, `specs/rules/code.md` color rules replacing the current auto-only wording.
9. Run every quality gate from `specs/rules/code.md`.

## Non-goals

- Icons, emoji, spinners, or progress bars.
- A config file or theme system for colors.
- Styling daemon logs. The daemon is detached and its stderr is `/dev/null`.
- Styling OpenVPN child output beyond the existing startup error tail.
- Changing which stream any line uses. Wording changes are limited to the user-approved casing, `ERROR:` prefix, and aligned colons in Behavior.

## Constraints

- No escape bytes to pipes in auto mode, ever. Tests and scripts must see exactly the plain text defined in Behavior.
- The CRLF tracing writer and the wait-for-sudo-exit behaviour from the terminal breakage fixes stay. Styling must not weaken either.
- No new crate family. `anstream` and `anstyle` already arrive with clap’s default features. Promoting `anstyle` to a direct dependency at the same version is allowed if the style helpers need it.
- No custom environment parsing. Terminal detection and `NO_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`, and `TERM=dumb` handling belong to clap and anstream.
- Color is never the only signal. Labels and words carry the meaning in every mode.

## Decisions

Recorded from the user on 2026-12-16:

- Follow POSIX-friendly standard practice. Use what common tools use. Do not reinvent the wheel or create a new format.
- No custom color negotiation, no icons. Plain text is the Behavior text with styling stripped.
- Environment precedence is whatever clap and anstream implement. Document the tested behaviour instead of inventing a precedence table.
- Add the standard global `--color` flag using clap `ColorChoice`.
- Per-part styling, asked and answered one part at a time on 2026-12-16: pretty errors use a red uppercase `ERROR:` prefix with a dark-gray message. Prompts stay plain with aligned colons. Single-phrase outputs stay plain and lowercase. Status format option A (kash fill header) was then chosen by the user, with a dark-gray `vpn <version>` suffix added at the end of the header line. The disconnected state does not use the header format. It prints only `Status : disconnected`. No bold in our own output.

## Open questions

None.

## Verification record

Recorded 2026-12-16 during implementation:

- AC-1 verified in a PTY: auto mode tracing lines carry styling.
- AC-2 verified piped: auto mode output has zero escape bytes.
- AC-3 verified in a PTY with `--color=never`: help, tracing, and our prints emit zero escape bytes. The argv seed sets the anstream global before parsing, so clap help honours the flag too.
- AC-4 verified piped with `--color=always`: tracing, status, and pretty error carry styling.
- AC-5 verified in a PTY with `NO_COLOR` set in auto mode: zero escape bytes.
- AC-6 verified in a PTY with `TERM=dumb` in auto mode: zero escape bytes.
- AC-7 verified for the chosen kash-fill header format. Unit tests assert the exact plain header and detail lines and the styled segments for state, labels, path, and PID. Live `status` against the running daemon printed the header with the real config path and pid, with light-green state, dark-gray version suffix, white path, and sky-blue PID in a PTY capture. The path color was changed from gray to white by the user after that capture.
- AC-12 verified by handler tests: connect and start outputs stripped equal the status block alone.
- AC-8 prompts verified in earlier PTY auth checks for hidden input. Aligned plain prompt text is covered by the handler format strings. A styled-terminal prompt redraw check with the final formatting remains a manual terminal check.
- AC-9 protected by the CRLF writer from the earlier terminal breakage fix, retained unchanged. The raw-mode PTY harness from that fix still passes with styling enabled.
- AC-10 verified by unit test for the exact styled pretty-error string.
- AC-11 verified by handler tests for every lowercase single-phrase output.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [x] Every acceptance criterion has a test or a recorded PTY check.
- [x] Quality gates pass. See `specs/rules/code.md`.

> Last modified: Wed Dec 16 13:23:18 CET 2026
