# M6: the new golden

The boot image of a good slot replaces today's golden in `backup`, after the gates of `docs/ota.md` ("M6, the new golden"). Then the manual mark-good flag is cleared and the panel runs the full A/B design. Today's golden stays on the Mac (`$STORE/m0/backup.img`).

- **Lock text:** `<agent> · OTA M6 new golden` for the gates, `<agent> · OTA M6 new golden write` for the write (its own lock session)
- **Writes on the panel:** gates 3 and 4: nothing by hand (each reset counts one loader start, which `S` resets); gate 5: the record and the counter (golden's real `retry` decision); the write: `backup`, then the record's golden references; at the end the record's manual flag.
- **Review:** `risk-reviewer` for this file, and again for the exact write commands in "The write", which came with the pull request that adds `write-golden` to the state tool (`docs/ota.md`, "`write-golden`"). Jakub's one confirmation covers the gates and the write ([README](README.md#approvals-power-and-the-screen)); the write still needs both `risk-reviewer` passes.
- **Way back:** every gate runs with today's golden intact in `backup`, and a failed gate stops M6 there. A torn write leaves `backup` without magic: the loader falls through to `cache`, the good primary `S` starts, and after review the same `write-golden` runs again. If that second run also fails, `S` keeps running with no rescue image in `backup`: M6 stops, nothing is installed, and Jakub decides. `write-golden` writes only the booted slot's own boot image, so it cannot write today's golden back. That way back would be a raw `dd` of `$STORE/m0/backup.img`'s boot image (sector 0 zeroed, body, read back, sector 0 last) followed by `wallview-state --admin golden-adopt`. It is not written yet and needs its own procedure and `risk-reviewer` pass. After a complete write, `backup` holds an image that already passed every gate.

## The candidate

The candidate is the boot image of the slot whose release contains `write-golden` and golden's access from `/data` (precondition 4): as a slot image's first `bootlen` bytes, without `rauc.slot=` (the loader adds `wallview.slot=golden`; golden's `init` takes the legacy path and then `ab_golden`). If B's release of M5 lacks either, a Dev release that has both is first installed into A exactly as M5 part 1 (roles swapped: into A, trial, manual mark-good, A's boot copy saved), and A is the candidate's slot; call it `S` below.

On the Mac, as M2's preparation for that release: the bundle, its extract, and the CI boot image artifact of its commit in `$STORE/m6/boot` (`SHA256SUMS` and `commit` checked). Then:
```sh
cd "$STORE/m6"
head -c "$(bootlen bundle/extract/wallview-slot.img)" bundle/extract/wallview-slot.img > candidate.img
cmp candidate.img boot/recovery-wallview.img && dd if=candidate.img bs=1 skip=64 count=512 2>/dev/null | tr -d '\0' | grep -c rauc.slot=
shasum -a 256 candidate.img | tee SHA256SUMS
```
`cmp` is silent and the count is `0`. `bootlen candidate.img` is at most 67108864 (64 MiB, the state tool's limit for a boot image; `backup` itself has 229376 sectors).

## Preconditions

**Stop:** do not run `write-golden` from a release in which golden does not return to a good slot by itself when one record copy is unreadable (`docs/ota.md`, "`write-golden`"). Before the write, check that the release's commit contains the return: `git grep -c -e --unreadable-copy <commit> -- initramfs/ab.sh initramfs/state/wallview-state.c` must list both files. For both slots `git merge-base --is-ancestor 375f9563 <commit of the slot's release>` must succeed (#464), both record copies must read as `valid`, both slots must be good, and `wallview-boot status`, run from a slot that prints the line, must say `boot command: ok`: a golden that fails before it confirms the open chain can end in the vendor chain, which needs that command. Otherwise the stop stands. No gate below covers the return after a read error: gate kexecs make one decision and never wait.

1. M5 is done, and `S` is good and primary: `panel 'wallview-state status'` says `booted=S`, `primary=S`, S's `slot_<a|b>_status=good`, `manual_good=1`, `tries=0`.
2. `backup` still has the golden reference of M0, and `golden_length`/`golden_sha256` in `status` are those of M0.
3. The pull request that adds `write-golden` is merged, its commands are in this file (section "The write"), and `risk-reviewer` has passed them.
4. Golden's access from `/data` is merged and in the candidate (`docs/ota.md`, Golden, "Access from `/data`"; the M1 layout part of implementation order item 9): golden reads `/data` through a read-only loop, mounted `ro,noload`, copies `/data/wallview/wpa_supplicant.conf` and `/data/wallview/ssh/authorized_keys` into RAM, unmounts it, and brings up Wi-Fi and SSH from the copies. The M1 files are still in place: `panel 'ls -l /data/wallview/wpa_supplicant.conf /data/wallview/ssh/authorized_keys'`. A CI image has no built-in Wi-Fi or SSH key, so without it the candidate as golden would have no remote path, which the migration rule forbids; gates 3 and 4 depend on it too.
5. Jakub's one confirmation covers the gates and the write ([README](README.md#approvals-power-and-the-screen)), and `risk-reviewer` has given GO for the gates.

## `Start` in #7

> Start: OTA M6 gates for the new golden (5 loader boots, VM golden decisions, three kexec tests of the candidate as golden). Nothing is written to `backup` yet. Lock `<agent> · OTA M6 new golden` (gone at each reboot, taken again at once). Way back: today's golden stays in `backup`; after a kexec of the candidate (gates 3 and 5), if no `S` answers within 15 minutes, one power cut with the plug starts `S`; only if `S` stays silent 5 minutes after a loader start (a reboot, reset or that cut), three power cuts with the plug at `W` reach today's golden, then M5's repair from golden with `S`'s saved boot copy.

## Gates

Each gate's output is saved to `$STORE/m6/gate<n>.txt`. Any gate that fails stops M6; report in #54.

1. **Five loader boots of the candidate as the boot copy.** The boots ring counts the starts of `S`'s boot copy through the loader; its header `id` is the candidate's (a different command line, the same kernel and initramfs):
   ```sh
   [ "$(dd if=candidate.img bs=1 skip=576 count=32 2>/dev/null | xxd -p)" = "$(panel "dd if=/dev/$(check_part cache 573440 786432) bs=1 skip=576 count=32 2>/dev/null" | xxd -p)" ] && echo same-id
   panel 'tail -20 /data/wallview/log/boots'
   ```
   Count the starts of `S` since its boot copy was written (M5 part 1, or the install of the `write-golden` release), not kexec starts. Below 5: plain reboots under the lock, as M4 command 5, one at a time, each with `tries` back at 0 before the next.
2. **Golden decisions in the build VM**, at the candidate's commit: `git -C "$REPO" worktree add "$STORE/m6/tree" <commit>` (below `~/WallView`, so the VM sees it at the same path), `limactl shell wallview -- bash "$STORE/m6/tree/tools/test-state.sh"`, then `git -C "$REPO" worktree remove "$STORE/m6/tree"`. It passes every `golden-decide` and `golden-repair` row.
3. **Rescue branch, kexec with `wallview.test=1`.** The counter is 0:
   ```sh
   OUT=$STORE/m6/boot SLOT=golden EXTRA_CMDLINE="wallview.test=1" "$REPO"/tools/kexec-panel.sh $PANEL
   ```
   Golden's command line has no `rauc.slot=`, so `init` takes the legacy path: the BusyBox `watchdog` (`-T 30`) feeds `/dev/watchdog`, not the guard, and with `wallview.test=1` golden only reports its decision and does not reboot. When it answers (golden starts Wi-Fi and SSH first), take the lock again and read:
   ```sh
   panel 'cat /proc/cmdline; echo; pidof watchdog; dmesg | grep wallview-init | tail -20; ip -4 addr show wlan0 | grep -c inet; grep -c " /run/wallview-data " /proc/mounts; true'
   cache=$(check_part cache 573440 786432) && panel "dd if=/dev/$cache bs=4 skip=83886360 count=1 2>/dev/null | od -An -t x1"
   ```
   `wallview.slot=golden` and `wallview.test=1`, no `rauc.slot=`; the BusyBox `watchdog` runs (its timeout cannot be read: `CONFIG_WATCHDOG_SYSFS` is off and BusyBox holds the device); `golden access: Wi-Fi from /data` and `golden access: SSH keys from /data`, and `grep -c ' /run/wallview-data ' /proc/mounts` is 0; `golden decision <d>, action <a>, …` with the decision of the row "boot copy names a good slot" (`retry`, the first time), and `wallview.test=1: golden only reports its decision, no reboot`; a Wi-Fi address; this SSH session. The last line is the `feature_incompat` field of `/data`'s ext4 superblock (`cache` + 320 MiB + 1024 + 0x60); its first byte must have bit `0x04` set (`needs_recovery`, for example `c6`). `kexec-panel.sh` runs `sync; kexec -e` with `/data` mounted, so golden met a journal that needs recovery, which is its real entry state after a watchdog reset, and still read both files through `noload`. If the bit is clear, gate 3 proved only a clean `/data`: stop and report to `risk-reviewer` before the write. An empty last line (`check_part` refused) is a failed gate, not a clear bit. A decision other than `retry` (for example `copy-again`, which would make gate 5 write `cache`) fails gate 3.

   If golden does not answer within 6 minutes, gate 3 has failed. A hang in its kernel resets through the watchdog (the kernel stops feeding at `watchdog.open_timeout`, 60 s, when nothing opened it), and the loader starts `S`, because the counter was 0. A golden that runs without Wi-Fi or SSH stays up: the BusyBox `watchdog` feeds and `wallview.test=1` stops its reboot. If no `S` answers within 15 minutes of the kexec, the agent cuts the power once with the plug ([README](README.md#approvals-power-and-the-screen)): the counter goes to 1 and `S` starts.
4. **Watchdog reset of golden.** Still in gate 3's golden, under the lock: `panel 'kill -STOP $(pidof watchdog)'`. Within 60 s of the `kill -STOP` the watchdog resets the panel (35 s measured on 2026-12-04); still answering at 60 s fails the gate: `reboot -f` and stop. The loader counts 1 and starts `S`, which sets the counter back to 0 once userspace is up. Golden writes no line to the boots ring and its console carries no `wallview-boot: id=` tag, so `wallview-log` does not use that console when the `misc` log slots changed: `S`'s line reads `ending=unknown` with `after the rescue system`, and its `raw_cru` has bit 3 newly set (a watchdog reset, `docs/logging.md`). The proof of the sudden ending is golden's console, which `S` saves as a new directory under `/data/wallview/pstore` (`saved-by-boot-id` starts with `S`'s ring id): it has `wallview.slot=golden` and no `reboot:` or `sysrq:` line. Copy it to `$STORE/m6/`. Then the same kernel and initramfs as a slot, as M3 test 2: the counter is 0, `OUT=$STORE/m6/boot SLOT=primary EXTRA_CMDLINE="rauc.slot=S wallview.test=1 wallview.deadman=1" "$REPO"/tools/kexec-panel.sh $PANEL` (`S` replaced by A or B). Note `S`'s boot id before the kexec, and save the kexec'd boot's id if it answers. The gate passes only on a third boot id (different from both), a command line without `wallview.test=1` and `wallview.deadman=1`, the end of the boots ring reading golden's `unknown` line as above, the deadman boot's `ending=kexec`, then `ending=sudden` (`reason=watchdog_reset`) for the third boot, and `tries` 1 at first, then 0 once userspace is up. If the test boot still answers at 3 minutes, `reboot -f` and stop. Golden has no guard, so `wallview.deadman=1` on golden's command line would test nothing; these two resets cover both feeders the candidate's kernel runs under.
5. **Golden without test mode, in the row "boot copy names a good slot".** The counter is 0, and `status` says `retry=0` and `repair_counter=0`:
   ```sh
   OUT=$STORE/m6/boot SLOT=golden "$REPO"/tools/kexec-panel.sh $PANEL
   ```
   Golden decides `retry`: it sets the counter to 0, then sets the retry flag and increments the repair counter in the record, and reboots (`rebooting after the golden repair`). If it answers before that, read only (`dmesg | grep golden`). Then the loader starts `S` (the counter was below 3), whose `wallview-state userspace-up` clears both the retry flag and the repair counter. Before the kexec, note `record_sequence` in `status`, `S`'s boot id, and the highest-numbered directory under `/data/wallview/pstore`. A golden that reboots as requested leaves no pstore directory (`S06wallview-pstore` saves one only for an unclean ending), so golden's console is read live in `S`'s first boot after golden, before any reboot:
   ```sh
   panel 'cat /proc/sys/kernel/random/boot_id; ls /data/wallview/pstore | sort -n | tail -1; cat /sys/fs/pstore/console-ramoops-0' > "$STORE/m6/gate5-console.txt"
   ```
   The gate passes when all of these hold:
   - a. the console's `Kernel command line:` has `wallview.slot=golden` and no `wallview.test=1`;
   - b. it has `wallview-init: golden decision retry, action retry`;
   - c. it has `wallview-init: rebooting after the golden repair`;
   - d. its last timestamped line, ignoring `psci: CPU<n> killed` and `Bye!`, is `reboot: Restarting system`;
   - e. the highest pstore directory is unchanged;
   - f. this boot's ring line has `prev=` the boot that ran the kexec, `ending=clean`, or `ending=unknown` with `after the rescue system`, and `raw_cru` bits 5:0 are 0;
   - g. the sequence has risen (golden's write plus userspace-up's), and, read at `S`'s first answer if possible, `retry=1`, `repair_counter=1`, `tries=1`; at the end `booted=S`, `retry=0`, `repair_counter=0`, `tries=0`.

   It fails on `ending=sudden`, `forced` or `kernel_crash`, `raw_cru` bit 3 set, or a new pstore directory saved by this boot. If the console is not golden's (for example `S` restarted again before it was read), the gate is not proven: stop and report. The final values of g are the same as after a golden that hung and was reset, which is why the console decides. A hang here resets through the watchdog into the intact `S`. If no `S` answers within 15 minutes of the kexec, the agent cuts the power once with the plug ([README](README.md#approvals-power-and-the-screen)): the counter goes to at most 1 and `S` starts.

After the gates: release the lock and post `Done: OTA M6 gates` with the results. The write waits for `risk-reviewer`'s GO on its exact commands.

## The write

Only after Jakub's confirmation, from `S` (the state tool of `S`'s release, which has `write-golden`). The write is its own lock session: take the lock `<agent> · OTA M6 new golden write` and post in #7:

> Start: OTA M6 golden write: `wallview-state write-golden` of `<version>` (SHA-256 …) into `backup`, then manual mark-good off. Lock `<agent> · OTA M6 new golden write`. Way back: a torn write leaves `backup` without magic and `S` boots from `cache`; the same `write-golden` is run again after review; meanwhile no install, no reboot, no `set-primary`; after a power loss the lock is gone and is taken again with the same text before the re-run.

Every block below starts by computing `len`, `sum` and `backup` again, so none relies on an earlier shell:
```sh
cd "$STORE/m6" && len=$(bootlen candidate.img) && sum=$(bootsum candidate.img) && backup=$(check_part backup 335872 229376) && echo "len=$len backup=$backup"
[ "$(wc -c < candidate.img | tr -d ' ')" = "$len" ] && [ "$(cut -d' ' -f1 SHA256SUMS)" = "$sum" ] && echo candidate-ok
panel 'pidof wallview-state; wallview-state status' | grep -E '^(booted|primary|slot_[ab]_status|copy_pending|tries|golden_length|golden_sha256)=|^[0-9]'
panel 'cat > /tmp/golden-candidate.img' < candidate.img
[ "$(panel 'sha256sum /tmp/golden-candidate.img' | cut -d' ' -f1)" = "$sum" ] && echo upload-ok
panel "wallview-state --dry-run write-golden /tmp/golden-candidate.img $sum"; echo "exit $?"
```
Expected: the `len=` line, `candidate-ok`, no process id, `booted=S`, `primary=S`, S's status `good`, `copy_pending=0`, `tries=0`, the golden references of M0, `upload-ok`. The dry run prints exactly these lines and `exit 0`:
```
dry-run: write backup /dev/<backup> offset 0 length 512
dry-run: write backup /dev/<backup> offset 512 length <len - 512>
dry-run: write backup /dev/<backup> offset 0 length 512
dry-run: write metadata /dev/<metadata> offset <0 or 4096> length 512
dry-run: would write golden into backup, golden references: length <len>
```
Then the write:
```sh
cd "$STORE/m6" && sum=$(bootsum candidate.img) && echo "sum=$sum" && panel "wallview-state write-golden /tmp/golden-candidate.img $sum"; echo "exit $?"
```
It prints `golden written, golden references: length <len>` and `exit 0` within about a minute. Then the checks:
```sh
cd "$STORE/m6" && len=$(bootlen candidate.img) && sum=$(bootsum candidate.img) && backup=$(check_part backup 335872 229376) && echo "len=$len backup=$backup"
panel 'pidof wallview-state; wallview-state status' | grep -E '^(booted|primary|tries|golden_length|golden_sha256)=|^[0-9]'
echo "want golden_length=$len golden_sha256=$sum"
[ "$(panel "sync; echo 3 > /proc/sys/vm/drop_caches; head -c $len /dev/$backup | sha256sum" | cut -d' ' -f1)" = "$sum" ] && echo backup-ok
panel "wallview-state --dry-run write-golden /tmp/golden-candidate.img $sum"
panel 'rm /tmp/golden-candidate.img'
```
No process id; `golden_length` and `golden_sha256` equal `len` and `sum`; `tries=0`; `backup-ok`. The second dry run prints only `dry-run: backup already holds this image, nothing to write to it, golden references: length <len>`, with no `dry-run: write` line.

Stop conditions. Each stops M6 with the panel left as it is, with a report in #54 that has the output:
- **A check before the dry run fails, or the dry run plans other writes or does not exit 0.** Nothing was written. Run `rm /tmp/golden-candidate.img` and release the lock.
- **The write exits 1.** It refused before any write; `status` shows what changed since the dry run. Nothing was written.
- **Any other outcome** (exit 3, 137 or another code, the OOM killer, a local timeout, a dropped SSH session, a lost terminal, a power loss) is handled as exit 3:
  1. Do not reboot, install or run `set-primary`. After a power loss, wait for `S` to answer.
  2. Wait until `panel 'pidof wallview-state'` prints nothing. The tool blocks `SIGTERM`, `SIGINT`, `SIGHUP` and `SIGQUIT`, so it keeps writing after the SSH session dies.
  3. Run the check block above. `backup` is either without magic, which the loader skips, or holds the complete candidate. The boot copy of `S` and `tries` are untouched, so `S` keeps running and starts on a reboot. `set-primary` refuses until golden matches its references, so no update starts meanwhile.
  4. After `risk-reviewer` has seen the output, take the lock again if a power loss dropped it, then run the first block again (it uploads and checks the file the check block removed, and its dry run plans either the same four writes or only the `metadata` write after `dry-run: backup already holds this image, …`; both are expected here), then the same `write-golden` command. It writes only what is missing (`tools/test-state.sh` runs it after every cut point and every failed readback).
- **The second run fails too.** `S` stays the running slot and the panel may have no rescue image in `backup`. Stop, install nothing, and report to Jakub. Writing today's golden back is the unwritten procedure under "Way back".
- **The checks after the write fail although it exited 0.** Stop and report; do not reboot.

There is no loader-started test of the new golden after the write. `docs/ota.md` never sends the panel into golden by force, because a golden that hangs at a counter of 3 or more would be started again on every boot. The first loader start of the new golden is therefore the first real fallback. The proof is the gates above, which used the same kernel and initramfs as the 5 loader boots of `S`. Jakub accepted that residual risk on 2026-12-01 (`docs/ota.md`, "M6, the new golden").

Then, still under the lock: `panel 'wallview-state --dry-run manual-good off && wallview-state manual-good off'`; `status` says `manual_good=0`. No reboot is needed. Release the lock.

## `Done` in #7

> Done: OTA M6, the new golden (`<version>`, SHA-256 …) is in `backup`, references updated, manual mark-good off; the panel runs the full A/B design. Today's golden is on the Mac. Way back: writing today's golden back is an unwritten procedure (raw `dd`, then `--admin golden-adopt`) that needs its own `risk-reviewer` pass. Lock `<agent> · OTA M6 new golden write` released.
