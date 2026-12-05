# M2: write slot A and slot B, create the state record

Slot A (`stback`) gets the first A/B release, slot B (`system`) the legacy boot image, both verified by reading back. Then the state record is created: B good and primary (the adopted legacy image, without a version), golden's references adopted from today's golden, A installing with the signed manifest's values. Nothing is booted from the slots: the boot copy in `cache` 0–64 MiB stays the legacy boot image without `rauc.slot=`, so the panel keeps starting the legacy system on the legacy path.

This is the first write to `system`, which today holds a leftover Chromium root of #18 (unused by `main`) instead of Android's system, so the loader's Android fallback and `wallview-boot android` already lead to no working Android; from here on `system` holds slot B. The M0 copy restores the leftover. **Jakub confirms this step in the running thread before it starts.**

- **Lock text:** `<agent> · OTA M2 write slots`
- **Writes on the panel:** `stback` (the slot image, at most 1 GiB), `system` (the legacy boot image, about 41 MB), `metadata` bytes 0–8191 (the record). Not `cache`, `misc`, `backup` or `recovery`.
- **Review:** `risk-reviewer`, and Jakub's confirmation.
- **Way back:** see [below](#way-back): clear the record, then write the M0 copies of `system` and `stback` back.

## Preconditions

1. M0 and both parts of M1 are done; the breaker procedure is measured.
2. Merged in `main` and contained in the bundle used here:
   - the userspace end of the trial (brief item 1 in #54): `wallview-health` calls `wallview-state userspace-up` and `mark-good`, honours the manual mark-good flag, and sends `SIGUSR1` to `wallview-guard`;
   - the supervisor's deadman finds its feeder through `/proc/*/comm` as `watchdog` or `wallview-guard` (the #89 note in #54), and #89 itself.
3. One install of that `main` into the legacy layout is done and running: `tools/install-panel.sh <panel> primary` (the coordinator's shared install, through today's golden, which proves golden still starts). It is the last install into the legacy layout until M6 ([freeze](README.md#freeze-from-m2-to-m6)). Check on the panel: `panel 'cat /etc/os-release; pidof watchdog; ls -l /usr/sbin/wallview-state /usr/lib/wallview/wallview-ab'`.
4. `backup` has not changed since M0:
   ```sh
   dev=$(check_part backup 335872 229376)
   panel "head -c 2048 /dev/$dev" > /tmp/m2-golden-head.img
   len=$(bootlen /tmp/m2-golden-head.img)
   panel "head -c $len /dev/$dev | sha256sum"
   ```
   prints the golden reference recorded in `$STORE/m0/m0.log`.
5. The counter is 0 and the panel runs the legacy system: `panel 'wallview-state tries; grep -c rauc.slot= /proc/cmdline; grep " / erofs " /proc/mounts'` prints `0`, `0` and the EROFS mount.
6. `panel 'wallview-state status'` says `record=invalid` (nothing was ever written to `metadata`'s record area). Anything else: stop and compare with `$STORE/m0/metadata.img`.

## Preparation on the Mac (no lock)

1. The bundle of the Dev channel, and its CI boot image:
   ```sh
   mkdir -p "$STORE/m2/bundle" "$STORE/m2/boot" && cd "$STORE/m2"
   curl -sSfL -o dev.json https://github.com/bzumik1/wallview/releases/download/channels/dev.json
   version=$(jq -r .version dev.json)
   curl -sSfL -o "bundle/wallview-$version.raucb" "$(jq -r .bundle dev.json)"
   [ "$(shasum -a 256 < "bundle/wallview-$version.raucb" | cut -d' ' -f1)" = "$(jq -r .sha256 dev.json)" ] && echo bundle-sha-ok
   cp $REPO/buildroot/board/wallview/keys/dev-root.crt dev-root.crt
   ```
2. Verify the signature and extract it in the VM (the VM sees `$STORE` at the same path):
   ```sh
   RAUC=/var/tmp/wallview-rauc-host/host/bin/rauc
   limactl shell wallview -- "$RAUC" info --keyring="$STORE/m2/dev-root.crt" "$STORE/m2/bundle/wallview-$version.raucb" > bundle/info.txt
   limactl shell wallview -- bash -c 'set -e; t=$(mktemp -d /var/tmp/m2-extract.XXXXXX); cp "$1" "$t/bundle.raucb"
   	[ "$(sha256sum < "$t/bundle.raucb" | cut -d" " -f1)" = "$2" ]
   	"$3" extract --keyring="$4" "$t/bundle.raucb" "$t/extract"; cp -R "$t/extract" "$5"; rm -rf "$t"' _ \
   	"$STORE/m2/bundle/wallview-$version.raucb" "$(jq -r .sha256 dev.json)" "$RAUC" "$STORE/m2/dev-root.crt" "$STORE/m2/bundle/extract"
   grep -E '^(compatible|version|variant|commit|sha256|size)=' bundle/extract/manifest.raucm
   ```
   The manifest says `compatible=wallview-nspanel-pro-86`, `version=$version`, `variant=dev`, and under `[image.system]` the `sha256=` and `size=` of `bundle/extract/wallview-slot.img`:
   ```sh
   len_a=$(wc -c < bundle/extract/wallview-slot.img | tr -d ' ')
   sha_a=$(shasum -a 256 < bundle/extract/wallview-slot.img | cut -d' ' -f1)
   commit=$(sed -n 's/^commit=//p' bundle/extract/manifest.raucm)
   echo "$version $len_a $sha_a $commit" | tee slot-a.txt
   ```
   `len_a` is at most 1073741824.
3. The boot image artifact of the CI run that built that bundle, for M3:
   ```sh
   run=$(gh run list -R bzumik1/wallview -w bundle.yml -c "$commit" --json databaseId -q '.[0].databaseId')
   gh run download "$run" -R bzumik1/wallview -n wallview-boot-image -D boot
   (cd boot && shasum -a 256 -c SHA256SUMS) && [ "$(cat boot/commit)" = "$commit" ]
   [ "$(head -c "$(wc -c < boot/recovery-wallview.img)" bundle/extract/wallview-slot.img | shasum -a 256)" = "$(shasum -a 256 < boot/recovery-wallview.img)" ] && echo boot-image-matches-slot-a
   grep -c rauc.slot= boot/cmdline
   ```
   The last line prints `0`: a slot's own command line never contains `rauc.slot=`.
4. The bundle contains precondition 2. A slot whose health service still resets the counter itself (`wallview-boot confirm`, `reboot --reset-tries`) would restart a broken trial every 10 minutes instead of reaching golden. `wallview-health` keeps both calls for the legacy layout, behind its `rauc.slot=` branch, so the check compares the bundle's copy with the commit's, whose tests show the A/B path never runs them:
   ```sh
   tail -c +67108865 bundle/extract/wallview-slot.img > bundle/rootfs.erofs
   limactl shell wallview -- bash -c 'cd "'"$STORE"'/m2/bundle"; root=$(mktemp -d /var/tmp/m2-root.XXXXXX)
   	sudo ~/build/br/host/bin/fsck.erofs --extract="$root/r" rootfs.erofs >/dev/null && h="$root/r/usr/sbin/wallview-health"
   	echo "userspace-up $(grep -c userspace-up "$h") mark-good $(grep -c mark-good "$h") guard $(grep -c wallview-guard "$h")"
   	cp "$h" wallview-health; sudo rm -rf "$root"'
   git -C "$REPO" fetch -q origin
   git -C "$REPO" show "$commit:buildroot/board/wallview/rootfs-overlay/usr/sbin/wallview-health" | cmp - bundle/wallview-health && echo health-matches-commit
   for m in <the merge commits of precondition 2>; do git -C "$REPO" merge-base --is-ancestor "$m" "$commit" && echo "$m contained"; done
   grep -c dw_wdt.start_at_boot=1 boot/cmdline
   ```
   `userspace-up`, `mark-good` and `guard` are at least 1; `health-matches-commit` is printed; every merge commit is contained; the last line prints `1` (the watchdog starts at probe on a cold loader start, which M3's kexec does not exercise).

## `Start` in #7

> Start: OTA M2, Jakub confirmed. Writes slot A (`stback`) with the first A/B release, slot B (`system`) with the legacy boot image, and creates the state record; nothing is booted from them. Freeze from now until M6: no `install-panel.sh primary` and no install of `main` into the legacy layout (coordinator, please hold the shared installs). Lock `<agent> · OTA M2 write slots`. Way back: `wallview-state --admin clear`, then the M0 copies of `system` and `stback`.

## Commands

1. Lock, then save what M2 builds on (the legacy images as installed by precondition 3, and the state tool that writes the record):
   ```sh
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M2 write slots"
   cd "$STORE/m2"
   dev=$(check_part cache 573440 786432)
   panel "head -c 335544320 /dev/$dev" > legacy-cache-320.img
   [ "$(shasum -a 256 < legacy-cache-320.img | cut -d' ' -f1)" = "$(panel "head -c 335544320 /dev/$dev | sha256sum" | cut -d' ' -f1)" ] && echo cache-copy-ok
   head -c "$(bootlen legacy-cache-320.img)" legacy-cache-320.img > legacy-boot.img
   dd if=legacy-boot.img bs=1 skip=64 count=512 2>/dev/null | tr -d '\0' | grep -c rauc.slot=
   panel 'cat /usr/sbin/wallview-state' > wallview-state
   [ "$(shasum -a 256 < wallview-state | cut -d' ' -f1)" = "$(panel 'sha256sum /usr/sbin/wallview-state' | cut -d' ' -f1)" ] && echo state-tool-ok
   shasum -a 256 legacy-cache-320.img legacy-boot.img wallview-state > SHA256SUMS
   ```
   `grep -c` prints `0`.
2. Check both targets: the right partition, not mounted, no holders, no loop device on them:
   ```sh
   dev_a=$(check_part stback 5883904 2097152); dev_b=$(check_part system 1359872 3145728)
   for dev in $dev_a $dev_b; do panel "grep -c '^/dev/$dev ' /proc/mounts; ls /sys/class/block/$dev/holders | grep -c .; cat /sys/block/loop*/loop/backing_file 2>/dev/null | grep -cx /dev/$dev"; done
   ```
   Every count is 0.
3. Write slot A and read it back from the device:
   ```sh
   panel "dd of=/dev/$dev_a bs=1M conv=fsync 2>/dev/null" < bundle/extract/wallview-slot.img
   panel "sync; echo 3 > /proc/sys/vm/drop_caches; head -c $len_a /dev/$dev_a | sha256sum"
   ```
   The hash is `sha_a`.
4. Write slot B and read it back:
   ```sh
   len_b=$(wc -c < legacy-boot.img | tr -d ' ')
   panel "dd of=/dev/$dev_b bs=1M conv=fsync 2>/dev/null" < legacy-boot.img
   panel "sync; echo 3 > /proc/sys/vm/drop_caches; head -c $len_b /dev/$dev_b | sha256sum"
   ```
   The hash is the one of `legacy-boot.img` in `SHA256SUMS`.
5. The record, each command first as a dry run (it must exit 0 and print only writes to `metadata` bytes 0–8191), then for real, with the README's `state` helper:
   ```sh
   state --admin init
   state --admin slot-adopt B
   state --admin slot-set B status=good primary
   state --admin golden-adopt
   state --admin expect A "$version" "$len_a" "$sha_a"
   ```
   Stop at the first command that does not exit 0. `slot-set B` gets no `version=`: an adopted legacy image is recognised by a slot without a version (`docs/ota.md`, "`init` on a slot", step 3).

## Checks

1. `panel 'wallview-state status'`:
   - `record=valid`, `primary=B`, all four flags 0, `repair_counter=0`, `tries=0`;
   - `slot_b_status=good`, `slot_b_reason=none`, `slot_b_version=` empty, `slot_b_boot_length` = `bootlen legacy-boot.img`, `slot_b_boot_sha256` = `bootsum legacy-boot.img`;
   - `slot_a_status=installing`, `slot_a_version=$version`, `slot_a_expected_length=$len_a`, `slot_a_expected_sha256=$sha_a`;
   - `golden_length` and `golden_sha256` equal the golden reference of M0.
2. `cache` 0–320 MiB is unchanged: `panel "head -c 335544320 /dev/$(check_part cache 573440 786432) | sha256sum"` equals `legacy-cache-320.img`'s hash.
3. One plain reboot shows that the record changes nothing for the legacy system:
   ```sh
   panel 'cat > /tmp/wallview-boot' < $REPO/initramfs/wallview-boot
   panel '(sleep 1; sh /tmp/wallview-boot reboot --force m2-check) </dev/null >/dev/null 2>&1 &'
   sleep 30; for i in $(seq 1 60); do panel true 2>/dev/null && break; sleep 5; done
   panel 'grep -c rauc.slot= /proc/cmdline; grep " / erofs " /proc/mounts; pidof watchdog; wallview-state status | grep -E "^(record|primary|record_sequence)="'
   ```
   No `rauc.slot=`, the EROFS root, the BusyBox `watchdog` as the feeder, and the same record and sequence number. Once the supervisor has confirmed, `wallview-state tries` reads 0.

Then release the lock: `"$REPO"/tools/panel-lock.sh root@$PANEL release "<agent> · OTA M2 write slots"`.

## Way back

From the legacy system, under the same lock text:
1. `metadata` bytes 0–8191 back from M0, verified:
   ```sh
   dev_m=$(check_part metadata 4505600 32768)
   head -c 8192 "$STORE/m0/metadata.img" | panel 'cat > /tmp/metadata-head.img'
   panel "[ \$(wc -c < /tmp/metadata-head.img) -eq 8192 ] && dd if=/tmp/metadata-head.img of=/dev/$dev_m bs=512 count=16 conv=fsync 2>/dev/null"
   [ "$(panel "sync; echo 3 > /proc/sys/vm/drop_caches; head -c 8192 /dev/$dev_m | sha256sum" | cut -d' ' -f1)" = "$(head -c 8192 "$STORE/m0/metadata.img" | shasum -a 256 | cut -d' ' -f1)" ] && echo metadata-restored
   ```
   `wallview-state status` then says `record=invalid`, as before M2. The legacy system never reads the record, so this alone returns it to the pre-M2 state except for the slot contents.
2. To restore `system` and `stback` as they were at M0, with `dev_b` and `dev_a` from `check_part` as in command 2:
   ```sh
   panel "dd of=/dev/$dev_b bs=1M conv=fsync 2>/dev/null" < "$STORE/m0/system.img"
   panel "sync; echo 3 > /proc/sys/vm/drop_caches; sha256sum /dev/$dev_b"
   panel "dd of=/dev/$dev_a bs=1M conv=fsync 2>/dev/null" < "$STORE/m0/stback.img"
   panel "sync; echo 3 > /proc/sys/vm/drop_caches; sha256sum /dev/$dev_a"
   ```
   Both hashes equal the ones in `$STORE/m0/SHA256SUMS`.

A failure in the middle of command 3 or 4 leaves a slot that nothing references (no record yet): write it again. A failure in command 5 (exit 1 refused, or 3 after a write started): run step 1 of the way back, then start command 5 again from `init` after the cause is understood and reviewed.

## `Done` in #7

> Done: OTA M2, slot A holds release `$version`, slot B the legacy boot image, both read back; record: B good primary (adopted), A installing; golden references adopted. The panel still starts the legacy system. Freeze until M6 holds. Way back: `wallview-state --admin clear`, then the M0 copies of `system` and `stback`. Lock released.
