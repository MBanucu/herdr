# Features of feat/socket-only-integration

This file describes the branch `feat/socket-only-integration` at commit
`ff4ce36a` ("Merge branch 'feat/client-overlay-events' into
feat/socket-only-integration"), compared against upstream herdr at
`fc0f99a5`. The branch integrates Michael Banucu's fork work into one
deployable line. Each feature group below names its source branch and key
commits, its protocol implications, and what is deliberately not included.
A generated commit list against upstream sits at the end, so the human
explanation and the mechanical truth stay together.

## Socket-only machines with plugin ownership

Source branch: `feat/socket-only-machines`, merged in `219cede3`, key
commits `6f77050f`, `57b6284a`, `4324ba1f`, `3e70d640` and `7b79884b`.
Saved machines are label plus absolute API socket path plus enabled plus an
optional owning plugin, and `herdr machine add` takes only `--socket` with
optional `--label` and `--plugin`. SSH targets and `--remote` are rejected
with migration hints, list and status print aligned tables with plugin
attribution, and the core invokes the owning plugin's `machine-health` and
`machine-teardown` actions so each transport plugin owns its whole
lifecycle. The SSH transport is deleted from the core: `src/remote.rs`, all
of `src/remote/`, the ssh-agent and remote-bridge platform code are gone,
and legacy SSH catalogs fail to load with a migration error naming each
legacy machine while leaving the catalog file unmodified. Transport
plugins live in their own repositories (herdr-plugin-ssh,
herdr-plugin-tailscale, herdr-plugin-adb) and are deliberately not part of
this branch. The machine model itself does not change the wire protocol.

## Termux and Android platform layer

Source branch: `feat/termux-platform`, key commit `91c9b101`. Herdr runs
natively on Android under Termux, with the platform layer for sockets,
process handling and detection that Android requires and a pinned ARMv8-A
baseline so the binary does not silently require newer CPU features. This
group has no protocol implications. A published termux-aarch64 release
asset and manifest are deliberately not part of this branch yet.

## Freebuff agent identity and lifecycle integration

Source branch: `feat/termux-platform`, key commits `ed1ff18f`, `626583ab`
and `fa91bea1`. Freebuff is recognised as an agent kind in the hard-coded
identity list, so its self-reported state wins over the screen-detection
idle fallback, and the integrations list carries a freebuff lifecycle
plugin target. Agent sessions reported under the OSC 7501 program status
are anchored to the pane that reported them. This group is identity only:
it deliberately does not give Freebuff full-lifecycle authority over herdr
state, and it does not change the wire protocol beyond the turn events
below.

## Turn events, session_ready and notification dedupe

Source branch: `feat/termux-platform`, key commits `bb3a5888`, `160818b4`,
`71fa7c2b`, `ec059986` and `ce0b2ad5`. Panes can report typed agent turn
events (prompt accepted, turn started, blocked, resumed, completed) with a
turn id and a shared monotonic sequence, and `agent prompt --wait` settles
exactly on the turn for capable panes instead of guessing from screen
state. An explicit `session_ready` signal marks when the agent's chat
surface accepts input, finished notifications are deduplicated, startup
idle is suppressed, and no completion is reported before session_ready or
turn evidence. Prompting Freebuff sends focus-gained first, so a terminal
focus-out cannot silently swallow the Enter. This group raises the private
protocol to 23, where upstream `fc0f99a5` speaks 22, so clients and
servers must both come from this line to talk to each other.

## Opencode restore

Source branch: `feat/termux-platform`, key commits `912ef9c7` and
`73b716de`. Opencode panes restore correctly after a server restart,
including fresh sessions relaunched without a session and `/new` sessions
whose stored session is cleared so the fresh screen restores fresh instead
of resurrecting the old conversation. This group has no protocol
implications.

## Client overlay events

Source branch: `feat/client-overlay-events`, merged in `ff4ce36a`, key
commit `22f09843`. The attached client reports the currently open overlay
kind centrally after each input batch, the server stores it and emits
`client.overlay_changed` for plugin hooks and `events.subscribe`, and
`herdr client overlay` answers polling. Only the attached client shell can
report, so plugins cannot spoof overlay state, and reporting goes only to
servers that advertise support and fails silently otherwise. Known limits
are deliberate: with multiple clients the last report wins, and an overlay
that appears without input is reported on the first subsequent input. This
group adds API surface but does not raise the protocol beyond 23.

## Plugin platform fixes

Source branches: `feat/termux-platform` and `feat/socket-only-machines`,
key commits `0e100618`, `4f07c013`, `f8d02962` and `2d0aaebb`, the same two
fixes cherry-picked on both lines before the merge. Plugin file locks use
libc `flock` on Unix because Rust's `File::lock` is unsupported on Android
and made plugin install and list fail there. Android is a proper plugin
platform in manifests instead of being reported as Windows, so plugins can
declare android actions and install through this core. Neither fix changes
the wire protocol.

## Deliberately not included

The SSH, Tailscale and ADB transport plugins are separate repositories,
not part of this branch, because the socket-only design keeps transports
out of the core. Windows behaviour of socket machines is unverified, and
named pipes are the intended Windows equivalent rather than implemented
here. Translations of the socket-only documentation are not included; the
English next docs are updated. Nothing in this branch is an upstream pull
request: herdr accepts implementation pull requests only from approved
contributors, so the design discussions are the upstream route.

## Commits versus upstream fc0f99a5

Generated with `git log --oneline fc0f99a5..ff4ce36a`:

```text
ff4ce36a Merge branch 'feat/client-overlay-events' into feat/socket-only-integration
219cede3 Merge branch 'feat/socket-only-machines' into feat/socket-only-integration
22f09843 feat(client): report overlay open/close to the server
2d0aaebb fix(plugins): add android as a plugin platform
f8d02962 fix(platform): use libc flock for plugin file locks on unix
4f07c013 fix(plugins): add android as a plugin platform
0e100618 fix(platform): use libc flock for plugin file locks on unix
7b79884b docs: document socket-only machines and machine hooks
3e70d640 test(client): cover socket machine lifecycle, drop SSH transport tests
57b6284a refactor(client)!: make saved machines socket-only with plugin ownership
4324ba1f feat(cli): print machine list and status as aligned tables
b6ddc7fb docs: document socket machines
6f77050f feat(client): support socket endpoints as saved machines
e4b7e325 feat(cli): print machine list and status as aligned tables
a45388ac docs: document socket machines
6af52a38 feat(client): support socket endpoints as saved machines
73b716de fix(restore): clear opencode session on /new so fresh screen restores fresh
912ef9c7 feat(restore): relaunch fresh opencode panes without a session
fa91bea1 fix: anchor agent sessions reported under OSC 7501 program status
626583ab feat(integrations): add freebuff lifecycle plugin target
ce0b2ad5 fix(agent-prompt): send focus gained before prompting freebuff
ec059986 fix(notifications): no completion before session_ready or turn
71fa7c2b fix(notifications): dedupe finished, suppress startup idle, add session_ready
160818b4 feat: settle agent wait on turn events for capable panes
bb3a5888 feat: add typed agent turn events with exact prompt wait
234c61cd fix: require stable idle before prompt wait settles
91c9b101 feat: add android/termux platform support
ed1ff18f feat: recognize freebuff as an agent kind
```
