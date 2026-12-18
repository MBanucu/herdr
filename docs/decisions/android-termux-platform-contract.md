# Android/Termux platform contract

Status: accepted
Origin: ported from the archived MBanucu/herdr-legacy fork (its issues
#67-#71, epic #58), without that fork's agent-behaviour or release-channel
machinery.
Implementation: #68 moved Android shell, path, temp/socket, update, and
service-monitor policy into `src/platform/android.rs` and removed Android target
branches from core modules. #69 added explicit capability outcomes and
fallbacks for shell/path selection, process/session inspection, open-file
inspection, PTY launch, WSL runtime probing, and self-update/background checks.
#70 records the portable-pty Android shell fallback as an indexed fork patch.
#71 documents supported environments, installation, updates, uninstallation,
build steps, limitations, and a verification checklist in
`docs/next/website/src/content/docs/android-termux.mdx`.

## Decision

Android/Termux support is a compile-time platform target selected by
`cfg(target_os = "android")`. Core modules consume platform capabilities and
values; they do not carry Android target checks.

Shared Unix and Linux-family implementations remain the base. Native Termux
behavior comes from an Android platform provider (introduced in #68/#69), not
from scattered `cfg!(target_os = "android")` branches. The Android provider owns
only Android-specific policy: shell defaults, Termux path and temp/socket
policy, disabled self-update/background update checks, disabled logind service
monitors, and platform capability flags. Build, CI, installer, and release
changes stay build-time Android support.

Policy is selected by compile-time target, not by runtime sniffing of Termux,
proot, or Android environment markers. Runtime filesystem checks are allowed
only for graceful degradation (for example, whether a fallback shell is
executable), never to choose the platform identity. A Linux binary running in a
proot distribution is therefore Linux, not Android, and cannot accidentally
receive Termux path policy.

## Supported environments

| Environment | Status | Assumptions and limitations |
| --- | --- | --- |
| Native Termux on Android, `aarch64-linux-android` | Supported | Artifact published on MBanucu/herdr releases. Android API 24+/bionic, NDK r28c build, Termux prefix `/data/data/com.termux/files/usr`, Termux `HOME` with XDG overrides honored. Shell defaults are Termux `sh`; portable-pty's Android fallback is tracked as patch 0005. No self-update or background update checks, no logind power/shutdown monitor, no SSH multiplexing, no `/tmp` fallback. Process facts depend on readable same-UID procfs; open-file/env/cmdline facts are best-effort. Clipboard requires an external helper and otherwise no-ops. Android/Termux process suspension and wake locks are outside Herdr's control. |
| Linux aarch64 glibc/musl binary in a proot distribution (for example proot-distro Debian/Ubuntu) | Not an Android target; ordinary Linux behavior | May run where Linux userland/binary compatibility exists, but is not tested or supported by the Termux contract. Uses Linux policy: `/bin/sh`, `/etc/ssh/ssh_config`, `/tmp` fallback, SSH multiplexing enabled, and normal Linux/package self-update policy. Must not be classified as native Termux. |
| Other Android terminal/shell environments (non-Termux terminal apps, adb shell, system shells) | Unsupported | The Android build assumes the Termux prefix. Core default pane/command shell is the Termux `sh` path; there is no `/system/bin/sh` fallback in core shell selection. Explicit config/`SHELL` overrides are best-effort only. |
| Non-aarch64 Termux (armv7, i686, x86_64) | Unsupported distribution | The installer rejects non-aarch64 Termux. `crates/ghostty-vt/build.rs` contains an x86_64 Android Zig target mapping for build configuration, but only `herdr-termux-aarch64` is built, published, installed, and supported. |
| Android GUI/AAB packaging, rooted system installs, Termux:API integration | Non-goal | Support is a Termux CLI binary only. |

## Capability contract

Core code consumes these capabilities without `target_os` conditionals.
"Shared" below means the existing Unix/Linux implementation; #68/#69 move the
Android overrides behind the provider boundary.

| Capability | Contract | Native Termux outcome | Owner |
| --- | --- | --- | --- |
| Shell, paths, PTY, process/open-file inspection, OS services, and self-update hooks | Core consumers read platform capability/policy values instead of target checks. Runtime environment probing is expressible only as a capability policy selector (for example WSL detection is disabled on Android). | `src/platform/android.rs` declares `Supported`/`BestEffort`/`Disabled` outcomes for Termux; a Linux binary in proot receives the ordinary Linux policy and `Supported` open-file inspection. | `src/platform/mod.rs` dispatcher plus provider modules. |
| Pane and command shell | Shell resolution order is configured `default_shell`, then non-empty `$SHELL`, then platform default. Detached custom commands, custom-command PTYs, and scrollback editor use the platform command shell. | Default pane/command shell is `/data/data/com.termux/files/usr/bin/sh`. Explicit config/`$SHELL` wins. | Android provider supplies default/command shell; shared Unix owns quoting and argv construction. |
| Config, state, and data directories | `XDG_CONFIG_HOME`/`XDG_STATE_HOME` win; otherwise `$HOME/.config/herdr` and `$HOME/.local/state/herdr`; sessions and sockets live under the config directory; `HERDR_CONFIG_PATH` still overrides the config file. | Same shared Unix resolution using Termux `HOME`. No Android-specific path constant; the `AppPathPolicy` hook declares XDG and home fallback support. | Shared Unix/config I/O; no Android branch. |
| PTY and terminal | Unix PTY backend plus vendored libghostty terminal. Core launches explicit shell/argv and consumes shared Unix resize, signal, and grid behavior; pane launch checks the platform PTY capability and fails cleanly when disabled. | Bionic libghostty built through the Android NDK/libc description; shared Unix PTY behavior (`Supported`). | Shared Unix PTY; build-time Android support in `crates/ghostty-vt/build.rs`. |
| Process and foreground-job inspection | Platform returns foreground jobs from procfs (`stat`, process group, `tty` foreground group, bounded task/children walk), cwd, argv, start token, live pane process group, available shell, session process IDs, and signal helpers. | Shared Linux `/proc` implementation. Same-UID procfs facts are required for process-based agent/foreground detection; if unreadable, the probe degrades without panic or mis-attribution. Android provider declares `BestEffort`; #69 gates probes through the capability and tests empty/unusable procfs fallback. | Shared Linux procfs; Android provider declares the capability outcome. |
| Process open-file inspection | `process_open_file_paths` is best-effort `/proc/<pid>/fd` enumeration: unreadable descriptors and non-path targets are skipped, and pid 0 or unreadable directories return empty. Never an error and never required for a session to work. | Best-effort (`BestEffort` on Android, `Supported` on Linux, `Disabled` on macOS/Windows). Consumers must cope when open-fd evidence is empty or unreadable. `environ`/`cmdline` reads are likewise optional facts. | Shared Linux; no core consumer yet. |
| Self-update | Manual `herdr update` and startup `auto_update` follow a platform update policy. Disabled means fail explicitly before network/channel work and skip background checks entirely. | Disabled: `self_update` returns an explicit error pointing at the install-script/package-manager update flow; `auto_update` returns before logging, fake-version handling, network access, or update-ready events. CLI help surfaces the limitation and `channel set` prints the out-of-band update guidance instead of attempting self-update. Users update out-of-band via the installer/package manager. | Android provider supplies update policy; `src/update.rs`, app scheduling, and CLI consumers use it. |
| OS services and server lifecycle | Shared Unix supports direct detached daemon startup via `setsid` and `getsid` detached-server identity. Platform service monitors may return `None` when the host has no supported service manager. | Detached server supported by shared Unix. No logind system D-Bus power or shutdown monitor; both monitors are disabled/`None`. No launchd/systemd unit integration. | Android provider returns disabled service handles; logind adapters are Linux-only. |
| SSH and remote bridge | Shared Unix owns SSH transport, remote bridge, control sockets, and SSH-agent helpers. Platform supplies SSH config paths, multiplexing policy, and temp/socket path policy. | System SSH config is `/data/data/com.termux/files/usr/etc/ssh/ssh_config`; SSH multiplexing is disabled because OpenSSH `%C` expansion plus staging suffix exceeds the Unix socket path limit; `/tmp` is never used as a fallback base; remote bridge endpoint stays in the private temp directory and reports an overlong path instead of choosing `/tmp`. Remote bridge idle timeout capability is advertised. | Shared Unix transport plus Android path/socket policy. |
| Clipboard | Shared Linux helper commands are best-effort with a bounded timeout; missing helpers return `false`/`None`. | Degraded; no guaranteed clipboard helper in Termux. | Shared Linux helper path; no Android branch. |

Existing `PlatformCapabilities` remain: `live_handoff` and
`direct_terminal_attach` are true on Unix (including Android), and
`preserve_legacy_doubled_escape_input` is false on Android. #68/#69 extend the
capability surface for Android-sensitive behavior rather than adding raw
conditionals to core callers.

## Ownership boundaries

- **Shared Unix** (`src/platform/mod.rs`, `unix_common.rs`, `ssh_agent.rs`,
  `remote_bridge.rs`, `unix_image_files.rs`, `client_state.rs`) owns POSIX
  primitives, signals, PTY plumbing, sockets, file replacement, SSH transport,
  quoting, terminal grid/input behavior, and detached daemon startup.
- **Shared Linux-family implementation** (`src/platform/linux.rs`, module
  `linux/clipboard.rs`) owns procfs process/session inspection, Linux shell
  quoting/argv helpers, deleted-binary launch resolution, and clipboard helper
  execution. It serves both Linux and Android; Android differences are supplied
  as policy values/replacements instead of internal `cfg!(target_os = "android")`
  checks.
- **Android provider** (new/consolidated in #68/#69, for example
  `src/platform/android.rs`) owns only Android/Termux policy: default pane and
  command shells, Termux SSH config path, disabled SSH multiplexing, no `/tmp`
  fallback, disabled self-update/background update checks, disabled logind
  monitors, and capability flags. Core modules (`src/pane.rs`, `src/update.rs`,
  etc.) contain no Android target branches after #68.
- **Build/release/install surfaces** are target-specific by design and remain
  outside runtime platform branching: `crates/ghostty-vt/build.rs`, Termux
  workflows, release asset wiring, `distribution/install.sh`, and
  release manifest scripts.
- **Vendor code** keeps at most tracked fork patches; see the portable-pty
  decision below.

## Portable-pty shell fallback decision

`vendor/portable-pty/src/cmdbuilder.rs` currently has a local Android
`get_shell()` fallback returning `/data/data/com.termux/files/usr/bin/bash` when
that path is executable and `/system/bin/sh` otherwise, instead of the passwd
database lookup. It affects portable-pty's injected `SHELL` base environment
when `SHELL` is absent and its default-program/fallback shell resolution.

Core pane selection already resolves config/`$SHELL`/platform default and passes
a concrete shell to portable-pty; login-shell mode also sets `SHELL` explicitly.
The vendor fallback is only a safety net and must not become the primary source
of core shell policy.

Disposition (#70, implemented): keep the behavior while core passes an explicit
shell, tracked as
`vendor/patches/portable-pty/0005-android-termux-shell-fallback.patch` with an
entry in `vendor/portable-pty.patches.md` (rationale, vendored base, touched
files, verification, removal condition). Upstream `wezterm` main still uses only
the passwd lookup, so no upstream fix is available yet. No untracked vendor
divergence is accepted.

## Self-update decision

Self-update and background update checks are intentionally disabled for the
Android target. `herdr update` fails explicitly with no network or channel
mutation, and startup does not check for updates, save release notes, or emit
update-ready events. Updates are installed out-of-band (installer/package
manager). #69 aligned the error/help/channel guidance to the install-script or
package-manager update flow without re-enabling in-app self-update; #71
documents that flow in the Android and Termux guide. Re-enabling Android
self-update requires a documented atomic
replacement path compatible with Termux/bionic and tests, and is not in scope
here.

## Existing Android branches and changes inventory

| Location / site | Current behavior | Classification | Disposition |
| --- | --- | --- | --- |
| `src/platform/android.rs` / `src/platform/mod.rs::DEFAULT_PANE_SHELL` | Selected by the platform dispatcher from `android::DEFAULT_PANE_SHELL` on Android, otherwise `/bin/sh`. | Runtime capability policy. | Done in #68; platform-neutral `pane::default_pane_shell` consumer kept. |
| `src/platform/mod.rs` cfg gates adding Android to Linux/macOS/shared sets: `launch_executable` exclusion, `detach_server_daemon_command`, `current_process_is_detached_server_daemon`, `REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED`, `linux` module selection, `fallback` exclusion, `available_pane_shell_from_job`, `is_powershell_process_name`, `interactive_unix_shell_command`, `process_agent_hint` fallback, `parse_agent_env_hint`, and related test cfgs | Android compiles the Linux-family provider and shared Unix helpers. | Compile-time platform wiring. | Replace ad-hoc `linux, android` lists with explicit provider selection over shared Unix/Linux base in #68; preserve behavior. |
| `src/platform/android.rs` disabled `monitor_host_power` / `monitor_host_shutdown`; `src/platform/linux.rs` Linux-only `shutdown` and `power` modules; `linux/power.rs` zbus logind watcher | Logind adapters compile only for Linux; Android returns disabled `None` monitors explicitly, and the fallback covers only other targets. | Compile-time service policy. | Done in #68. |
| `src/platform/linux.rs::command_shell` | Reads `platform::command_shell()` from the platform dispatcher; Android supplies Termux `/usr/bin/sh`, shared Linux keeps `/bin/sh`. | Runtime capability policy. | Done in #68. |
| `src/platform/unix_common.rs::remote_ssh_config_paths` | Reads platform SSH path and multiplexing policy; Android supplies Termux `usr/etc/ssh/ssh_config` and disables multiplexing. | Runtime path/socket policy. | Done in #68. |
| `src/platform/unix_common.rs::create_remote_ssh_config_dir` | Reads platform SSH temp-fallback policy; Android skips the `/tmp` fallback base. | Runtime temp/socket policy. | Done in #68. |
| `src/platform/unix_common.rs::remote_bridge_endpoint_path` | Reads platform remote-bridge temp-fallback policy; Android keeps the private-temp short path and overlong-path error. | Runtime temp/socket policy. | Done in #68. |
| `src/update.rs::self_update` and `::auto_update` | Consume `platform::self_update_disabled_message()` and `platform::background_update_checks_enabled()`; no Android branch remains in core. | Runtime capability policy. | Done in #68; no-network/no-background-check behavior and error wording preserved. |
| `src/pane.rs` production `default_pane_shell` | Uses `crate::platform::DEFAULT_PANE_SHELL`; no Android target branch. | Shared consumer. | Keep. |
| `src/platform/android.rs` provider contract test | Asserts the Termux default shell uses the Termux prefix and policy disables host services. | Platform-owned provider test. | Added in #68; core `pane.rs` Android test removed. |
| `src/platform/mod.rs` tests `detached_custom_command_preserves_unix_login_shell_flag`, `pane_custom_command_builder_preserves_unix_shell_flag`; `src/platform/linux.rs` scrollback test | Tests select the expected shell through `platform::command_shell()`. | Platform-owned test expectation. | Updated in #68. |
| `vendor/portable-pty/src/cmdbuilder.rs::get_shell` | Android fallback returns Termux `bash` if executable, else `/system/bin/sh`; tracked by `0005-android-termux-shell-fallback.patch`. | Tracked vendor fork patch. | Done in #70: indexed in `vendor/portable-pty.patches.md` with rationale, removal condition, reverse-apply check, and Android branch tests (see portable-pty decision). |
| `crates/ghostty-vt/build.rs` | Maps `aarch64-linux-android`/`x86_64-linux-android` to Zig API 24 targets; passes `LIBGHOSTTY_VT_ANDROID_LIBC` via `--libc`. | Build-time platform support. | Keep; build contract documented in the Android and Termux guide (#71). x86_64 mapping does not imply supported distribution. |
| `.github/workflows/termux-aarch64.yml` | Reusable NDK/API 24/Zig cross-build producing `herdr-aarch64-linux-android` artifact; verifies bionic/linker64 and 16 KiB page flags. | CI/build support. | Keep; build commands documented in #71. |
| `distribution/install.sh` | Detects Linux+`uname -o = Android` as `termux`; rejects non-aarch64; requires `termux-aarch64` manifest URL/SHA-256; default install dir `$PREFIX/bin`. | Installer platform policy. | Keep; the Android and Termux guide documents install/upgrade/uninstall and aligns with update message. |
| `scripts/changelog.py`, `scripts/release.py`, `scripts/test_changelog.py`, `scripts/test_unix_installer.py` | Optional `termux-aarch64` asset target/name, release asset validation, manifest parsing tests, and installer Termux tests. | Release/manifest/installer support. | Keep; update with release/installer changes; `termux-aarch64` remains optional in manifest schema. |

## Follow-up implementation plan

1. **#68 — platform/provider isolation (implemented).** Introduced the Android
   provider over the shared Unix base + Linux-family implementation, moved
   shell/temp/SSH path/update policy out of `unix_common.rs`, `linux.rs`,
   `update.rs`, and platform tests, made Android return disabled service
   monitors explicitly, and removed core Android target branches while
   preserving non-Android behavior.
2. **#69 — capability-gated behavior (implemented).** Added
   `CapabilitySupport` outcomes (`Supported`/`BestEffort`/`Disabled`) for
   process/session inspection, open-file inspection, PTY launch, app paths, host
   monitors, self-update/background checks, and WSL probing. Core/consumers
   (config paths, pane PTY launch, update scheduling/CLI guidance,
   discovery, Linux-family procfs probes) consume the platform policy instead of
   Android conditionals. procfs probes degrade to `None`/empty
   on missing or unusable procfs. Added cross-target capability/fallback tests
   and Linux-family procfs fallback tests; no runtime Termux/proot sniffing was
   added.
3. **#70 — portable-pty patch tracking (implemented).** Recorded the Android
   shell fallback as indexed fork patch
   `vendor/patches/portable-pty/0005-android-termux-shell-fallback.patch`.
   `vendor/portable-pty.patches.md` documents its rationale, vendored base,
   removal condition, and verification; `scripts.test_vendor_portable_pty`
   checks index metadata and reverse-application, and the patch adds Android
   shell-selection branch tests. Upstream `wezterm` main still uses only the
   passwd shell lookup.
4. **#71 — user documentation (implemented).** Added
   `docs/next/website/src/content/docs/android-termux.mdx` with Japanese and
   Simplified Chinese translations, covering supported environments,
   installation, updates, uninstallation, build commands, limitations
   (including disabled self-update) and a Termux
   verification checklist. Linked from the install guide, troubleshooting,
   documentation landing page, and staged READMEs.

## Explicit non-goals

- Android GUI/AAB packaging, non-Termux terminal support, or root/system
  installers.
- Runtime detection of Termux/proot/Android markers as platform policy.
- Re-enabling in-app self-update on Android.
- Adding CLI screen-classification or detection-engine tests.
- Changing non-Android platform behavior.
