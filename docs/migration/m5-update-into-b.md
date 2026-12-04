# M5: a real update into B, then two deliberate failures

Slot A is good and primary. A newer Dev release is installed from the update entity in Home Assistant into B, as every later update will be, and passes its trial with the manual mark-good. Then two bundles that must fail are installed into A over SSH: one that never becomes healthy, one whose kernel hangs after the watchdog probe. Each must end in today's golden by itself, and each is repaired by hand from there back to B.

- **Lock text:** `<agent> · OTA M5 update into B`
- **Writes on the panel:** `system` (the update, by RAUC), `stback` twice (the failing bundles, by RAUC), `cache` 0–64 MiB (each `set-primary`, and the repairs), `metadata`, the counter.
- **Review:** `risk-reviewer`; covered by Jakub's one confirmation ([README](README.md#approvals-power-and-the-screen)); the agent switches the power with the plug.
- **Way back:** each failure ends in today's golden; the [repair from golden](#repair-from-todays-golden) restores B's saved boot copy and makes B primary again. A kernel that hangs before the `dw_wdt` probe needs the [breaker procedure](../ota.md#breaker-procedure); a good B without SSH needs [three power cuts in a row](#a-good-b-without-ssh). Before part 1 the [way back to the legacy system](#way-back-before-part-1) runs from A. From any state, the [way back from any state before M6](README.md#way-back-from-any-state-before-m6) still holds, because `cache` 64–320 MiB is never written.

## Rebooting

Every reboot in M5 runs as `m5_reboot <tag>`, in the shell of the [README](README.md#variables-and-helpers):
```sh
m5_reboot() {
	panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot || return 1
	panel 'test -s /tmp/wallview-boot || { echo "no /tmp/wallview-boot"; exit 1; }; (sleep 1; sh /tmp/wallview-boot reboot --force '"$1"') </dev/null >/tmp/m5-reboot.log 2>&1 & echo reboot-started' || return 1
	dropped=no
	for i in $(seq 1 18); do
		ssh "${SSH_OPTIONS[@]}" -o ServerAliveInterval=5 -o ServerAliveCountMax=3 "root@$PANEL" true 2>/dev/null || { dropped=yes; break; }
		sleep 5
	done
	echo "ssh-dropped=$dropped $(date)"
}
```
The reboot runs in the background, so an SSH call hanging on the dead connection cannot keep the lock down (seen in part 1); take the lock again as soon as the next system answers. `reboot-started` must print, and `ssh-dropped=yes` within about 90 s (`wallview-boot` resets by sysrq at 60 s by itself). On `ssh-dropped=no`: `panel 'cat /tmp/m5-reboot.log; cat /proc/cmdline; cut -d. -f1 /proc/uptime'`, stop and report in #54. The panel still runs the system it was in: this is not "a good B without SSH", and no power is cut. If the function returns without `reboot-started`, nothing was rebooted: run it again. `reboot-started` without an `ssh-dropped=` line means the second SSH call failed after starting the reboot: treat it as started and wait for the drop by hand. Every wait after a reboot counts from the drop. `--force` is needed everywhere: the handler's 900 s reboot hold may be set, and uptime is usually below `wallview-boot`'s 900 s floor.

## Preconditions

1. M4 is done: `panel 'wallview-state status'` says `booted=A`, `primary=A`, `slot_a_status=good`, `slot_b_status=good`, `slot_b_version=` empty, `manual_good=1`, `tries=0`; `$STORE/m4/slot-a-boot-copy.img` and its `SHA256SUMS` exist.
2. The Dev channel offers a version newer than A's: `curl -sSfL https://github.com/bzumik1/wallview/releases/download/channels/dev.json | jq -r .version` is newer than `slot_a_version`. If not, ask the coordinator for a Dev release; M5 waits for it.
3. Home Assistant shows the panel's update entity with that version as the latest, and the switch "Check for updates automatically" is on.
4. The breaker procedure's wait `W` is measured (M1).
5. Jakub's one confirmation covers M5 ([README](README.md#approvals-power-and-the-screen)), and `risk-reviewer` has given GO.

## `Start` in #7

> Start: OTA M5, the Dev release into B through the update entity (manual mark-good), then two failing bundles into A over SSH (no browser; a kernel that hangs after the watchdog probe), each ending in today's golden. Lock `<agent> · OTA M5 update into B` (gone at each reboot, taken again at once). Way back: from golden, B's saved boot copy back into `cache` 0–64 MiB, A bad, B primary, counter 0; a hang before the watchdog probe needs two power cuts with the plug; a good B without SSH needs three in a row.

## Way back before part 1

Only while B still holds the adopted legacy image (before Install in part 1). From A, under the lock:
```sh
panel 'wallview-ab set-primary B; echo "exit $?"'
panel 'wallview-state --admin --dry-run slot-set B status=good && wallview-state --admin slot-set B status=good'
panel 'wallview-state status'
```
`primary=B`, `slot_b_status=good`; then `m5_reboot m5-way-back`. The adopted legacy image starts. `set-primary B` puts B on trial; with `rauc.slot=B` its `init` starts the guard, which would reboot at 600 s because nothing in the legacy rootfs marks good, so the record is set good by hand before the reboot.

## Part 1: the update into B

1. Prepare on the Mac (no lock), as M2's preparation 1 and 2 with `m5` in place of `m2`:
   ```sh
   mkdir -p "$STORE/m5/bundle" && cd "$STORE/m5"
   curl -sSfL -o dev.json https://github.com/bzumik1/wallview/releases/download/channels/dev.json
   version_b=$(jq -r .version dev.json)
   curl -sSfL -o "bundle/wallview-$version_b.raucb" "$(jq -r .bundle dev.json)"
   [ "$(shasum -a 256 < "bundle/wallview-$version_b.raucb" | cut -d' ' -f1)" = "$(jq -r .sha256 dev.json)" ] && echo bundle-sha-ok
   cp "$STORE/m2/dev-root.crt" dev-root.crt
   RAUC=/var/tmp/wallview-rauc-host/host/bin/rauc
   limactl shell wallview -- bash -c 'set -e; t=$(mktemp -d /var/tmp/m5-extract.XXXXXX); cp "$1" "$t/bundle.raucb"
   	[ "$(sha256sum < "$t/bundle.raucb" | cut -d" " -f1)" = "$2" ]
   	"$3" extract --keyring="$4" "$t/bundle.raucb" "$t/extract"; cp -R "$t/extract" "$5"; rm -rf "$t"' _ \
   	"$STORE/m5/bundle/wallview-$version_b.raucb" "$(jq -r .sha256 dev.json)" "$RAUC" "$STORE/m5/dev-root.crt" "$STORE/m5/bundle/extract"
   commit_b=$(sed -n 's/^commit=//p' bundle/extract/manifest.raucm)
   echo "$version_b $commit_b" | tee slot-b.txt
   ```
   RAUC refuses to extract a bundle from the VM's virtiofs share ("bundle is stored on an unsafe filesystem", seen in M2), so the bundle is copied to the VM's own `/var/tmp`, its SHA-256 checked again, extracted there and the result copied back. The bundle is the one Home Assistant will install; the extract is only the source of the failing bundles.
2. The last resort works before anything is written, as in M4 command 1: Home Assistant answers, `switch.zasuvka` reads `on`, and a `switch.turn_on` on it succeeds. Stop otherwise. Then the lock, the state before: `"$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M5 update into B"`, `panel 'wallview-state status' > "$STORE/m5/status-before.txt"`.
3. Read `latest_version` of the panel's OS update entity (`update.<device>_wallview_os`) once more: it must equal `$version_b`; stop if it differs (the Dev channel moved; a #7 request for no Dev release during M5 has been posted). Then the agent, through Home Assistant (`update.install` on that entity): Install. The agent downloads, RAUC writes B, the backend runs `set-primary B`, the agent reboots. Watch "Last update" go through downloading, installing; note the time of the reboot.
4. Wait as in M4 command 5, but the loop starts, and the 25 minutes count, only after SSH has dropped: `until ! panel true 2>/dev/null; do sleep 5; done; date`. If the panel then answers with `rauc.slot=A` and "Last update" still reads downloading or installing, it was not the reboot: run the loop again. If "Last update" reads failed, or SSH has not dropped 30 minutes after Install, stop and report; `primary=A` is unchanged. Take the lock again and read `panel 'cat /proc/cmdline'` first: `wallview.slot=golden` means B's trial failed; [repair from golden](#repair-from-todays-golden) with `$STORE/m4/slot-a-boot-copy.img` and A in place of B (A primary, B bad), and report. If neither B nor golden answers within 25 minutes of the reboot, it is a hang before the watchdog probe: the agent runs the breaker procedure with the plug ([README](README.md#approvals-power-and-the-screen)). Otherwise check B as in M4 command 6, saved to `$STORE/m5/trial-b.txt`: `rauc.slot=B`, `VERSION_ID` is `$version_b`, `wallview-init: guard mode: trial`, `booted=B`, `slot_b_status=trial`, `slot_b_version=$version_b`, `slot_a_status=good`, `manual_good=1`, `tries=1`; the guard's line `slot B is on trial: reboot at 600 s of uptime unless it is marked good` (match on `reboot at 600 s`; an empty grep means "not proven", not "mode none"); the agent and the browser run. "Last update" = verifying.
5. Mark good as in M4 command 7, on its conditions, between 60 s and 9:00. Home Assistant does not show the health result: while B is on trial, "Last update detail" reads "`$version_b` runs on trial until it is marked good". The health line is read on the panel, and uptime and the last health line are checked again in the same command as the mark-good:
   ```sh
   panel 'u=$(cut -d. -f1 /proc/uptime); echo "uptime $u"; [ "$u" -ge 60 ] && [ "$u" -lt 540 ] && dmesg | grep "wallview-health: trial:" | tail -1 | grep -q "health passed, waiting for manual mark-good" && wallview-state mark-good --manual && kill -USR1 $(pidof wallview-guard) && echo marked'
   ```
   If `marked` does not print, read `panel 'wallview-state status'` first: `mark-good` may have succeeded with only the `kill` failing (the guard re-reads the record within 30 s). Otherwise read again with M4 command 7's read command and decide on its conditions.
   The guard logs `slot B is marked good: plain feeder`, `slot_b_status=good`; "Last update" becomes good. If a condition fails by 9:00, do not mark good: B's trial fails by itself and ends in today's golden; then [repair from golden](#repair-from-todays-golden) with `$STORE/m4/slot-a-boot-copy.img` and A in place of B (A primary, B bad), and report.
6. The good path: the last-resort check of step 2 again, then one more reboot as in M4 command 8 (tag `m5-good`): `m5_reboot m5-good`, with the wait loop cut to about 5 minutes (20 tries). In B again, `panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*plain feeder"'` shows `wallview-init: guard mode: feeder` and `slot B is good: plain feeder`; `slot_b_status=good`, and the counter, 1 at first, reads 0 once userspace is up. If B does not answer SSH within that, it is [a good B without SSH](#a-good-b-without-ssh); from here its repair is A's boot copy, as in steps 4 and 5, and M5 does not continue.
7. Before part 2, in the good B, the cold start of the kernel's watchdog settings:
   ```sh
   panel 'dmesg | grep -i "dw_wdt.*started at boot"; cat /proc/cmdline; wc -c < /proc/cmdline'
   ```
   `/proc/cmdline` contains `dw_wdt.start_at_boot=1` and `watchdog.open_timeout=60`, has no `root=` and no `rootwait`, and is under 512 bytes in all; the `started at boot` line is present. Stop otherwise and report in #54.
8. Save B's boot copy and append its SHA-256 under the relative name:
   ```sh
   len=$(panel 'wallview-state status' | sed -n 's/^slot_b_boot_length=//p')
   panel "head -c $len /dev/$(check_part cache 573440 786432)" > "$STORE/m5/slot-b-boot-copy.img"
   [ "$(bootlen "$STORE/m5/slot-b-boot-copy.img")" = "$len" ] && dd if="$STORE/m5/slot-b-boot-copy.img" bs=1 skip=64 count=12 2>/dev/null; echo
   [ "$(shasum -a 256 < "$STORE/m5/slot-b-boot-copy.img" | cut -d' ' -f1)" = "$(panel "head -c $len /dev/$(check_part cache 573440 786432) | sha256sum" | cut -d' ' -f1)" ] && echo saved-copy-ok
   (cd "$STORE/m5" && shasum -a 256 slot-b-boot-copy.img >> SHA256SUMS)
   ```
   The command line starts with `rauc.slot=B `, and `saved-copy-ok`.

From here B holds the new release, and A the first A/B release, both good.

## Part 2: two failing bundles

Both are built from B's own release, with B's version: the pre-install handler refuses a version that is not newer than the running one, so each install needs `/run/wallview/allow-downgrade`, which the handler removes. The bundles go in by `rauc install` over SSH, so the agent has no pending record: there is no hold.

### Build (on the Mac and in the VM, no lock)

```sh
cd "$STORE/m5"
slot=bundle/extract/wallview-slot.img
mkdir -p fail-browser/in fail-hang/in
head -c "$(bootlen "$slot")" "$slot" > fail-browser/in/boot.img
cp fail-browser/in/boot.img fail-hang/in/boot.img
tail -c +67108865 "$slot" > rootfs.erofs
```

The bundle without a browser: the rootfs without `S99wallview-kiosk`, re-packed as `tools/build-slot.sh` does, with the EROFS tools of the VM's Buildroot host directory (`~/build/br/host/bin`, the default of `build-slot.sh`):
```sh
limactl shell wallview -- bash -c 'set -e; cd "'"$STORE"'/m5"; root=$(mktemp -d /var/tmp/m5-root.XXXXXX)
	sudo ~/build/br/host/bin/fsck.erofs --extract="$root/r" --xattrs rootfs.erofs
	sudo rm "$root/r/etc/init.d/S99wallview-kiosk"
	sudo ~/build/br/host/bin/mkfs.erofs -zlz4hc,9 fail-browser/in/rootfs.erofs "$root/r"
	sudo chown "$(id -u)" fail-browser/in/rootfs.erofs; sudo rm -rf "$root"'
```

The bundle whose kernel hangs: B's boot image with ` panic=0 rdinit=/wallview-hang-test` appended to its command line, and B's rootfs. The missing `rdinit` sends the kernel to mount a root device that the command line does not name, and the panic with `panic=0` stops it without a reboot, after the driver probes. The header id covers only the kernel, ramdisk and second stage, so it stays valid:
```sh
python3 -I - fail-hang/in/boot.img <<'EOF'
import sys
path = sys.argv[1]
image = bytearray(open(path, "rb").read())
old = bytes(image[64:576]).rstrip(b"\0")
new = old + b" panic=0 rdinit=/wallview-hang-test"
assert b"\0" not in old and len(new) <= 511 - len(b"rauc.slot=A ")
image[64:576] = new.ljust(512, b"\0")
open(path, "wb").write(image)
EOF
cp rootfs.erofs fail-hang/in/rootfs.erofs
```

Both bundles, signed with the development key. `build-bundle.sh` runs `fsck.erofs` under `sudo`, whose path does not include the Buildroot host directory, so `FSCK_EROFS` names it; the `env` arguments are expanded on the Mac, so the VM's home is read first:
```sh
vm_home=$(limactl shell wallview -- printenv HOME)
limactl shell wallview -- test -x "$vm_home/build/br/host/bin/fsck.erofs" && echo fsck-ok
for f in fail-browser fail-hang; do
	limactl shell wallview -- env RAUC=/var/tmp/wallview-rauc-host/host/bin/rauc FSCK_EROFS="$vm_home/build/br/host/bin/fsck.erofs" \
		SIGNING_CERT=$REPO/buildroot/board/wallview/keys/dev-signing.crt SIGNING_KEY=$HOME/WallView/local/keys/dev-signing.key \
		KEYRING="$STORE/m5/dev-root.crt" \
		bash $REPO/tools/build-bundle.sh "$STORE/m5/$f/in/boot.img" "$STORE/m5/$f/in/rootfs.erofs" "$version_b" dev "$commit_b" "$STORE/m5/$f/out" || break
done
ls -l fail-*/out/*.raucb; shasum -a 256 fail-*/out/*.raucb | tee -a SHA256SUMS
```
`build-bundle.sh` signs a bundle before it checks it, so a failed run leaves a bundle in `out/`: `fsck-ok` must print, and the loop `built …` twice; otherwise no install, and the failed run's bundle and its `SHA256SUMS` line are removed before the next run: `rm -rf fail-*/out; grep -v '\.raucb$' SHA256SUMS > SHA256SUMS.new && mv SHA256SUMS.new SHA256SUMS; grep -c 'slot-b-boot-copy.img$' SHA256SUMS` (must print 1; repair step 2 needs that line). Check before any install: `n=$(panel 'wc -c < /proc/cmdline'); [ "${n:-0}" -gt 0 ] && [ $((n + 35)) -lt 512 ] && echo "hang-cmdline-fits $n"` in the good B (the loader's whole command line must stay under 512 bytes, `docs/ota.md`); `dd if=fail-hang/in/boot.img bs=1 skip=64 count=512 2>/dev/null | tr -d '\0'` ends with `rdinit=/wallview-hang-test`; the browser bundle's extract (`"$RAUC" extract` as in part 1) has no `etc/init.d/S99wallview-kiosk` in its rootfs.

### Install one failing bundle into A

The same commands for each, `$f` being `fail-browser`, then `fail-hang`. The counter reads 0, B runs good, the last-resort check of part 1 step 2 passes again, under the lock:
```sh
b=$(ls "$STORE/m5/$f/out/"*.raucb)
panel 'cat > /tmp/m5.raucb' < "$b"
[ "$(panel 'sha256sum /tmp/m5.raucb' | cut -d' ' -f1)" = "$(shasum -a 256 < "$b" | cut -d' ' -f1)" ] && echo upload-ok
panel 'wallview-state status' | tee "$STORE/m5/$f/status-before.txt"
panel 'mkdir -p /run/wallview && touch /run/wallview/allow-downgrade && rauc install /tmp/m5.raucb; echo "exit $?"; rm -f /tmp/m5.raucb'
panel 'wallview-state status; dd if=/dev/'"$(check_part cache 573440 786432)"' bs=1 skip=64 count=512 2>/dev/null | tr -d "\0"; echo'
```
- `rauc install` exits 0. On a refusal or an error RAUC switched nothing: `primary=B` stays, and the step stops there with the output in #54.
- `primary=A`, `slot_a_status=trial`, `slot_a_version=$version_b`, `slot_b_status=good`, `manual_good=1`, `copy_pending=0`, `tries=0`.
- The boot copy's command line starts with `rauc.slot=A `; for `fail-hang` it ends with `rdinit=/wallview-hang-test`.

Then the last-resort check again, and `m5_reboot "m5-$f"`; the time of the drop is the reboot's time.

### Expected: no browser

A starts on trial, without the browser. When it answers, take the lock again and read, without changing anything:
```sh
panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*reboot at"; wallview-state status | grep -E "^(booted|slot_a_status|tries)="; pidof wallview-browser cog; pidof wallview-agent'
```
Both `wallview-init: guard mode: trial` and the guard's own `slot A is on trial: reboot at 600 s` line must show (the trial deadline is the only way back here), `booted=A`, `slot_a_status=trial`, no browser, the agent runs. The agent has no pending record, yet it still shows "Last update" as live `verifying` while A runs on trial; it returns to part 1's result once B runs again, and no hold is set. Never mark good. The guard reboots at 600 s; the second start of A does the same, and the third start (about 22 minutes after the first) is today's golden; wait up to 30 minutes for it.

### Expected: the hanging kernel

Nothing answers. The screen stays on the boot logo or dark, and the panel resets twice through the watchdog (a reset follows the panic by about 21 s; the kernel's `watchdog.open_timeout` of 60 s plus the hardware timeout is only an upper bound for each); the third start, within about 6 minutes, is today's golden.

If neither A nor golden answers within 30 minutes of the reboot for `fail-browser`, or 25 minutes for `fail-hang`, it is a hang before the watchdog probe: the agent runs the breaker procedure with the plug ([README](README.md#approvals-power-and-the-screen)).

### Repair from today's golden

`panel 'cat /proc/cmdline'` shows `wallview.slot=golden`; take the lock again. Today's golden does not mount `/data`, so what survived is read only after the repair, from B (see the end of this section). Then:
1. `golden_hold` prints `golden-hold` (stop otherwise); then `panel '/tmp/wallview-state status'`, to see the record before anything is written.
2. The image is `IMG=$STORE/m5/slot-b-boot-copy.img` (`$STORE/m4/slot-a-boot-copy.img` in part 1 steps 4, 5 and 6): `[ -s "$IMG" ] && [ "$(wc -c < "$IMG" | tr -d ' ')" = "$(bootlen "$IMG")" ] && grep -q "$(shasum -a 256 < "$IMG" | cut -d' ' -f1)  $(basename "$IMG")" "$(dirname "$IMG")/SHA256SUMS" && echo boot-copy-ok` (stop otherwise). Then `IMAGE=$IMG "$REPO"/tools/install-panel.sh $PANEL primary` (from golden it writes and reads back without rebooting).
3. Each command with a dry run first (`golden_hold` uploaded the state tool):
   ```sh
   for c in "slot-set A status=bad reason=trial-failed" "slot-set B primary" "tries 0"; do
   	panel "/tmp/wallview-state --admin --dry-run $c && /tmp/wallview-state --admin $c" || break
   done
   panel '/tmp/wallview-state status'
   ```
   `primary=B`, `slot_b_status=good`, `slot_a_status=bad`, `slot_a_reason=trial-failed`, `manual_good=1`, `tries=0`. `$STORE/m2/wallview-state` is the tool M2 used; if a release since then changed the record format (`status` from it says `record=unknown-format`), stop: the tool of B's release (`usr/sbin/wallview-state` in `rootfs.erofs`) is used only after a review in #54.
4. `m5_reboot m5-repair`. B starts good: `panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*plain feeder"'` shows `wallview-init: guard mode: feeder` and `slot B is good: plain feeder`, `booted=B`, the counter goes from 1 to 0. If B does not answer SSH within about 5 minutes of the drop, it is [a good B without SSH](#a-good-b-without-ssh).
5. Take the lock again. What survived, from B, to `$STORE/m5/$f/`: `panel 'tail -6 /data/wallview/log/boots; ls -l /data/wallview/pstore'` and the pstore files of the failed boots (the hang's panic message, `VFS: Unable to mount root fs`, for `fail-hang`).

Only after the repair of `fail-browser` succeeded does `fail-hang` follow.

## A good B without SSH

After part 1 step 5, B is good: its guard never reboots, and the health service sets the counter to 0 about 60 s after userspace is up, with or without Wi-Fi. Two power cuts then end at counter 2, which is B again. So if B does not answer SSH within about 5 minutes of a reboot, the agent cuts the power three times in a row, each start cut at 30 s after its `on` (off, at least 10 s, on, off at 30 s, at least 10 s, on, off at 30 s, at least 10 s, on). The third start is golden: wait for SSH and require `wallview.slot=golden` on the command line. If golden does not answer within 5 minutes of the third `on`, one more such cycle (off at 30 s, at least 10 s, on) at a time until it does. From golden, reached after part 1 step 6, the repair is as in part 1 steps 4 and 5: the [repair from golden](#repair-from-todays-golden) with `$STORE/m4/slot-a-boot-copy.img`, `slot-set B status=bad reason=trial-failed`, `slot-set A primary`, `tries 0`; the report names this case and M5 does not continue. Reached after a part 2 repair, the repair is the one in that section, with B's boot copy.

## The end

1. In Home Assistant, "Check for updates": the update entity shows no update (B runs the Dev channel's version), and "Last update" is still part 1's good result; no hold was set.
2. `panel 'wallview-state status'`: `booted=B`, `primary=B`, `slot_b_status=good`, `slot_b_version=$version_b`, `slot_a_status=bad`, `slot_a_reason=trial-failed`, `manual_good=1`, `tries=0`. Save it to `$STORE/m5/status-after.txt`.
3. Delete the failing bundles' build inputs in the VM's `/var/tmp` if any remain (`ls -d /var/tmp/m5-root.*`), never anything else there. The bundles stay in `$STORE/m5`.

Release the lock. From here the way back from B is "Previous version" only once A holds a good image again; until M6, the way back from any state is in the [README](README.md#way-back-from-any-state-before-m6).

## `Done` in #7

> Done: OTA M5. `$version_b` installed into B from the update entity, trial passed with manual mark-good. A bundle without a browser and a kernel that hangs after the watchdog probe each ended in today's golden by themselves (… and … minutes); repaired to B each time (the agent had no record of them: "Last update" unchanged, no hold). B good primary, A bad (trial failed), manual mark-good on. Way back: from today's golden, B's saved boot copy, A bad, B primary, counter 0; to reach golden from a good B without SSH, three power cuts in a row with the plug, each start cut at 30 s. Lock released.
