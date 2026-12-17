# Spec: OpenBSD DNS handling for `update-resolv-conf` up/down scripts

- **ID**: 008-openbsd-resolvconf-updown
- **Status**: implemented
- **Last updated**: 2026-12-17

## Summary

Many ready-made `.ovpn` configs (for example ProtonVPN's) carry
`up /etc/openvpn/update-resolv-conf` and `down /etc/openvpn/update-resolv-conf`
directives. That script is Linux-only: it is a bash script that feeds the DNS
servers pushed by the VPN server into Linux `resolvconf(8)`. Neither bash
(with that shebang), `/sbin/resolvconf`, nor `/etc/openvpn/` exists on a stock
OpenBSD install, so on OpenBSD the connection dies at startup
(`openvpn exited during startup`, `--up` script failing with
`/etc/openvpn/update-resolv-conf: No such file or directory`) — or, where the
existing no-op fallback does engage, the tunnel comes up but the pushed DNS
servers are silently never applied. This feature makes the daemon generate an
OpenBSD-native replacement script that hands the pushed nameservers to
`resolvd(8)` through `route(8)` nameserver proposals (the mechanism OpenBSD
itself uses), and withdraws that proposal when the tunnel goes down.

## Problem and motivation

Reported 2026-12-17 from the user's OpenBSD machine (after the 003
elevation fix made the daemon start there at all):

> The vpn config files use the up down script — I get
> `Error: openvpn exited during startup`. `--up` script fails with
> `/etc/openvpn/update-resolv-conf: No such file or directory`. That's
> because OpenBSD doesn't have those scripts. The wrapper should have a
> way to make it work even on OpenBSD.

Two distinct failures hide in that one report, and both need fixing:

1. **Hard failure at startup.** OpenVPN exits during its startup grace
   window because its `--up` script cannot run. The daemon surfaces this
   (correctly) as `openvpn exited during startup: <output tail>` from
   `spawn_child` in `src/daemon.rs`.
2. **Silent DNS loss (the latent form of the same bug).** Where the
   current no-op fallback engages, OpenVPN runs `exit 0` and the tunnel
   comes up — but the server-pushed `dhcp-option DNS` values in the
   `foreign_option_*` environment are never applied. The user's resolver
   keeps using whatever `/etc/resolv.conf` already had: at best stale
   LAN DNS (slow, sometimes unreachable inside the tunnel), at worst DNS
   resolution leaking outside the VPN.

If we don't build this, OpenBSD users must hand-edit provider configs
(deleting the `up`/`down` lines they don't understand) and still get no
pushed DNS. Editing configs is explicitly out of the wrapper's scope
(`specs/CONSTITUTION.md`), so the wrapper itself must absorb this
platform difference, the same way it already absorbs the missing-script
case with a generated fallback.

## User stories

- As a user on OpenBSD with a provider `.ovpn` that references
  `update-resolv-conf`, I want `vpn connect` to succeed, so that I don't
  have to edit provider configs per-OS.
- As a user on OpenBSD, I want the DNS servers pushed by the VPN server
  to actually be used while connected, so that name resolution matches
  the tunnel I paid for.
- As a user on OpenBSD, I want my previous DNS settings back after
  `vpn stop`, even if OpenVPN dies ungracefully, so that disconnecting
  never leaves my resolver pointing at a dead VPN nameserver.

## Root cause analysis

### How the error is produced today

The spawn path in `src/daemon.rs` (`prepare_spawn_args`, `spawn_child`):

1. `prepare_spawn_args` scans the top-level config file line by line.
   For each `up <path>` / `down <path>` directive it checks
   `referenced.exists()` (absolute as-is, or relative to the config's
   directory). Only when the script is **missing** does it append a CLI
   override `--up <config_dir>/scripts/openvpn-fallback.sh` (a generated
   `exit 0` script, `ensure_fallback_script`). When the script **exists**,
   no override is added and OpenVPN runs the config's own script.
2. OpenVPN is started as `openvpn --config <path> <extra args>` as root
   (the daemon is elevated). After the tunnel device opens, OpenVPN
   execs the `--up` script with `script_type=up`, `dev=<tun-device>`,
   and the pushed options as `foreign_option_1='dhcp-option DNS …'`,
   `foreign_option_2=…`, etc. in its environment.
3. `spawn_child` watches the child for a 1 second startup grace. If the
   child exits inside the grace, the daemon replies with an error built
   from the captured output tail: `openvpn exited during startup: …`.
   That is the exact error line the user sees.

So the failure requires the config's Linux script to be reached by
OpenVPN at step 2. Why the step-1 fallback did not stop it on OpenBSD
has several candidate explanations (Phase 0 of the plan discriminates
between them; the fix is designed to cover all of them):

- **H1 — the script file exists on the OpenBSD box but cannot run.**
  If `/etc/openvpn/update-resolv-conf` was copied there (provider
  installer, manual copy), `exists()` is true and no override is added.
  OpenVPN then execs it directly: with the canonical `#!/bin/bash`
  shebang and no bash installed at that path, the kernel returns ENOENT
  for the *interpreter*, which OpenVPN reports against the script path
  itself — matching the reported message byte-for-byte. Even with bash
  present, the script then fails on missing `/sbin/resolvconf`.
  **Ruled out 2026-12-17:** the user confirmed `/etc/openvpn` does not
  exist on the OpenBSD box (OpenVPN 2.7.8), so H1 is not the branch
  taken there — but the fix still covers it, because a copied Linux
  script must not be preserved either.
- **H2 — the directive is in a place the scanner doesn't see.**
  The scanner reads only the top-level file once. An `up`/`down` in an
  included file (`config …` directive), in a quoted path containing
  spaces (tokenisation by whitespace), or otherwise mis-shaped would
  be missed while OpenVPN still honours it from the config.
- **H3 — the override is added but can never take effect. CONFIRMED
  root cause.** OpenVPN's option parser verifies each `--up`/`--down`
  script's existence and accessibility *at the moment the directive is
  parsed* and aborts with `Options error: --up script fails with
  '…': No such file or directory` on the first missing script —
  before later options (including our CLI `--up` override appended
  after `--config`) are ever processed. This is long-standing OpenVPN
  behaviour (documented in the OpenVPN community forum thread
  "Overriding ovpn file options on command line?": any `--up` naming a
  nonexistent file kills parsing in any order, and the only fix is to
  process/comment-out the `up`/`down` lines in the config file itself
  before invoking OpenVPN). That explains the reported error exactly
  on a box with no `/etc/openvpn`, and it means the 002 no-op fallback
  never worked against a real OpenVPN binary — it was only ever
  exercised against the recording fake in tests. A missing
  `script-security 2` would additionally keep even a reachable script
  from being called, which the fix addresses by appending
  `--script-security 2` whenever a substitution is made (approved,
  Open question 3). **Design consequence: substitution must happen by
  rewriting the config the daemon passes to OpenVPN (a sanitized copy
  with targeted lines replaced), not by CLI override alone** — see
  Behavior.
- **H4 — a stale daemon.** A daemon started from an older binary keeps
  serving (known deviation in `specs/rules/architecture.md`): if it
  predates the fallback feature, its spawn logic has no replacement
  behaviour at all. (Unlikely here for a first OpenBSD run, but cheap
  to rule out in Phase 0.)

### Why the canonical script cannot work on OpenBSD

The canonical script (Debian's `/etc/openvpn/update-resolv-conf`,
essentially identical in ProtonVPN's scripts repository, fetched
2026-12-17) does exactly one job: translate pushed `dhcp-option`
values into a `resolvconf(8)` snippet.

```sh
#!/bin/bash
# Parses DHCP options from openvpn to update resolv.conf
# To use: up /etc/openvpn/update-resolv-conf ; down /etc/openvpn/update-resolv-conf
[ -x /sbin/resolvconf ] || exit 0
case $script_type in
up)
  for optionname in ${!foreign_option_*} ; do        # bash indirect expansion
    option="${!optionname}"
    # split into part1=dhcp-option part2=DNS|DOMAIN|DOMAIN-SEARCH part3=value
    # collect DNS -> nameservers, DOMAIN/DOMAIN-SEARCH -> search list
  done
  R="search …" + "nameserver …" lines
  echo -n "$R" | /sbin/resolvconf -a "${dev}.inet"   # register snippet for ${dev}
  ;;
down)
  /sbin/resolvconf -d "${dev}.inet"                 # unregister snippet
  ;;
esac
exit 0   # forced: resolvconf exit 6 would otherwise kill OpenVPN
```

Every load-bearing piece is Linux-specific:

| Canonical script needs | OpenBSD reality |
| --- | --- |
| `#!/bin/bash` interpreter | base system has no bash; `/bin/sh` is not bash (no `${!var}` indirect expansion, no `[[ ]]`) |
| `/sbin/resolvconf` command and its per-interface snippet store (`-a <dev>.inet`/`-d`) | no `resolvconf(8)` command at all |
| `/etc/openvpn/update-resolv-conf` installed by the distro package | the `.ovpn` config references a path the OS never creates |
| resolvconf regenerates `/etc/resolv.conf` from snippets + local file | `/etc/resolv.conf` is owned by **`resolvd(8)`**, which arbitrates nameserver *proposals* from dhcpleased/slaacd/iked/manual `route` messages and re-blends user-edited lines; direct edits are rewritten |

### The OpenBSD-native equivalent

`resolvd(8)` (since OpenBSD 6.9) collects nameserver proposals sent
over the routing socket and writes `/etc/resolv.conf` in priority
order, then appends user-edited lines. Proposals can be sent manually
with `route(8)` (man.openbsd.org route(8)):

```text
route nameserver <interface> [<address> ...]
    Broadcast a list of up to five nameserver address proposals to
    resolvd(8) … to update the list of nameservers for the given
    interface in resolv.conf(5). If no address is given, a request to
    remove the nameservers for the given interface is sent.
```

This slots into the same up/down shape:

- **up:** `route nameserver <dev> <dns1> [dns2 …]` — proposes (replacing
  any previous list for that interface) with static-proposal priority,
  above dhcpleased/slaacd proposals, so VPN DNS wins while connected.
- **down:** `route nameserver <dev>` — withdraws; `resolvd` removes
  those servers and the pre-VPN ones (still proposed by
  dhcpleased/slaacd, and any user-edited lines) take over again.

Prior art: `vpnc-scripts` (OpenConnect) added exactly this backend in
2021 (`modify_resolvconf_resolvd`: `/sbin/route nameserver $TUNDEV
<dns…>`, restore: `/sbin/route nameserver $TUNDEV`), gated on
`rcctl check resolvd`. We follow that shape, generated by the daemon
instead of installed system-wide.

Two semantic gaps vs the canonical script, both needing a decision
(see Open questions):

- **Search domains.** `route nameserver` proposals carry addresses
  only. The canonical script also emits a `search …` line from
  `DOMAIN`/`DOMAIN-SEARCH` options. There is no proposal channel for
  search domains; the only route is editing `/etc/resolv.conf`, whose
  `search` line `resolvd` preserves as a user-edited line and re-blends
  around its proposals.
- **Privilege at down time.** The `--up` script runs pre-privilege-drop
  (root, can use `route`), but `--down` runs *post* `--user` drop
  (main openvpn(8) man: "your --down script will also run at reduced
  privilege"). A config with `user`/`group` directives would leave the
  down script unable to withdraw the proposal. A daemon-side safety
  net (daemon is root; withdraws from a small state file on
  stop/reap/shutdown) covers both that and SIGKILL'd OpenVPN, whose
  down script never runs at all.

## Behavior

Because OpenVPN's parser aborts on the first missing `--up` script
(H3 above), CLI overrides alone cannot substitute a script. The
mechanism for every substitution in this feature is therefore a
**sanitized config copy**: when any directive needs replacing, the
daemon writes a copy of the config (mode `0o600`, beside the socket
auth file, deleted with the child state like the auth file) with only
the targeted `up`/`down` lines rewritten to point at the generated
script (quoted absolute path), passes `--config <copy>` instead of
the original, and appends `--script-security 2`. The user's original
config file is never modified. `status` keeps reporting the original
config path. When nothing needs replacing, no copy is made and the
original path is passed exactly as today. Lines inside inline
`<…>…</…>` blocks are never rewritten.

| Situation (per `up`/`down` directive) | Behavior |
| --- | --- |
| OpenBSD, script basename is `update-resolv-conf` (any extension, e.g. `update-resolv-conf.sh`), **whether or not the file exists** | Line rewritten in the sanitized copy to the generated OpenBSD script (below): on `up`, propose all pushed `dhcp-option DNS` values via `route nameserver <dev> …`; on `down`, withdraw via `route nameserver <dev>`. |
| Any platform, script missing, basename is not `update-resolv-conf` | Line rewritten in the sanitized copy to the existing generated no-op fallback script. (This also *fixes* the 002 fallback against real OpenVPN, which the CLI-override form never survived — see H3.) |
| Any platform, script exists and is not `update-resolv-conf` | Untouched: line copied verbatim, and if nothing else changed, no copy is made at all. |
| Non-OpenBSD, `update-resolv-conf` referenced | Existing rules: exists → untouched (Linux distro script runs); missing → no-op fallback line in the copy. No regression. |

Observable behavior and invariants:

- `vpn connect` / `vpn start` with such a config on OpenBSD succeeds
  (tunnel up) and, while connected, `/etc/resolv.conf` lists the pushed
  nameservers first (as proposals for the tunnel interface, e.g.
  commented as `# resolvd: tun0` entries alongside the usual sources),
  ahead of dhcpleased/slaacd servers.
- The generated script is written under `<config_dir>/scripts/` next
  to the existing fallback, mode `0o755`, name
  `openbsd-update-resolv-conf.sh`. Like the fallback it is created by
  the (root) daemon; if the user already replaced that exact file it
  is left alone — same convention as the fallback script.
- The script is POSIX `sh` (`#!/bin/sh`), needs no bash and no new
  crates, calls the absolute path `/sbin/route`, and always exits 0
  after reporting problems on stderr (matching the canonical script's
  forced-`exit 0` workaround: a DNS hiccup must not kill the tunnel).
- No pushed DNS (`foreign_option_*` without any `DNS`): the up script
  proposes nothing and exits 0 — it must **not** call bare
  `route nameserver <dev>`, which means *withdraw*.
- More than five pushed DNS servers: propose the first five
  (`route` accepts up to five; the resolver uses at most five),
  in pushed order, de-duplicated.
- Repeated `up` invocations (restart/renegotiation) re-propose
  idempotently; `resolvd` replaces the interface's list per proposal.
- `down` withdraws the proposal; if the down script cannot withdraw
  (privilege drop) or never runs (child killed), the daemon-side
  cleanup (if approved, Open question 4) withdraws it from recorded
  state on stop/reap/shutdown.
- If `unwind(8)` is running, `resolvd` comments proposed servers out
  and points the resolver at `127.0.0.1`; whether the VPN servers are
  then used depends on unwind's own forwarder configuration. This is
  documented, not papered over (see Edge cases).

### Translated script (approved shape)

Approved 2026-12-17 with the Open-question decisions below: nameservers
only (Q1), `update-resolv-conf` basename only (Q2),
`--script-security 2` appended on substitution (Q3), daemon-side
cleanup via the state file written here (Q4), exit 0 with a stderr
message on failure (Q5).

```sh
#!/bin/sh
# Generated by openvpn-wrapper for OpenBSD. Do not edit; regenerated as needed.
# Replaces the Linux /etc/openvpn/update-resolv-conf script: instead of
# resolvconf(8) snippets, propose the pushed nameservers to resolvd(8).
set -f
ROUTE=/sbin/route
# State file the daemon (root) uses to withdraw this proposal if the
# down script cannot or never runs. Sibling of this script.
state_file=${0%/*}/openbsd-resolvconf.state
[ -n "$dev" ] || exit 0

case $script_type in
up)
	nameservers=""
	count=0
	i=1
	while :; do
		eval "option=\${foreign_option_$i-}"
		[ -n "$option" ] || break
		i=$((i+1))
		set -- $option
		[ "$1" = "dhcp-option" ] || continue
		[ "$2" = "DNS" ] || continue
		case $3 in
		''|*[!0-9a-fA-F.:%]*) continue ;;
		esac
		case " $nameservers " in
		*" $3 "*) continue ;;
		esac
		nameservers="$nameservers $3"
		count=$((count+1))
		[ "$count" -lt 5 ] || break
	done
	if [ -n "$nameservers" ]; then
		if $ROUTE nameserver "$dev" $nameservers; then
			printf '%s\n' "$dev" > "$state_file" 2>/dev/null || true
		else
			echo "openvpn-wrapper: failed to propose nameservers to resolvd" >&2
		fi
	fi
	;;
down)
	$ROUTE nameserver "$dev" ||
		echo "openvpn-wrapper: failed to withdraw nameservers from resolvd" >&2
	rm -f "$state_file"
	;;
esac
exit 0
```

Notes: POSIX-substitute for the canonical script's bash indirect
expansion is a bounded `eval` loop over `foreign_option_1..N`
(OpenVPN emits them contiguously); `set -f` stops glob expansion of
unquoted splitting; DNS tokens are charset-validated (they arrive
server-controlled) and passed as quoted argv to `route`, never through
a shell again; `DOMAIN`/`DOMAIN-SEARCH` are intentionally ignored
(Q1: nameservers only); `$dev` comes from OpenVPN's environment (its
absence means we were not called by OpenVPN — exit 0 as a no-op); the
state file contains only the device name, one line, for the daemon
cleanup in the plan.

### Edge cases and failure modes

- `resolvd` not running (`rcctl check resolvd` fails): `route
  nameserver` broadcasts to nobody; proposal simply never lands in
  `/etc/resolv.conf`. Script still exits 0. (Detecting this in the
  daemon and warning is possible follow-up, out of scope here.)
- `unwind` running: proposals are commented out by `resolvd` and the
  resolver uses local unwind; VPN DNS may not be consulted. Manual
  verification step on the OpenBSD box must record which mode the
  user's machine is in; if unwind is in use, document the
  `unwind.conf` forwarder route in the feature's verification record
  instead of silently pretending DNS was applied.
- Config drops privileges (`user`/`group`): up still runs as root and
  can propose; down may run unprivileged and fail to withdraw —
  covered by the daemon-side cleanup if approved (Open question 4),
  otherwise documented manual withdraw command
  (`doas route nameserver <dev>`).
- OpenVPN child SIGKILLed / daemon SIGKILLed: down script never runs.
  Daemon-side cleanup covers the daemon-alive cases; a dead daemon
  leaves the proposal until manually withdrawn or reboot (proposals
  are in-memory in `resolvd` routing-socket state, not persisted).
- Pushed DNS includes IPv6 addresses: accepted by the charset check
  and by `route nameserver`; ordering preserved.
- Malformed/hostile `foreign_option_*` values (glob chars, shell
  metacharacters, empty): rejected by charset validation or harmless
  word-splitting under `set -f`; never evaluated.
- Config references the script by relative name (`update-resolv-conf`
  resolved against the config dir or PATH): basename matching covers
  it regardless of existence, so the OpenBSD replacement still engages.
- `script-security` below 2 in the config: OpenVPN refuses
  user-defined scripts (including ours). See Open question 3.
- Script file pre-created by the user at the generated path: left
  untouched, matching the existing fallback convention — which also
  gives users an escape hatch to hand-tune the translation.

## Acceptance criteria

- **AC-1**: Given an OpenBSD target, a config with
  `up /etc/openvpn/update-resolv-conf` + `down /etc/openvpn/update-resolv-conf`
  where that file does **not** exist, when the daemon spawns OpenVPN,
  then the recorded child args contain `--config <sanitized-copy>`
  (not the original path) and `--script-security 2`; the copy's
  `up`/`down` lines point at the generated OpenBSD script (not the
  no-op fallback); and the original config file on disk is unchanged.
- **AC-2**: Given an OpenBSD target and the same config where
  `/etc/openvpn/update-resolv-conf` **does** exist (H1), when the
  daemon spawns OpenVPN, then the copy still points at the generated
  OpenBSD script (existence no longer preserves the Linux script).
  Given a non-OpenBSD target with the same existing file, then no
  copy is made and the original path is passed unchanged.
- **AC-3**: Given any target and a config whose `up`/`down` scripts are
  missing with other names, when the daemon spawns OpenVPN, then a
  sanitized copy is used whose lines point at the existing no-op
  fallback script (successor to `missing_up_down_scripts_use_fallback`
  in `src/daemon.rs`, updated to the copy mechanism — the old
  CLI-override form cannot survive OpenVPN's parse-time check, H3).
- **AC-4**: Given any target and a config whose existing
  non-`update-resolv-conf` `up`/`down` scripts exist, when the daemon
  spawns OpenVPN, then no copy is made (original `--config` path) and
  the child args are as before.
- **AC-5**: Given the generated script run with `script_type=up`,
  `dev=tun0` and env `foreign_option_1='dhcp-option DNS 10.8.0.1'`,
  `foreign_option_2='dhcp-option DNS 10.8.0.2'`,
  `foreign_option_3='dhcp-option DOMAIN example.com'`, when it runs
  (with `/sbin/route` stubbed by a recording double in tests), then
  route is invoked exactly as `nameserver tun0 10.8.0.1 10.8.0.2` and
  the script exits 0.
- **AC-6**: Given the generated script run with `script_type=up` and no
  `foreign_option_*` DNS values, when it runs, then route is not
  invoked at all and the script exits 0.
- **AC-7**: Given the generated script run with `script_type=down` and
  `dev=tun0`, when it runs, then route is invoked exactly as
  `nameserver tun0` (withdrawal) and the script exits 0.
- **AC-8**: Given seven distinct pushed DNS values, when the up script
  runs, then route is invoked with only the first five, in order,
  duplicates removed.
- **AC-9**: Given the full flow on OpenBSD hardware (manual check):
  `vpn connect` with a Proton-style config containing a resolvable
  pushed DNS, then `/etc/resolv.conf` shows the pushed servers as
  `resolvd` proposals for the tunnel interface ahead of the LAN
  servers, DNS resolution works, and after `vpn stop` the proposals
  are withdrawn and the pre-VPN servers are back in effect. The
  unwind-running variant is recorded distinctly (see Edge cases).
- **AC-10**: Given a connection whose up script recorded state, when
  the OpenVPN child is killed without running its down script and the
  daemon reaps/stops it, then the daemon withdraws the recorded
  interface's proposal via `/sbin/route nameserver <dev>` and removes
  the state file (approved Phase 2). Given no state file, cleanup is
  a no-op.
- **AC-11**: Given `-v` on OpenBSD with a substituted config, the
  captured OpenVPN output tail no longer contains
  `/etc/openvpn/update-resolv-conf: No such file or directory`, and a
  startup failure for other reasons still surfaces its tail unchanged.

## Non-goals

- Editing, generating, or installing provider `.ovpn` configs, or
  installing anything under `/etc/openvpn/` (constitution scope limit;
  the whole point is that the wrapper needs no system files).
- Handling pushed DNS on Linux/macOS: Linux keeps using its distro
  `update-resolv-conf` when present (existing fallback otherwise);
  macOS config handling is a separate future feature if ever needed.
- Search-domain (`DOMAIN`/`DOMAIN-SEARCH`) application, unless Open
  question 1 decides otherwise.
- Configuring or requiring `unwind(8)`/`resolvd(8)`; detecting their
  absence beyond the script's natural no-op.
- Replacing arbitrary user up/down scripts (route installers etc.) —
  only the well-known DNS script name is intercepted, and only on
  OpenBSD.
- Shelling out from Rust to `route(8)` on the normal path (that is
  the Open question 4 safety net only).

## Constraints

- Platforms stay OpenBSD/Linux/macOS (constitution). The OpenBSD DNS
  substitution is OpenBSD-only. The sanitized-copy *mechanism* is
  platform-independent and also carries the existing no-op fallback
  for missing scripts on Linux/macOS — identical end behavior
  (fallback script runs), but via copy instead of the CLI override
  that OpenVPN's parser defeats (H3). Configs needing no substitution
  pass the original path with unchanged arguments on every platform.
- POSIX `sh` only in the generated script: no bashisms (no indirect
  expansion, no `[[ ]]`, no arrays). It must run under OpenBSD
  `/bin/sh`.
- Absolute `/sbin/route` in the generated script (root execution;
  never trust an inherited `PATH` for the privileged command).
- No new crates (prefer std and existing dependencies,
  `specs/rules/code.md` §4); the decision logic is a small pure
  function in `src/daemon.rs`, testable by injecting the target OS —
  the same pattern as `elevation_program_with` in `src/main.rs` — so
  AC-1–AC-4 run on macOS too, not only under `#[cfg(target_os)]`.
- Generated scripts live in `<config_dir>/scripts/` mode `0o755`,
  created by the elevated daemon like the existing fallback;
  credentials rules unaffected (no credential data in scripts, logs,
  or the state file).
- The daemon remains the only elevated process; the script proposal
  and withdrawal both happen via OpenVPN's own up/down hooks (plus,
  if approved, the daemon's cleanup on stop/reap/shutdown).
- Any deviation: none from the constitution. This feature does
  deviate from one recorded *preference* — 002's "missing scripts get
  a no-op fallback" — only for the named Linux DNS script on OpenBSD,
  where a no-op is the bug being fixed; 002's spec gets a pointer to
  this feature in the same change.

## Implementation plan

**Phase 0 — reproduce and pin the branch (on the OpenBSD box, before
coding).** Capture: the config's `up`/`down`/`script-security`/`dev`/
`user` lines; `ls -l /etc/openvpn/update-resolv-conf` and its first
line if present; `command -v bash resolvconf route`; `ls -l
~/.config/openvpn-wrapper/scripts/`; and `vpn -v connect <config>`
output tail. This discriminates H1–H4 above and confirms the
assumption that `/sbin/route` proposal syntax matches the installed
OpenBSD version (also sanity-check with `doas route nameserver tun99
1.1.1.1` + `route monitor`/resolv.conf inspection + withdraw, on a
scratch interface name). Record findings in this spec's verification
section; amend hypotheses if contradicted.

**Phase 0 outcome:** user confirmed `/etc/openvpn` absent on OpenBSD
2.7.8 (H1 out); H3 confirmed by OpenVPN parser behaviour above. Full
Phase 0 paste waived by the user; remaining items (exact config
lines, `route nameserver` sanity check) fold into the manual
verification in Phase 4.

**Phase 1 — sanitized-copy substitution (`src/daemon.rs`).**
1. Generalise `ensure_fallback_script` into `ensure_generated_script`
   (name + body under `<config_dir>/scripts/`, mode `0o755`, only if
   absent); keep the no-op fallback body byte-identical.
2. Add the OpenBSD script body as a `const &str` (approved shape
   above).
3. Pure decision function `(basename, exists, is_openbsd) ->
   Keep | Fallback | OpenbsdResolvconf`: OpenBSD +
   `update-resolv-conf*` → OpenbsdResolvconf regardless of existence;
   else missing → Fallback, exists → Keep. Unit-testable on any host.
4. `prepare_spawn_args` becomes prepare-with-copy: scan lines
   (skipping comments and inline `<…>` blocks), rewrite only
   substituted `up`/`down` lines to `up "<abs generated path>"`
   (quoted, backslash/quote escaped), and if anything changed write
   the sanitized copy (mode `0o600`, beside the auth file:
   `auth_file` path with `.ovpn` extension), remember it in `State`
   for cleanup in `clear_child_state`, and pass `--config <copy>`
   plus `--script-security 2` to the child. No change → original
   config path, no copy, no extra args (AC-4). `status` continues to
   report the original config path.
5. Spawn-error paths (`spawn()` failure, early exit, `try_wait`
   error) run the same cleanup as stop (Phase 2 withdraw, then
   clear child state) instead of leaking the auth file / copy.

**Phase 2 — daemon-side withdrawal safety net (approved).** The up
script records only `<dev>` (one line) to the sibling state file
`openbsd-resolvconf.state` after a successful proposal; the down
script withdraws and removes it. `State` gains an async
`cleanup_dns_state` step — validate the recorded device name
(single token, no path separators), run `/sbin/route nameserver
<dev>`, remove the state file — called from `stop_child` (all
branches), the spawn-failure paths, `reap_exited` (now async), and
through `stop_child` on daemon shutdown. Idempotent; no state file
→ no-op. Withdrawal failure logs a warning naming the manual command.

**Phase 3 — tests (`src/daemon.rs` test module).**
- Decision-function table tests (AC-1–AC-4) incl. `.sh` suffix
  variants, relative names, quoted paths, existing-file H1 case.
- Spawn integration with the existing recording fake `openvpn`
  (pattern from `missing_up_down_scripts_use_fallback`, updated to
  the copy mechanism): args contain `--config <copy>` and
  `--script-security 2`; copy content has substituted lines and the
  original file is unchanged; OpenBSD simulation via the injected
  target-OS parameter.
- Script execution tests (AC-5–AC-8): write the generated script to a
  temp dir with `/sbin/route` string-replaced by a stub `route`
  executable that records argv, run it with `sh` under controlled
  env (`script_type`, `dev`, `foreign_option_*`), assert recorded
  argv and exit 0. This runs on macOS/Linux CI and on OpenBSD.
- State-file cleanup test with a stub route (AC-10): pre-seeded state
  file → cleanup invokes `nameserver <dev>` on the stub and removes
  the state; missing state → no invocation. (The route path is a
  const, so the test injects it the same way the stub-route script
  tests replace `/sbin/route` in a temp copy — cleanup takes the
  route binary as a parameter/internal helper.)

**Phase 4 — docs and gates.** Update `specs/rules/architecture.md`
§4 (generated scripts line) and §7 (add the OpenBSD up/down known
issue as resolved-with-manual-verification-pending), add a pointer
from `specs/features/002-daemon/spec.md` post-implementation fixes,
run `cargo fmt --all -- --check`, `cargo clippy --all-targets
--all-features -- -D warnings`, `cargo test --all-features`, then the
manual OpenBSD checklist (AC-9/AC-11) and record results here.

## Open questions — resolved 2026-12-17 by the user

- [x] **1. Search domains → nameservers only.** `DOMAIN` /
  `DOMAIN-SEARCH` ignored in v1; revisit only if short-name resolution
  through the VPN is missed in manual verification.
- [x] **2. Substitution scope → `update-resolv-conf` basename only**
  on OpenBSD. Other missing scripts keep the no-op fallback.
- [x] **3. `script-security` → append `--script-security 2`** whenever
  a substitution copy is passed to OpenVPN.
- [x] **4. Daemon-side cleanup → include it** (Phase 2 state-file
  safety net).
- [x] **5. Failure policy → exit 0, report on stderr.** A failed
  proposal must not kill the tunnel (canonical script's workaround).
- [x] **6. Phase 0 diagnostics → partially supplied:** user confirmed
  `/etc/openvpn` does not exist on the OpenBSD box (OpenVPN 2.7.8),
  ruling out H1 and confirming H3's branch. Remaining Phase 0 items
  are covered by the manual verification checklist (Phase 4).

## Verification record

- 2026-12-17 automated (macOS): `cargo fmt --all -- --check`, clippy
  `-D warnings`, and `cargo test --all-features` pass (48 tests),
  covering AC-1–AC-8 and AC-10 (decision table, sanitized-copy
  content, generated-script execution against a stub `route`,
  daemon cleanup).
- 2026-12-17 manual OpenBSD verification (AC-9/AC-11): not yet
  recorded. The user directed proceeding on 2026-12-17 without
  supplying OpenBSD results; the Phase 4 checklist (connect shows
  proposals in `/etc/resolv.conf`, resolution works, stop withdraws,
  unwind mode noted) remains the open follow-up, following the 003
  precedent of recording a pending manual check.

## Definition of done

- [x] Every open question is resolved.
- [x] Status is `approved` before implementation starts.
- [ ] Every acceptance criterion has a test or a recorded manual
  check. Tests reference the AC ID.
- [x] Quality gates pass (2026-12-17, on macOS: fmt/clippy/test, 48 tests). See `specs/rules/code.md`.
- [ ] Manual OpenBSD verification (AC-9/AC-11) recorded, including
  whether `unwind` was running.

> Last modified: Thu Dec 17 13:38:26 CET 2026
