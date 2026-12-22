# Migration of the development panel: runbook

**Compatibility warning.** The current [legacy layout check](../bring-up-guide.md#legacy-layout-check) refuses the historical `install-panel.sh` recovery steps once A/B migration starts, even in golden. This affects the M4 and M5 repair instructions and the full return to legacy below. Before using this runbook again, replace those steps with a reviewed recovery path. Leave both records and the running rescue system intact on refusal.

These files record the original [M0–M6 migration](../ota.md#migration-of-the-development-panel). Do not repeat it until the missing recovery paths have been independently reviewed.

| Step | File | Writes | Review before it runs | Jakub |
|---|---|---|---|---|
| M0 | [m0-backup.md](m0-backup.md) | nothing on the panel | `reviewer` | – |
| M1 | [m1-persistent-access.md](m1-persistent-access.md) | `/data/wallview` | `reviewer` | approves |
| M1 | [m1-breaker-session.md](m1-breaker-session.md) | nothing (power cycles) | `reviewer` | at the breaker |
| M2 | [m2-write-slots.md](m2-write-slots.md) | `stback`, `system`, `metadata` | `risk-reviewer` | confirms (the first write to `system`) |
| M3 | [m3-kexec-slot-a.md](m3-kexec-slot-a.md) | nothing persistent | `risk-reviewer` | one confirmation for M3–M6 |
| M4 | [m4-trial-slot-a.md](m4-trial-slot-a.md) | `cache` 0–64 MiB, `metadata`, counter | `risk-reviewer` | one confirmation for M3–M6 |
| M5 | [m5-update-into-b.md](m5-update-into-b.md) | `system`, `cache` 0–64 MiB, `metadata`, counter | `risk-reviewer` | one confirmation for M3–M6 |
| M6 | [m6-new-golden.md](m6-new-golden.md) | `backup` | `risk-reviewer` | one confirmation for M3–M6 |

The original reviews and approvals below apply only to the historical procedure.

## No USB

The migration assumed that SSH into golden was sufficient for recovery. After M2 the installer refuses that layout. Stop on reaching golden and preserve the running system. Two states would need Loader mode, and the procedures treat them as stop conditions, not as steps:
- golden and the boot copy both unloadable (`docs/ota.md`, failure table): prevented by verifying golden before every write to `cache` 0–64 MiB, and by never zeroing `cache` sector 0 by hand;
- after M6, a hang in the new golden before its SSH starts: the residual risk Jakub accepted on 2026-12-01, bounded by M6's gates.

A kernel that hangs before the `dw_wdt` probe is the one case the watchdog does not reset: the agent cuts the power twice with the plug ([breaker procedure](../ota.md#breaker-procedure), its timing measured in M1), and the third start is today's golden.

## Approvals, power and the screen

- **One confirmation for M3–M6.** Jakub gave one confirmation, in the OTA thread on 2026-12-04, that covers M3, M4, M5, the M6 gates and the M6 write to `backup`, after the residual risk of the write was put to him in that question: a new golden that hangs before its SSH starts would need Loader mode over USB. Each step still runs only after its preconditions and checks pass and `risk-reviewer` has given GO for it (for the M6 write, also for its exact commands). The agent goes back to Jakub only when a check or gate fails, a review ends without GO after three rounds, or something new changes the risk.
- **Power.** The panel is powered through the smart plug `switch.zasuvka` in Jakub's Home Assistant, and agents may switch it (Jakub, 2026-12-04). Every power cut in these files, and the [breaker procedure](../ota.md#breaker-procedure), is done by the agent with `switch.turn_off` and `switch.turn_on` on that entity, with the measured wait: off, at least 10 s, on, off at `W` = 30 s after the `on`, at least 10 s, on. These two starts reach golden only when the counter is already at least 1 (a trial, or a hang before userspace); a good slot sets the counter to 0 about 60 s after userspace is up, even without Wi-Fi, so a good slot that runs without SSH needs three starts in a row, each cut at `W` ([M4](m4-trial-slot-a.md#a-good-a-without-ssh)). After every cycle the agent reads the entity back as `on`, and again before it releases the lock; if it does not read `on`, the agent switches it on again and, if that fails, tells Jakub at once.
- **The screen.** Nobody watches the panel's screen. `tools/screenshot-panel.sh` reads `/dev/fb0`, which does not show the browser (the browser draws on a DRM plane; checked on 2026-12-04, it showed the boot console), so it is no proof. Where a file needs the dashboard on the screen, the proof is the browser's state on the panel: the running browser with a fresh heartbeat in `/run/wallview/browser.alive` and no display timeouts (`flip_done timed out`, `commit wait timed out`) in the kernel log, which is what `wallview-health` itself checks, and on an A/B trial its "health passed, waiting for manual mark-good". This proves a running browser on a working display, not the dashboard's pixels: the heartbeat comes from a timer in `wallview-browser` that starts before any page loads. An image that shows a blank or error page could therefore be marked good; it stays reachable over SSH and is replaced by the next update, so no remote path depends on the picture. Jakub was told this in the one question. Where a file asks what the screen shows after 25 minutes without an answer, the agent runs the breaker procedure with the plug instead, since a frozen screen and a dark one lead to the same action.

## Common rules

- The agent that runs a step holds the panel lock for its panel part only: `"$REPO"/tools/panel-lock.sh root@$PANEL acquire "<lock text>"`, `release` with the same text. The lock text is in each file. A held lock means wait or ask Jakub.
- Before and after the panel part: `Start` and `Done` comments in #7, with the way back in both (templates in each file). No addresses in #7.
- Take the lock only with context to spare (`tools/agent-usage.py --context` below about 120 k). After a compaction while holding it, re-read the `Start` comment and `"$REPO"/tools/panel-lock.sh root@$PANEL status` first.
- Stop at the first check that fails, keep the lock if the panel is in a step's middle, and report in the thread and in #54. The way back of the step is run only when its file says so, or with Jakub's go.
- Every write of the state tool runs first with `--dry-run`; the real command runs only when the dry run printed exactly the planned writes and exited 0.
- Exit status 3 of `wallview-state` (a write started and failed) is a stop: nothing else is written until the step's way back for that write is reviewed.
- The panel lock pauses the legacy health supervisor's reboots, but not the guard of an A/B boot: a trial's 10 minutes run regardless of the lock.
- The lock is a directory in the panel's `/tmp`, so every reboot and kexec drops it. Take it again with the same text as soon as the panel answers, before any other command; the `Start` comment in #7 covers the gap.

## Variables and helpers

Every command below runs on the Mac, in one shell where these are set. Commands `cd` into `$STORE`, so the repository is always named by `$REPO`:

```sh
REPO=<the checkout's absolute path, below ~/WallView so the VM sees it>
PANEL=<the panel's address, from your own notes; never written on GitHub>
STORE=~/WallView/local/migration
SSH_OPTIONS=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o IPQoS=none)
panel() { ssh "${SSH_OPTIONS[@]}" "root@$PANEL" "$@"; }
part() {
	panel "for u in /sys/class/block/*/uevent; do grep -qx PARTNAME=$1 \$u && sed -n 's/^DEVNAME=//p' \$u; done"
}
check_part() {
	local dev lines
	lines=$(part "$1")
	[ "$(printf '%s\n' "$lines" | grep -c .)" = 1 ] || { echo "$1: not exactly one partition" >&2; return 1; }
	dev=$lines
	[ "$(panel "cat /sys/class/block/$dev/start /sys/class/block/$dev/size" | tr '\n' ' ')" = "$2 $3 " ] || { echo "$1: start or size differs" >&2; return 1; }
	echo "$dev"
}
bootlen() {
	python3 -c 'import struct, sys
h = open(sys.argv[1], "rb").read(48)
assert h[:8] == b"ANDROID!", "no ANDROID! magic"
k, _, r, _, s, _, _, p = struct.unpack_from("<8I", h, 8)
assert p == 2048, "page size is not 2048"
n = lambda x: (x + p - 1) // p
print(p * (1 + n(k) + n(r) + n(s)))' "$1"
}
state() {
	panel "wallview-state --dry-run $*" && panel "wallview-state $*"
}
bootsum() {
	head -c "$(bootlen "$1")" "$1" | shasum -a 256 | cut -d' ' -f1
}
write_boot_copy() {
	local image=$1 dev len sum
	dev=$(check_part cache 573440 786432) || return 1
	len=$(bootlen "$image") && sum=$(bootsum "$image") || return 1
	[ "$(wc -c < "$image" | tr -d ' ')" = "$len" ] || { echo "$image is not exactly one boot image" >&2; return 1; }
	panel 'cat > /tmp/boot-copy.img' < "$image"
	[ "$(panel 'sha256sum /tmp/boot-copy.img' | cut -d' ' -f1)" = "$sum" ] || { echo "upload differs" >&2; return 1; }
	panel "set -e
		dd if=/dev/zero of=/dev/$dev bs=512 count=1 conv=fsync 2>/dev/null
		dd if=/tmp/boot-copy.img of=/dev/$dev bs=512 skip=1 seek=1 conv=fsync 2>/dev/null
		sync; echo 3 > /proc/sys/vm/drop_caches
		[ \"\$(head -c $len /dev/$dev | tail -c +513 | sha256sum)\" = \"\$(tail -c +513 /tmp/boot-copy.img | sha256sum)\" ]
		dd if=/tmp/boot-copy.img of=/dev/$dev bs=512 count=1 conv=fsync 2>/dev/null
		sync; echo 3 > /proc/sys/vm/drop_caches
		[ \"\$(head -c $len /dev/$dev | sha256sum | cut -d' ' -f1)\" = $sum ]
		rm /tmp/boot-copy.img
		echo boot-copy-written"
}
```

`tools/install-panel.sh` and `tools/kexec-panel.sh` set their own SSH options, without `IPQoS=none`. If SSH to the panel hangs from the Mac, put `IPQoS none` under a `Host` entry for the panel's address in `~/.ssh/config` before M2; it applies to both scripts and to `panel`.

`$STORE` is under `local/`, which git ignores; nothing in it is ever committed. The VM sees `~/WallView` at the same path.

Partition table (`docs/phase0-findings.md`), in 512-byte sectors:

| Name | Start | Size | Role in the migration |
|---|---|---|---|
| `misc` | 32768 | 8192 | the loader counter (sector 2046), `init`'s log slots |
| `recovery` | 204800 | 131072 | the frozen loader; never written |
| `backup` | 335872 | 229376 | today's golden until M6 |
| `cache` | 573440 | 786432 | boot copy 0–64 MiB, legacy rootfs 64–320 MiB, `/data` 320–384 MiB |
| `system` | 1359872 | 3145728 | slot B; the leftover Chromium root of #18 until M2 |
| `metadata` | 4505600 | 32768 | the state record, bytes 0–8191 |
| `vendor` | 4538368 | 786432 | Bluetooth firmware; never written |
| `stback` | 5883904 | 2097152 | slot A |

`write_boot_copy <file>` writes a saved boot copy (a file that is exactly one boot image, such as `m2/legacy-boot.img` or `m4/slot-a-boot-copy.img`) into `cache` 0–64 MiB from a running legacy or A/B system, in the order `set-primary` uses: sector 0 zeroed, the body written and read back, then sector 0, then the whole image read back. A cut at any point leaves either a complete boot copy or one without magic, which the loader skips for today's golden. Never use this helper from golden.

`bootlen <file>` prints the length of the Android boot image at the start of a file (header and page-aligned kernel, ramdisk and second, as `wallview-state` computes it), `bootsum <file>` its SHA-256. `check_part <name> <start> <size>` prints the device name (`mmcblk…p…`) only when the name exists once with that start and size. Every write by `dd` in these files goes to a device that `check_part` returned in the same shell, never to a typed device name.

## Files in `$STORE`

| File | Made in | Used for |
|---|---|---|
| `m0/<partition>.img`, `m0/SHA256SUMS`, `m0/data.tar` | M0 | the way back of every write; the only full backup that is known to come from this unit |
| `m2/legacy-boot.img` | M2 | slot B, and the boot copy restored from today's golden |
| `m2/legacy-cache-320.img` | M2 | `cache` 0–320 MiB as it was before M2, for the withdrawn pre-M6 restore |
| `m2/wallview-state` | M2 | the state tool uploaded into today's golden for repairs |
| `m2/bundle/`, `m2/boot/` | M2 | the first A/B release and its CI boot image artifact (`Image`, initramfs, DTB) for M3 |
| `m4/slot-a-boot-copy.img` | M4 | A's boot copy, restored from today's golden when the update into B fails |
| `m5/slot-b-boot-copy.img` | M5 | B's boot copy, restored from today's golden after each deliberate failure |
| `m5/fail-*/` | M5 | the deliberately failing bundles |

## Freeze from M2 to M6

From the start of M2 until M6 is done, nothing writes `cache` 0–320 MiB except these procedures: no `install-panel.sh <panel> primary` and no shared install of `main` into the legacy layout. Such an install would replace the legacy boot image or rootfs that slot B was adopted from (M2–M4), or A's boot copy (M4 on). The coordinator is told at the `Start` of M2. The former restore from golden is unavailable. From M5 on, updates come through the update entity on the Dev channel, with manual mark-good.

## Way back from any state before M6

**Stop here.** The [legacy layout check](../bring-up-guide.md#legacy-layout-check) refuses the saved image even from golden after M2. Leave golden running. Do not write `cache`, change or clear either state record, adjust the counter or reboot. Preserve the images and logs for independent review. USB loader repair cannot restore the boot copy. The saved legacy image covered the first 320 MiB of `cache`. Clearing metadata without a verified restore would discard the slot history while leaving the current boot copy in place.

## State after each step

| After | `cache` 0–64 MiB | `stback` (A) | `system` (B) | Record | Golden |
|---|---|---|---|---|---|
| M1 | legacy | Android leftovers | Chromium root of #18 | none | today's |
| M2 | legacy | first A/B release | legacy boot image | B good primary (adopted, no version), A installing | today's (references adopted) |
| M3 | unchanged | unchanged | unchanged | unchanged | today's |
| M4 | A's boot copy | first A/B release | legacy boot image | A good primary, manual mark-good on | today's |
| M5 | B's boot copy | the last deliberately failing image | newer A/B release | B good primary, A bad (trial failed), manual mark-good on | today's |
| M6 | unchanged | unchanged | unchanged | golden references of the new golden, manual mark-good off | new |
