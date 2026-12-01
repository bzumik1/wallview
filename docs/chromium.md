# Chromium as the default kiosk engine

Plan for making Chromium the default kiosk engine with WebKit as a switchable fallback (Jakub's decision, 2026-12-01). Status (2026-12-01): **design reviewed and decided; the Chromium tree build (PR 1) is implemented, nothing else, and nothing is written to a panel.** It continues PR #18 (Chromium as an optional engine, 2026-11-27) and is tracked in #60. The design went through five review rounds by an embedded Linux, a Chromium/Wayland and a Home Assistant/security expert on Fable 5.2, who cross-checked each other's findings, until none of them had findings left.

## Starting point

- PR #18 (`t3-mac/chromium-fallback`, `dc38ded`, 19 commits behind `main`): `tools/build-chromium-root.sh` (debootstrap trixie, `chromium cage seatd` + Mesa, `mkfs.erofs`, about 480 MiB, Chromium 156, unpinned), `tools/install-chromium.sh` (raw write to `system`), `wallview-chromium` (EROFS from `system`, profile on `userdata` with `mkfs.ext4` on any failed mount, `chroot` + `seatd-launch -- cage -- chromium` as root with `--no-sandbox --disable-web-security`), selection in `S99` through `/data/wallview/browser`, `killall cage` in the agent and `panel-config.sh`, a `flipmon` fix, measurements.
- Measurements (`docs/performance.md`, missed vblanks in the drag window, climate / settings / lights): Chromium 156 10.0 / 8.0 / 9.1 %, WebKit with PR #9 4.8 / 4.0 / 2.6 %, WebKit on `main` 21.6 / 41.0 / 6.2 %. Speedometer 3.1 +26 % for Chromium, tap to dialog 0.91 against 1.04 s, memory 624 against 736 MB. The Chromium numbers were taken as root, with Chromium's thread priorities in effect. Jakub on 2026-11-29: Chromium is "noticeably better".
- Development panel, read only on 2026-12-01: `system` (1536 MiB) holds the Chromium root of 2026-11-27, `userdata` (3558 MiB) its ext4 (label `wallview-browser`). Kernel: `USER_NS`, `PID_NS`, `NET_NS`, `SECCOMP_FILTER`, `CGROUP_PIDS`, `CPUSETS` on; `PSI` and `ZRAM` off; no cgroup file system mounted. No RTC. `/etc/resolv.conf` → `/run/resolv.conf`. `renderD128` mode 0666; `card0`, `card1` group `video` (display and Panfrost, numbering by probe order). 1948 MiB RAM, 1173 MiB available with WebKit running, no swap.
- `main` since PR #18: `wallview-touch` (`S35`, uinput "WallView touchscreen", `EVIOCGRAB` on the Hynitron device, 120 Hz resampling with prediction); `S99` sends `SIGUSR1` to `wallview-splash`, which drops DRM master and exits at the first change of the CRTC's primary framebuffer, without a timeout.
- Other work this plan has to fit:
  - OTA (#54, PR #55 `docs/ota.md`, approved): slots A = `stback`, B = `system`, 1 GiB each, boot image at 0, EROFS at 64 MiB (up to 960 MiB); one raw slot image per RAUC bundle; download into RAM; trial with mark-good by 9:00 uptime; release images are a separate tag-triggered variant; the first write to `system` is migration step M2.
  - Reliability (#50, PR #51, running on the development panel, not merged): `wallview-health` finds the browser with `pidof wallview-browser`, checks the heartbeat `/run/wallview/browser.alive` (`<boot seconds> <pid>`) with a first-heartbeat grace from process age, kills with `kill -9`, reboots after `KILL_LIMIT=3` kills in 1800 s.
  - Touch (PR #22 draft, #25, claude.ai thread).

## Goals and non-goals

Goals: a production image shows Chromium by default; it is built reproducibly in CI and kept current with Debian security updates; it runs unprivileged with its sandbox; it is supervised as well as `wallview-browser`; it survives OTA updates and rollbacks and never turns a broken release into a "good" one; WebKit stays in every image and can be selected from Home Assistant; sign-in works without weakening web security, for both engines.

Not in this plan: patching or rebuilding Chromium; locked 60 fps (measurement-driven work after the switch, see [tuning](#after-the-switch-tuning)); `/data` on `userdata`; hardening the agent's other loopback listeners (separate issue, see [security notes](#security-notes)).

## Architecture

```
host (Buildroot rootfs)                          kiosk namespace (Debian tree, pivot_root)
  seatd (init script, VT-less)                     init (PID 1, root, parent-death signal)
  cage (init script, user compositor, patched) <-- chromium (user kiosk, sandbox on)
    libinput, DRM master, Wayland socket             renderers, GPU process (Debian Mesa)
    wallview-ui on top (panel UI work, #63)
  wallview-kiosk supervisor (root, host PID ns)
    DevTools pipe, status file, heartbeat, pidfile, start counters
  wallview-agent: pairing and token custody; control socket in /run to the supervisor
```

## Decisions

Each decision lists the options and the recommendation. Jakub left the decisions to the implementing team (2026-12-01); the team took every recommendation below, after five review rounds, see [decisions](#decisions-2026-12-01).

### D1. Where Chromium lives

| Option | For | Against |
|---|---|---|
| **A. Debian tree inside the slot rootfs**, merged at slot-image assembly | no change to the OTA slot format, the loader interface or the initramfs; one image and one signature; Chromium and the code that starts it always match; a rollback restores both | every bundle carries Chromium (about 690 MiB instead of about 240 MiB); possible only in A/B images (the legacy `cache` slot has 256 MiB) |
| B. Separate EROFS inside the slot at a fixed offset | Chromium region byte-stable between releases | changes the slot format, fixed boundaries, a second mount and verification path; adaptive updates only help with streaming anyway |
| C. Own partition with its own A/B and update path | small OS bundles | Chromium updates are just as big; no atomic match with the OS; a second update mechanism; a bad Chromium breaks both slots |
| D. Build Chromium in Buildroot | one build system | no package, hours and about 100 GB per build |

**Recommendation: A.** The Chromium workflow publishes the tree as a deterministic tarball with manifest; the slot assembly verifies it against the SHA-256 in the repository's pin file, unpacks it under `/usr/lib/wallview/chromium` and runs the one `mkfs.erofs` of the slot (ownership and xattrs come from the tarball, not from `--all-root`). Until the development panel is migrated, a **development override** runs the same tree as an EROFS file on the `userdata` file system, loop-mounted, only in development images (D9's variant file). The override is for function tests; memory, cold-start and soak numbers count only from the slot layout. The `system` partition is not used; `tools/install-chromium.sh` is removed.

### D2. How the Chromium tree is built

- CI workflow on `ubuntu-24.04-arm` running `tools/build-chromium-root.sh` with **mmdebstrap** (several suites, `SOURCE_DATE_EPOCH`) against **snapshot.debian.org** at a timestamp pinned in the repository, `trixie` + `trixie-security`, keyring pinned by hash, `Check-Valid-Until=false`, apt retries, the `.deb` set cached under the pin.
- Contents: `chromium`, `chromium-l10n` (the `cs` UI), `dbus-x11` (satisfies GTK's session bus dependency, so `dbus-user-session` does not pull systemd into the tree) and their dependencies (Mesa, fonts including `fonts-liberation` and `fonts-noto-color-emoji`), `ca-certificates`; no cage, seatd or udev (D3a). A `kiosk` user (1100) and a shared `wayland` group (1101) with fixed IDs that the Buildroot rootfs uses too. Package list with versions (`/usr/share/wallview/chromium-packages.txt`), the upstream Chromium version (`chromium-version`, compared with the profile's `Last Version`) and the snapshot timestamp written into the tree. The Chromium policies are not in the tree: they come from the Buildroot rootfs (D9), so a policy change does not need a new tree.
- Determinism: files that depend on date or host are removed or normalised (`/var/log`, `/var/cache`, apt lists, `machine-id`, `*-old`, ldconfig aux cache, shadow last-change, fontconfig/mime/gdk-pixbuf caches). CI compares the tarball's SHA-256 with a second build, and a scheduled rebuild on another day (which also proves the snapshot is still fetchable). Bit identity is a goal, not a release blocker; the pin and the manifest are the requirement.
- Sandbox test in CI: the tree is entered the way the panel enters it (mount namespace + `pivot_root`, not `chroot`) and Chromium runs headless with the sandbox on; the runner's AppArmor restriction on unprivileged user namespaces is lifted for that step.
- Security updates: a weekly scheduled workflow compares the pinned `chromium` with `trixie-security` and opens an issue to bump the pin; the bump goes through the build, a panel test and an OTA release. Accepted cost: one to two weeks of lag and a full bundle per Chromium update. If Debian ends Chromium security support for trixie early (as it did for bullseye), the suite moves to the next stable with a full re-run of acceptance and the performance matrix.
- Licensing (public repository, Debian binaries in release bundles): each pin's corresponding sources (`apt-get source --download-only` for the manifest) are archived as release assets, split to stay under GitHub's 2 GiB per asset.
- Retention and integrity: workflow artifacts expire after 30 days, so the tarball, manifest and sources of a pin are release assets keyed on the pin hash; the pin file in the repository carries the tarball's SHA-256, and everything that consumes it verifies it.
- Size: report per package; CI gates on the tree size and, with OTA, on the EROFS and bundle size.

### Building the tree (implemented)

- `buildroot/board/wallview/chromium/pin`: `SNAPSHOT` (a snapshot.debian.org timestamp at least a day old, so no late import can change what it resolves to) and `TAR_SHA256` (SHA-256 of the uncompressed tar, so a zstd update cannot change it); `packages`: the package list; `keys/`: the Debian 13 archive, security and release keys (fingerprints `04B54C3CDCA79751B16BC6B5225629DF75B188BD`, `5E04A1E3223A19A20706E20F9904613D4CCE68C6`, `41587F7DB8C774BCCF131416762F67A0B2C39DE4`, checked on 2026-12-01 against the `debian-archive-keyring` package of trixie, whose index was verified with the Debian 12 keys from Ubuntu's keyring package).
- `tools/build-chromium-root.sh` (Linux with `mmdebstrap`, `erofs-utils` ≥ 1.7, `zstd` and sudo; `OUT`, `ROOT`, optional `CACHE` for the `.deb` files): writes `chromium-root-<SNAPSHOT>.tar.zst` (the tree for slot assembly), `.tar.sha256`, `.erofs` (the development override, made from the same tar), `.packages.txt` and `.sources.txt` (source packages including `Built-Using`) to `OUT`. It normalises what depends on the build host or date: `/etc/shadow` last-change, `/dev`, `/run`, `/tmp`, `/var/log`, `/var/cache` (the fontconfig cache is rebuilt in the profile at first start; to be measured on the panel), apt's own state, `machine-id`, mtimes newer than the snapshot. It prints the tool versions, the largest packages and which packages pull in systemd, udev or D-Bus.
- `tools/chromium-sandbox-check.sh <tree>` (root): enters the tree with a PID and mount namespace and `pivot_root`, starts headless Chromium as `kiosk` without capabilities and with no-new-privileges, and checks from the host that a renderer has seccomp mode 2, no capabilities, no-new-privileges, its own user, PID and network namespaces and a confined root directory.
- `tools/chromium-sources.sh <sources.txt> <dir> [--print-uris]`: downloads (or only resolves) the Debian source packages of a tree from the pinned snapshot with apt, verified with the pinned keys.
- `.github/workflows/chromium-root.yml`:
  - on pull requests and `main` it builds twice on separate runners and fails unless both uncompressed tars are identical and equal `TAR_SHA256`; the first round runs the sandbox check after its results are uploaded, and a separate job checks that every source package resolves in the snapshot, so `main` never publishes a tree whose sources cannot be archived. Only the first round uses the `.deb` cache; the second downloads everything, so a poisoned cache cannot go unnoticed (apt accepts a cached file by size).
  - on `main` it verifies the tarball against `TAR_SHA256` again and publishes it with its package and source lists as release `chromium-root-<SNAPSHOT>-<first 12 hex of TAR_SHA256>`; an existing release is checked, never overwritten. The corresponding Debian sources go to release `chromium-sources-<SNAPSHOT>-<…>` as one tar split into 1900 MiB parts. Integrity rests on `TAR_SHA256` in the repository, not on the releases, which any workflow with write access could change; consumers verify.
  - weekly it rebuilds the pin (reproducibility, snapshot still fetchable) and opens an issue when trixie has a newer `chromium` than the pin.
- Bumping: set `SNAPSHOT` to a newer timestamp at least a day old, push, take the tar SHA-256 from the build jobs' summary, set `TAR_SHA256`, push again; review the package list diff.

### D3. Compositor and isolation

**D3a. Compositor.**

| Option | For | Against |
|---|---|---|
| **A. cage, wlroots, seatd and libinput from Buildroot on the host; only Chromium in the Debian tree**, connected through the Wayland socket | patches have a home (`BR2_GLOBAL_PATCH_DIR`): run without a primary client, `wallview-ui` as a top client (panel UI work), later late latching and fractional scale; the kiosk namespace needs no input nodes, no `/run/udev`, no root process; touch hotplug and DRM handover stay in code we build | one full Buildroot rebuild in CI; Mesa loaded twice (tens of MB, to measure); dmabuf between two Mesa builds and direct scanout must be re-checked; the 2026-11-27 numbers must be re-measured |
| B. Debian's cage, seatd and udev inside the namespace (PR #18) | no Buildroot change | seatd as root inside the namespace, `/run/udev` and input nodes exposed to `kiosk`; cage cannot be patched without a source build in the Chromium workflow |

**Recommendation: A.** Chromium 156 needs `wl_compositor`, `wl_subcompositor`, `xdg_wm_base`, `wp_viewporter`, `wp_presentation`, `zwp_linux_dmabuf_v1` (v4 feedback) and `wl_seat` with touch; cage 0.2 on wlroots 0.18 provides them (Buildroot 2026.02.3's versions to be checked).
- seatd and cage are ordinary init-script services, started at boot whether or not a dashboard URL is configured, and independent of the browser: the on-panel screens (`wallview-ui`, panel UI work #63) are a Wayland client of cage, stacked above the browser.
- seatd runs with `SEATD_VTBOUND=0`; its socket group holds only cage's user and `wallview-ui`'s, never `kiosk`. Chromium's namespace never talks to seatd; it only connects to cage's Wayland socket.
- cage patches in `buildroot/patches/cage/`: running without a primary client (this work); a top layer for the client whose socket peer is `wallview-ui`, the privileged protocols (virtual keyboard and pointer, screencopy, export-dmabuf, gamma, output management, DRM lease, foreign toplevel) offered only to it, and the first output commit held until its surface maps, with a timeout (written by the panel UI work on top of the same pinned versions).
- WebKit stays on direct DRM: when the configured or fallback engine is WebKit, the kiosk stops cage before `wallview-browser` starts.
- cage runs as `compositor` with primary group `wayland` and umask 007, so its socket is `compositor:wayland` 0770; its runtime directory is 0750 `compositor:wayland`. Only the socket file is bind-mounted into the namespace, and Chromium gets `WAYLAND_DISPLAY` as its absolute path; `kiosk` gets the `wayland` group by numeric GID.
- `WLR_DRM_DEVICES` is set from the display controller's `/dev/dri/by-path` link (PR 5 checks that eudev creates it), otherwise from the card whose sysfs driver is the display controller's, never `card0`/`card1` by number; without a match the supervisor fails loudly instead of letting wlroots choose.

**D3b. Isolation of Chromium.**

- Chromium runs as `kiosk` with its normal sandbox (namespaces + seccomp-bpf). The setuid `chrome-sandbox` is not installed.
- `chroot` cannot be used: `clone(CLONE_NEWUSER)` fails with `EPERM` in a chroot (`user_namespaces(7)`, Chromium `credentials.cc`). The supervisor creates the init with `clone(CLONE_NEWPID | CLONE_NEWNS)` (not `unshare`, which would move later children such as cage into the namespace). The init sets `PR_SET_PDEATHSIG(SIGKILL)`, confirms through a pipe from the supervisor that its parent is still alive (`getppid()` is 0 in a namespace init), makes `/` recursively private, bind-mounts the Debian tree onto itself, and mounts:
  - a fresh `/proc`;
  - a minimal `/dev` (not `nodev`): `null`, `zero`, `random`, `urandom`, `renderD128`, `/dev/fd` → `/proc/self/fd`, a 1777 `/dev/shm` capped at 512 MiB;
  - `/sys` read-only;
  - the resolver (the directory, or the file if its writer truncates in place), the resolved `/etc/localtime`;
  - the Wayland socket, the profile directory, the generated policy directory;

  then `pivot_root` and `MNT_DETACH` of the old root, so `/data/wallview` and host process arguments are not visible. No network namespace (Chromium uses the host's network). If Debian's Mesa does not find Panfrost with only `renderD128`, the first test of PR 7 shows it and the Panfrost card node is added visible but not accessible.
- The init stays root as PID 1 of the namespace, keeps its parent-death signal, reaps children and exits when Chromium exits, which ends the namespace. After `pivot_root` it does the remaining mounts (including a tmpfs `XDG_RUNTIME_DIR` owned by `kiosk`) and forks the Chromium process, which inherits the DevTools pipe descriptors and does, in this order: rlimits (`RLIMIT_NICE` 30, so Chromium's compositor and GPU threads get nice −8 and audio nice −10 as when it ran as root, `platform_thread_linux.cc`; `RLIMIT_RTPRIO` 0); empty capability bounding set (needs `CAP_SETPCAP`, so before the UID change); `setgroups`/`setgid`/`setuid`; `PR_SET_NO_NEW_PRIVS`; `exec`. `HOME` and the Mesa shader cache are on the profile.
- The supervisor spawns the init from its main thread, since the parent-death signal follows the spawning thread. cage is not its child: its init script drops it to `compositor` after emptying the bounding set.
- GPU sandbox on Panfrost is an open risk (the Mali preloading in Chromium is ChromeOS-only). Tests run with `--gpu-sandbox-failures-fatal`. If it fails, the only permitted fallback is `--disable-gpu-sandbox`, recorded as a named residual risk; never `--no-sandbox`.
- The supervisor stays in the host PID namespace. DevTools PIDs are namespace PIDs; it maps them through `NSpid` when needed and never writes them out.

### D4. Sign-in, pairing and token custody

Today `launcher.html` (a `file://` page) sends cross-origin requests to Home Assistant: `POST /api/wallview/pair` and the manual sign-in (`/auth/providers`, `/auth/login_flow`). WebKit allows it with universal access from file URLs, Chromium only with `--disable-web-security`, which disables the same-origin policy for all dashboard content. `/auth/login_flow` and `/auth/providers` are not CORS-enabled in Home Assistant (only `/auth/token` and `/auth/revoke` are).

| Option | For | Against |
|---|---|---|
| **A. Token custody in the agent:** the agent redeems pairing codes itself, keeps the refresh token and has the browser open the integration's hand-over page | no cross-origin requests from a local page; no integration change; no re-pairing on engine switch, fresh profile or rollback | an HTTPS client in the agent (OTA needs it anyway); a control channel between agent and browser supervisor |
| B. The agent serves the launcher on loopback and proxies the sign-in | keeps the launcher's own keyboard | a local web endpoint that every page in the kiosk can reach, with strict rules to get right |
| C. A packaged extension hosts the launcher | no agent change | Chromium only; Debian's wrapper cancels `--load-extension`, upstream may drop it |

**Decision: A.** Together with the panel UI work (#63, #7, 2026-12-01) `launcher.html` is removed: the on-panel screens (offline, no dashboard URL, sign-in required) are `wallview-ui`, and the browser starts directly on the dashboard URL, so both engines drop `--disable-web-security` and the universal-access flags.

- **Pairing in the agent.** The ESPHome `pair` action no longer restarts the kiosk. The agent POSTs `/api/wallview/pair` from the local address of its ESPHome connection (IPv4 preferred, so `PairView`'s address check holds) and stores `{origin, refresh_token}` in `/data/wallview` (0600, temp file, fsync, rename, directory fsync); `/data/wallview` is not visible in the kiosk namespace. `client_id` is the URL-standard origin plus `/` (lower case, default port dropped), equal to the pair page's `location.origin`. A dashboard behind a reverse proxy on another host cannot pair (`PairView` sees the proxy's address): a limitation shown as "refused".
- **Token check.** Before an install the agent refreshes at `/auth/token` (`grant_type=refresh_token`), result cached for 30 s: valid; revoked (400 `invalid_grant`, not a failed login); refused (403 `access_denied`: inactive user, non-local address for the local-only kiosk user, banned address; 400 `invalid_request`): keep the token, show the reason in the diagnostic sensor, report "sign-in required" to `wallview-ui`, no event; unreachable. If the response carries a different `refresh_token` (rotation), the agent stores it.
- **Control socket.** A root-only Unix socket in `/run`, outside the browser's namespace. Agent → supervisor: `navigate(url)`, accepted only for the configured origin (the dashboard URL and `/api/wallview/pair`), `reload`, `stop` and `continue` (SIGSTOP and SIGCONT of the browser processes, not cage, for `wallview-ui`), `ping`. Supervisor → agent: `page-loaded` with the class (dashboard, Home Assistant login page, error) and the first paint, `authorize-seen`, `crashed`, `gpu-software`. Fragments are stripped before anything is logged or sent. `wallview-browser` implements `navigate`, `reload` and the page events for WebKit.
- **Token install:** the agent has the main frame navigate to `<origin>/api/wallview/pair#tokens=…&next=<dashboard URL>`; the integration's pair page stores the tokens and continues to the dashboard. History is off (`SavingBrowserHistoryDisabled`), so the fragment is not stored. At most 2 installs until the dashboard has stayed off the authorize page for 5 minutes; then "sign-in required" and the sensor.
- **Authorize detection.** When the main frame of the configured origin lands on `/auth/authorize`, the engine side reports `authorize-seen`; the agent installs the token if it is valid, otherwise reports "sign-in required" and fires the sign-in request at most 3 times in a row, then hourly; the count resets on a completed sign-in, a reboot and a new ESPHome connection (the integration sends a code by itself only when its entry has no token), reported in the sensor.
- **Manual sign-in without the integration:** Home Assistant's own login page stays in the browser; typing needs an on-screen keyboard from `wallview-ui` through the virtual-keyboard protocol (proposed to the panel UI work). Until that exists, the WallView integration is required for sign-in. A manual sign-in's token lives only in the profile: an engine switch, a fresh profile or a rollback needs a new sign-in, and it cannot be revoked from the panel (it stays valid in Home Assistant until removed there or unused for 90 days).
- **"Sign in again":** the agent revokes its token at `/auth/revoke` (if it has one), deletes it, starts fresh profiles in both engines (profiles are disposable, D5) and fires the sign-in event. **URL change:** same origin keeps everything; another origin revokes at the old one (best effort) and then does the same as "Sign in again".
- DNS and TLS: the agent resolves the dashboard host; Chromium resolves through the Debian tree's glibc (`BuiltInDnsClientEnabled=false`, `DnsOverHttpsMode=off`, `resolv.conf` and `nsswitch.conf` in the tree). The agent verifies https certificates against the rootfs' `ca-certificates`. Certificate errors cannot be bypassed in the browser (`SSLErrorOverrideAllowed=false`); for a Home Assistant with a self-signed certificate the proposal is that the agent pins the certificate it saw at pairing and the supervisor passes its SPKI hash in `--ignore-certificate-errors-spki-list`, to be decided with the security review of PR 7.

### D5. Profile

- **The profile is disposable.** With the token held by the agent (D4) a fresh profile costs one re-download of the frontend cache, not a sign-in. No per-major copies.
- **File system:** ext4 on `userdata`, handled once at boot by an init script in the host namespace. It first reads the superblock read-only (`dumpe2fs -h` from e2fsprogs, which is in the rootfs); only an ext4 with our label is checked and mounted (`nosuid,nodev,noatime`, `e2fsck.conf` with `broken_system_clock=1`, since there is no RTC). Anything else is never checked, repaired or mounted, so an Android `userdata` stays untouched. The supervisor only bind-mounts `browser/chromium/` into the namespace.
- **Formatting rule** (the kiosk never formats):
  - no flag `/data/wallview/userdata-formatted`: format only when the rootfs contains a Chromium tree and the superblock is positively not ours (not ext4 with our label); then write the flag;
  - flag present: `e2fsck -p`, then `e2fsck -y`, then a backup superblock, then reformat: the flag proves the partition is ours and its contents are disposable. Each step is reported;
  - identity is our label plus the flag (not the UUID); development panel: the existing `wallview-browser` file system is relabelled with `tune2fs -L` and the flag written, once, by hand;
  - the flag lives in `/data`, so it depends on #36 (no `mke2fs` of `/data` on a mount failure) being fixed; the rule is revisited when `/data` moves to `userdata`.
- **Downgrade:** the supervisor compares the profile's `Last Version` with the installed full version (not the major: security bumps stay within a major) and starts a fresh profile when the profile is newer. `UserDataSnapshotRetentionLimit=0`, so Chromium's own snapshots never restore an old profile without Home Assistant's local storage.
- **Before every start:** remove `SingletonLock`, `SingletonSocket`, `SingletonCookie` (PIDs repeat in the PID namespace; nothing else runs, guaranteed by the supervisor's pidfile and `flock`); set `partition.default_zoom_level` (150 %, 320×320 CSS px at `devicePixelRatio` 1.5 like WebKit; there is no policy for it, and `--force-device-scale-factor` did not give this layout under cage) and clear `partition.per_host_zoom_levels`, written atomically and only when they differ. Fractional output scale in our cage is a later experiment that would replace the edit.
- **Size:** HTTP cache on tmpfs with `--disk-cache-size`; the supervisor wipes rebuildable caches when the profile exceeds a limit; crash reporting off.

### D6. Supervision and health

- **`wallview-kiosk`**, a second binary in the agent crate (Rust, `serde_json`), single-threaded where it spawns children. It connects to the running cage and starts the namespace init and Chromium (`/usr/lib/chromium/chromium` directly with the explicit flag list, not Debian's wrapper, which sources `/etc/chromium.d` and appends flags), and holds `--remote-debugging-pipe`.
- **DevTools use is minimal.** Browser level: `Target.setDiscoverTargets`; `Target.targetCrashed` reloads the start URL after 2 s; a `Target.targetCreated` of type `page` without `subtype` other than the kiosk page is closed (a long-press "Open link in new window" must not escape the kiosk), and so is any `devtools://` target. One page session with only the `Page` domain: `frameNavigated` (main frame URL and `unreachableUrl`, for authorize detection and the status file), `lifecycleEvent` (the dashboard's first paint, reported to the agent so `wallview-ui` can leave the screen), `javascriptDialogOpening`. Never `Runtime`, `Network`, `DOM`, `Console` or `Log` (they buffer). URLs are stripped of fragments before they are logged or compared (the pair page carries tokens there).
- **Dialogs:** while a JavaScript dialog is open the liveness probe is paused and the dialog is left to the user; supervisor navigations (crash reload, the agent's `navigate`) accept `beforeunload` automatically.
- **Hang:** a script-free round trip to the renderer (`Page.getLayoutMetrics`; it forces one style and layout update, no script, no DOM change), every 10 s, armed after the first load event; an error reply counts as alive (session swapped during a navigation); three consecutive misses of 10 s kill every `--type=renderer` process in the namespace (found through host `/proc` below the init), and `Target.targetCrashed` drives the reload. `--disable-hang-monitor` keeps Chromium's own "Page unresponsive" dialog away.
- **GPU:** single GPU process crashes recover inside Chromium (page state kept). The supervisor polls `SystemInfo.getInfo` every 30 s and restarts the browser when compositing is software or the GPU process is missing, since Chromium on Linux falls back to software silently after its crash limit.
- **Memory:** without PSI or zram, the supervisor watches `MemAvailable` and reloads the page below a threshold; zram and PSI go into the OTA kernel step.
- **Status for health and mark-good:** one status file `/run/wallview/kiosk-status`, written atomically by `wallview-kiosk` and by `wallview-browser`: engine, page class (dashboard / Home Assistant login page / error), `paused` while the browser is stopped on request (the heartbeat then comes from the supervisor alone, so `wallview-health` does not kill a deliberately stopped browser), compositing (hardware / software / unknown for WebKit), timestamp. Identity: the supervisor takes `flock`, writes `/run/wallview/kiosk.pid` (host PID) and deletes the old heartbeat at start, and removes both when it hands over to WebKit; freshness: `/run/wallview/browser.alive` in PR #51's format after each successful round trip to the browser.
- **One escalation ladder**, counters in a `/run` file kept by the kiosk loop so they survive supervisor exits. A failed start is an exit before the first load event; counters reset after 30 minutes on the dashboard. Steps: renderer reload and GPU restarts in place → browser restart → fresh profile after 3 failed starts → WebKit for this boot after 5 failed starts in 10 minutes, only after mark-good (D7) → a reboot only by `wallview-health`. `wallview-health` kills count as failed starts; its `KILL_LIMIT=3` in 1800 s reaches a reboot before 5 failed starts, which is intended. Deliberate restarts (agent, sign-in, URL change, switch) do not count.
- Logs: a size-capped log owned by the supervisor; every tmpfs it mounts has an explicit size.
- `S99`, the agent's kiosk restart and `panel-config.sh` stop the kiosk by the pidfile, not with `killall`.

### D7. Default, switching, fallback and the OTA trial

- `/data/wallview/browser`: no file or `chromium` = Chromium if a Chromium tree is present, `webkit` = `wallview-browser`; `cog` only in development images (no authorize detection).
- **"Kiosk browser" select** (ESPHome config entity in the agent: Chromium / WebKit) shows the configured engine; a diagnostic text sensor shows the engine in use and why. The agent rate-limits changes and writes the setting atomically. It is frozen while the slot is on trial. With token custody a switch needs no sign-in (integration path).
- **Automatic fallback to WebKit:** never while the slot is on trial; afterwards only as the ladder step in D6.
- **Mark-good** (for the OTA design), read from `kiosk-status` and the agent:
  - the configured engine is running with a fresh heartbeat;
  - the page class is dashboard or Home Assistant login page (a committed and loaded main frame of the configured origin), not error;
  - the agent's control channel works: a `ping` to the supervisor (or `wallview-browser`) is answered;
  - Chromium: hardware compositing. WebKit: not applicable.

  Not "signed in": a missing token is not the image's fault.
- Way back without SSH (production): the ladder brings up WebKit after Chromium crash loops; a lost token comes back through pairing (the integration's "Sign in again").

### D8. Touch

- With D3a A, cage's libinput runs on the host. `wallview-touch` holds `EVIOCGRAB`, so libinput gets events only from "WallView touchscreen"; while it restarts (2 s), raw events reach cage. Starting `wallview-touch` with a finger down leaves a stuck touch point in libinput, since a grab synthesises no release. Recommendation: accept and test (grab during touch, `wallview-touch` killed during a drag, `touch-resampling` off). A `LIBINPUT_IGNORE_DEVICE` rule on the Hynitron node only if `S35` creates and removes it, `wallview-health` watches `wallview-touch` and its restart is shortened; otherwise a dead `wallview-touch` means no touch at all.
- Two resamplers in series: Chromium's `ResamplingScrollEvents` is enabled by default on Linux (linear, 35 ms cap), and Wayland touch timestamps are whole milliseconds; `wallview-touch` predicts upstream. The measurement matrix after the switch starts with the raw device and Chromium's resampling on, then `wallview-touch` at 120 Hz and vblank-locked (#25), each with `ResamplingScrollEvents` on and off. The likely best for Chromium is raw or interpolation-only input. The `wallview-touch` code stays with the touch thread.
- `wallview-touch` gets at least the priority of Chromium's compositor threads (nice −8).

### D9. Browser configuration

- **Variant file:** `/etc/wallview/variant` in the rootfs, `release` for images of the OTA release workflow, `development` otherwise, written at build. Development-only features read it: the override file (D1), `cog` (D7), `/data/wallview/chromium-args`.
- **Flags:** `--ozone-platform=wayland --kiosk --app=<dashboard URL>` (exactly 480×480), `--remote-debugging-pipe`, `--user-data-dir`, `--disk-cache-dir` (tmpfs) and `--disk-cache-size`, `--no-first-run --noerrdialogs --no-default-browser-check --password-store=basic --hide-crash-restore-bubble --disable-hang-monitor --disable-breakpad`, `--disable-pinch`, `--pull-to-refresh=0`, `--disable-features=OverscrollHistoryNavigation,TouchDragAndDrop` (the planned `--overscroll-history-navigation=0` does not exist in 156), `--enable-features=OverlayScrollbar:mode/overlay`, `--enable-gpu-rasterization --ignore-gpu-blocklist`, `--disable-background-networking --disable-component-update` (this freezes CRLSet and CT lists until the next pin bump), `--disable-field-trial-config` (to check that a non-branded build would otherwise apply the testing config), the UI language through `LANGUAGE` from the language setting (Chromium on Linux takes it from the environment and ignores `--lang`; no generated glibc locale is needed). The supervisor merges every `--enable-features`/`--disable-features`, including development extras, into one of each (the last occurrence wins in Chromium). Environment: `DBUS_SESSION_BUS_ADDRESS=disabled:`, `LANG=C.UTF-8`, `LANGUAGE`. Dropped: `--no-sandbox`, `--disable-web-security`, `--allow-file-access-from-files`.
- **Policies:** the static set from the Buildroot rootfs (`/usr/share/wallview/chromium/policies.json`) plus one file the supervisor generates with the dashboard origin, both in a tmpfs bind-mounted read-only at `/etc/chromium/policies/managed/`.
  - Off: translate, password manager, autofill, browser sign-in, sync, spell check, metrics, search suggestions, background mode, promotions, Safe Browsing (`SafeBrowsingProtectionLevel=0`), network prediction, domain reliability, network time queries, variations (`ChromeVariations=2`), media router, history (`SavingBrowserHistoryDisabled=true`; the install fragment must not enter the history).
  - Kiosk: `IncognitoModeAvailability=1`, `BrowserGuestModeEnabled=false`, `BrowserAddPersonEnabled=false`, `DefaultSearchProviderEnabled=false`, `LensRegionSearchEnabled=false`, `PrintingEnabled=false`, `DownloadRestrictions=3`, `AllowFileSelectionDialogs=false`, `SSLErrorOverrideAllowed=false`, `ExtensionInstallBlocklist=["*"]`, `URLBlocklist` for `file://*`, `chrome://*`, `chrome-untrusted://*`, `devtools://*`, `view-source:*`; permission defaults blocked (notifications, geolocation, camera, microphone, USB, serial, HID, Bluetooth, pop-ups).
  - Generated with the dashboard origin: `AutoplayAllowlist`; `LocalNetworkAllowedForUrls` (a public dashboard URL embedding LAN cameras would otherwise prompt) and `LoopbackNetworkBlockedForUrls` (closes the panel's loopback to dashboard content), both to be confirmed effective in 156; `HttpAllowlist` with the dashboard host when the configured origin is `http://` on a public name, so HTTPS-first mode does not put an interstitial in front of it. Loopback and local-network access are also in the blocked permission defaults if 156 has default-setting policies for them; in any case no network permission prompt may appear in the kiosk (acceptance).
  - Network: `BuiltInDnsClientEnabled=false`, `DnsOverHttpsMode=off`. Profile: `UserDataSnapshotRetentionLimit=0`.
  - `DeveloperToolsAvailability=2` only if the VM test shows the supervisor's pipe and page session still work; otherwise the supervisor closes `devtools://` targets. `RemoteDebuggingAllowed` is never set to false (it disables the pipe).
- **Residual:** the long-press context menu cannot be removed by switch or policy in 156; its dangerous items are neutralised by the policies above and new windows are closed by the supervisor. It stays visible on long press where the page does not cancel `contextmenu`; the WallView dashboard (#68) cancels it in its own cards.
- Checked on the panel: the effective command line in `/proc/<pid>/cmdline`, every flag's and policy's effect (`chrome://policy` is blocked, so through DevTools in a development image), scrollbars, long press, time zone, `cs` UI, emoji, camera cards (no hardware video decoding in Debian's Chromium; WebKit uses GStreamer).

### D10. PR #9 (WebKit scroll patches)

| Option | For | Against |
|---|---|---|
| Finish without `0010` (about 4 h CI build, then panel tests) | a better fallback (settings 41 % → about 4–7 % missed frames) | a fallback should be the most conservative build; `0005` (real-time threads) and `0006` (non-atomic commits) add risk to the engine that has to work when Chromium does not; patches cost work at every WebKit upgrade |
| **Close, keep the branch** | the fallback stays the tested `main` WebKit | the fallback scrolls worse on heavy views |

**Decision: close** (done 2026-12-01), reopen if WebKit is ever needed as the main engine again.

## Boot logo

Today the splash drops DRM master on `SIGUSR1` and waits for the primary plane's framebuffer to change; cage may scan out on another plane, so the splash might never exit or exit with its buffer attached. With cage and `wallview-ui` (panel UI work):
- cage's init script sends `SIGUSR1` to the splash before it starts cage; cage holds its first output commit until `wallview-ui` has mapped its surface (with a timeout), so the logo continues in `wallview-ui` without a black frame;
- the splash must exit on that commit whatever plane it lands on; the splash change (watch every plane, a timeout) or a kill by cage's init script after the first commit is agreed with the panel UI work;
- `wallview-ui` leaves the screen when the agent reports the dashboard's first paint (about 100 ms after `Page.lifecycleEvent`, which is a renderer timestamp); Chromium's first empty white frame stays hidden under it;
- there is no logo patch in cage from this work.

Acceptance (with the panel UI work): no surviving splash, no black or white frame between splash, `wallview-ui` and the dashboard, the plane state after handover.

## Interfaces with other work

- **OTA (#54).** Slot rootfs about 660 MiB of 960 MiB; bundle about 690 MiB; every Chromium security bump is a full bundle. RAM download with about 1.1 GiB available while Chromium runs is not viable: the OTA thread decides before the slot-image PR (proposal: a root-owned 0700 directory on the `userdata` file system, outside the `browser/` bind, with Range resume, a size cap and partial files removed at boot; RAM with the kiosk stopped as fallback). Mark-good criteria as in D7; no fallback and no engine switch during a trial. Kernel batch for OTA step 3: `ZRAM`, `PSI`, optionally EROFS zstd for the Debian subtree. Slot assembly takes the Chromium tarball from the pin's release assets and verifies its SHA-256. The variant file comes from the release workflow. The agent's HTTPS client is shared. Nothing here writes `system`.
- **Reliability (#50, PR #51).** PR #51 merges before PRs 7–9, which touch the same `S99` and heartbeat code. `wallview-health` takes identity from `/run/wallview/kiosk.pid` (or `wallview-browser`), freshness from the heartbeat (first-heartbeat grace kept), page class, `paused` and compositing from `kiosk-status`; `/proc/<pid>/comm` is 15 characters; `check_drm` uses the same lookup; it checks the agent through the control socket (`ping`); it remains the only component that reboots; `S99`'s stale-browser cleanup includes `wallview-kiosk`. Who implements the `wallview-health` side is agreed in #7.
- **Touch (PR #22, #25):** D8 matrix and priorities.
- **Panel UI (#63, PR #64):** `wallview-ui` as cage's top client and its cage patch, seatd's group, the control socket commands `stop`/`continue` and the page events, the boot handover, the sign-in keyboard on Home Assistant's login page, the offline screens.
- **Dashboard (#68):** 320×320 CSS px at `devicePixelRatio` 1.5 is a contract; gestures off as in D9; the dashboard cancels `contextmenu` in its cards and hides its own scrollbars if it wants none.

## Security notes

- Chromium unprivileged with its sandbox, in a PID and mount namespace without `/data/wallview`, host processes or input devices; cage unprivileged; no local web endpoint; the control socket is root-only and outside the namespace; the loopback policy in D9 is defence in depth (Chromium only).
- Residuals: GPU sandbox on Panfrost if it has to be disabled; the long-press menu; a compromised `kiosk` process (outside the browser's network policy) can still reach the agent's ESPHome API (6053) and Zigbee bridge (6638) on loopback, as WebKit can today. A separate issue proposes that they reject loopback and own-address peers.

## Pull requests

One problem per PR. PR #51 merges first.

1. **PR #18, rebased and reduced to the Chromium tree:** `tools/build-chromium-root.sh` (mmdebstrap, pin, tarball, manifest, sources), CI workflows (build, reproducibility, weekly bump), this design as `docs/chromium.md`, the measurements already in it. Removed from it: `install-chromium.sh`, `wallview-chromium`, the `S99`, `agent/src/device.rs` and `panel-config.sh` hunks and the matching `wallview-os.md` text, so nothing that runs Chromium reaches `main` before PR 7.
2. **`flipmon`: count frames on every plane** (the fix from PR #18).
3. (dropped: no launcher, see D4)
4. **Pairing and token custody:** pairing in the agent, token file and checks, the control socket with `wallview-browser`'s side, token install through the pair page, authorize detection, "Sign in again" and URL change. `launcher.html` and the universal-access flags go when `wallview-ui` shows the offline and sign-in screens (panel UI work). Precedes PR 7, so Chromium never needs `--disable-web-security`.
5. **Buildroot compositor stack:** cage with patches, wlroots, seatd and its init script, libinput; `kiosk`, `compositor` and `wayland` IDs; variant file.
6. **`userdata` file system:** init script, formatting rule, `e2fsck.conf`.
7. **Chromium runtime, opt-in:** `wallview-kiosk` (D3b, D5, D6), policies and flags (D9), development override, `S99`, agent and `panel-config.sh` stop by pidfile, the supervisor side of the control socket.
8. **Health support** (with the reliability thread).
9. **Default and switching** (D7): select and sensor, ladder, docs (`wallview-os.md`, `plan.md` "Why WPE WebKit and not Chromium").
10. **Chromium in the slot image** (with the OTA thread, after OTA steps 5–6).

**Release gate:** the first OTA release that carries Chromium as default waits for the 24 h soak in the slot layout (after PR 10), not for PR 9.

## Tests and acceptance

- **Build VM and CI:** reproducibility as in D2; Chromium headless with the sandbox on through the panel's namespace path; `DeveloperToolsAvailability=2` against the pipe; the DevTools "Inspect" window blocked or closed; supervisor against a fake DevTools peer (crash, hang, dialog, new window, GPU software, exit); control socket tests (permissions, `navigate` outside the configured origin refused, fragments never logged), token states (valid, revoked, refused, unreachable, rotated), install loop cap.
- **Development panel:** each run under the panel lock with `Start`/`Done` in #7, outside windows other threads have reserved. Function tests from RAM; the development override file on `userdata` is an eMMC write and is not used without Jakub's consent (way back: delete it). Installs into primary are announced in #7 and built from current `main` with `DEV_FILES=1`.
- **Acceptance:**
  - first test of PR 7: Debian Mesa finds Panfrost with the minimal `/dev`;
  - new empty profile: 320×320 CSS px, `devicePixelRatio` 1.5;
  - sandbox on (`--gpu-sandbox-failures-fatal`), user `kiosk`, nice of `Compositor`, `VizCompositorThread`, `CrGpuMain`, GPU process on Panfrost, direct scanout;
  - pairing, manual sign-in, "Sign in again" on both paths, URL change, switch to WebKit and back without a sign-in, authorize page → token re-installed, revoked and refused token → "sign-in required", at most 3 requests in a row and 2 installs; no network permission prompt; an `http://` dashboard on a public name loads without an interstitial;
  - renderer killed: page back within 5 s; renderer hung: back within 45 s; JavaScript dialog open for 60 s: no kill; GPU process killed 4 times in 2 minutes: hardware compositing afterwards; `kill -9` of the supervisor: no browser process survives, cage keeps running, the next start works; agent restarted: the dashboard keeps running; `stop`/`continue`: no kill by `wallview-health`;
  - touch: no double events, grab during touch, `wallview-touch` killed during a drag, long press, pinch, 20 horizontal edge swipes, scrollbars, "open in new window" closed;
  - boot handover as above; boot-to-dashboard time for both engines;
  - downgrade: newer profile then older Chromium (same major and older major): fresh profile, signed in through custody;
  - mark-good criteria evaluated on a deliberately broken Chromium (no fallback during trial);
  - scrolling (same method as `performance.md`) not worse than the 2026-11-27 Chromium numbers;
  - DNS: a DNS-name URL, and still working after a DHCP renewal;
  - 24 h soak in the slot layout (release gate): renderer RSS/PSS trend, crashes, idle CPU and temperature against WebKit; before migration a function soak only;
  - time zone, `cs` UI, camera card.

## Way back

- Engine: "Kiosk browser" = WebKit (or `echo webkit > /data/wallview/browser` in development). WebKit stays in every image.
- Panel state this work creates: the development override file (delete); the `userdata` relabel and the `userdata-formatted` flag (relabel back, delete the flag; `userdata` holds only disposable data); the token file in `/data/wallview` (delete, or "Sign in again"); counters, status and pidfiles in `/run` (gone at reboot).
- Code: revert the PRs. `system` is not written by this work.

## Risks

- Debian ends Chromium security support for trixie early: suite move with full re-acceptance.
- Chromium cannot be patched: pacing fixes are limited to flags, priorities, our cage and the touch path.
- Bundle size and the OTA download target.
- GPU sandbox on Panfrost; Mesa finding Panfrost in the minimal `/dev`.
- Two Mesa builds: memory and dmabuf/scanout behaviour.
- Home Assistant starts rotating refresh tokens: the agent follows rotation it sees, but the browser's own refreshes would leave the agent's copy stale; the design then degrades to capped re-pairing.
- The agent is needed for pairing, token install and the control commands, not for showing a signed-in dashboard; `wallview-health` checks it through the control socket.
- No hardware video decoding for camera cards.

## After the switch: tuning

Measurement-driven PRs toward locked 60 fps, each with interleaved runs against the current numbers:
1. First classify where frames are lost: `Tracing.start` over the pipe (`viz`, `cc`, `gpu`, `input`, `benchmark`) during the standard drag, with commit time relative to vblank; development builds only, buffer capped.
2. Late latching in our cage (commit as late as the render time allows, as sway's `max_render_time`), not a frame queue: Chromium submits one buffer per frame callback.
3. The touch matrix of D8.
4. `--use-angle=gles` against the default, raster threads, zero copy.
5. CPU affinity set by the supervisor to keep background work off one core (Android kept CPU3 free).

## Decisions (2026-12-01)

Taken by the implementing team, as Jakub asked, and announced in #7:
1. D1: Chromium inside the slot rootfs (A).
2. D3a: cage and its stack built in Buildroot (A).
3. D4: token custody in the agent (A); `launcher.html` is removed with the panel UI work, and manual sign-in without the integration needs `wallview-ui`'s keyboard on Home Assistant's login page (until then the integration is required).
4. D7: "Kiosk browser" select; automatic fallback to WebKit only after mark-good.
5. D9: the long-press menu stays visible, neutralised.
6. D10: PR #9 closed (branch kept).
