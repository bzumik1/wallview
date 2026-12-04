# M4: trial of slot A on the real boot path

The manual mark-good flag is set, `set-primary A` writes A's boot copy into `cache` 0–64 MiB from the legacy system, and the panel reboots: the loader starts slot A, the guard runs its trial on the real watchdog, and A becomes good only by `mark-good --manual` over SSH. A second reboot proves the good path. A's boot copy is then saved on the Mac.

- **Lock text:** `<agent> · OTA M4 trial slot A`
- **Writes on the panel:** `metadata` (the record: manual flag, A on trial, then good), `cache` 0–64 MiB (A's boot copy), the counter.
- **Review:** `risk-reviewer`; covered by Jakub's one confirmation; the agent cuts the power with the plug if needed ([README](README.md#approvals-power-and-the-screen)).
- **Way back:** a failed trial ends in today's golden by itself (two guard deadlines or two watchdog resets, about 22 minutes); from there [the legacy boot copy goes back](#way-back-from-todays-golden). A kernel that hangs before the `dw_wdt` probe needs the [breaker procedure](../ota.md#breaker-procedure). This is the first cold loader start of A's kernel: M3's kexec inherited a running watchdog, so `dw_wdt.start_at_boot=1` rests on M2's preparation check and CI's command-line check (`tools/test-loader-abi.sh`) until M5's `fail-hang`. A failed `set-primary` is [repaired from the legacy system](#if-set-primary-fails).

Why `wallview-state set-primary` and not `wallview-ab set-primary`: on the legacy system no slot is booted, so `wallview-ab` has nothing to restore after a failed write and only turns the state tool's exit status 3 into 1. Calling the tool directly keeps the status that the [common rules](README.md#common-rules) stop on.

## Preconditions

1. M3 passed. The panel runs the legacy system; the counter is 0; the record is as after M2 (`primary=B`, `slot_a_status=installing` with M2's expected values).
2. `backup` still has the golden reference of M0 (M2 precondition 4).
3. The breaker procedure's wait `W` is measured (M1 breaker session).
4. Jakub's one confirmation covers M4 ([README](README.md#approvals-power-and-the-screen)), and `risk-reviewer` has given GO.

## `Start` in #7

> Start: OTA M4, slot A's boot copy into `cache` 0–64 MiB, manual mark-good on, reboot into a trial of slot A on the real path. Lock `<agent> · OTA M4 trial slot A` (gone at each reboot, taken again at once; the guard's 10 minutes run regardless). Way back: a failed trial ends in today's golden, which gets the legacy boot copy back over SSH (A bad, B primary, counter 0); a hang before the watchdog probe needs two power cuts with the plug.

## Commands

1. Lock and the state before:
   ```sh
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M4 trial slot A"
   mkdir -p "$STORE/m4" && cd "$STORE/m4"
   panel 'wallview-state status' | tee status-before.txt
   ```
2. The manual flag, dry run first: `panel 'wallview-state --dry-run manual-good on' && panel 'wallview-state manual-good on'`; then `status` says `manual_good=1`.
3. `set-primary A`, dry run first:
   ```sh
   panel 'wallview-state --dry-run set-primary A'
   panel 'wallview-state set-primary A'; echo "exit $?"
   ```
   The dry run must print the verification of A against its expected values and of golden, and plan writes only to `metadata`, `cache` 0–64 MiB and the counter. The real run must exit 0; any other status: [If set-primary fails](#if-set-primary-fails).
4. Checks before the reboot:
   ```sh
   panel 'wallview-state status'
   dev=$(check_part cache 573440 786432)
   panel "dd if=/dev/$dev bs=1 skip=64 count=12 2>/dev/null"; echo
   ```
   - `primary=A`, `slot_a_status=trial`, `copy_pending=0`, `manual_good=1`, `tries=0`, `slot_b_status=good`;
   - `slot_a_boot_length` = `bootlen $STORE/m2/boot/recovery-wallview.img`, `slot_a_boot_sha256` = `bootsum $STORE/m2/boot/recovery-wallview.img` (the references are of the slot's image, before the command line is patched);
   - the boot copy's command line starts with `rauc.slot=A `.
5. Reboot into the trial, and note the time:
   ```sh
   cd - >/dev/null
   panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot
   panel '(sleep 1; sh /tmp/wallview-boot reboot --force m4-trial) </dev/null >/dev/null 2>&1 &'; date
   sleep 30; for i in $(seq 1 60); do panel true 2>/dev/null && break; sleep 5; done
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M4 trial slot A"
   ```
6. In slot A, at once (saved to `$STORE/m4/trial.txt`):
   ```sh
   panel 'cat /proc/cmdline; echo; cut -d" " -f1 /proc/uptime; dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*reboot at"; wallview-state is-trial && echo on-trial; wallview-state status; dmesg | grep -E "wallview-(guard|init)" | tail -20; grep " / " /proc/mounts; pidof wallview-agent; pidof wallview-browser cog' | tee "$STORE/m4/trial.txt"
   ```
   - `rauc.slot=A` and `wallview.slot=primary` on the command line, no `wallview.test=1`;
   - `wallview-init: guard mode: trial` and the guard's `slot A is on trial: reboot at 600 s ...` line, `on-trial`, `booted=A`, `tries=1`; an empty grep means "not proven", not "mode none";
   - the guard's line `feeding /dev/watchdog, timeout <n> s`;
   - the rootfs from `stback` as in M3; the agent and the browser run.
7. Decide on mark-good, between 60 s and 9:00 of uptime (the guard's deadline is 10:00). Mark good only when all of these hold:
   - the health service reports that its checks passed and that it waits for the manual mark-good (`docs/ota.md`, "Migration": "health passed, waiting for manual mark-good");
   - the agent has run for at least 60 s, the browser shows the dashboard (proved by the health service's result above, not by looking at the screen ([README](README.md#approvals-power-and-the-screen))), and Home Assistant shows the panel connected, its update entity with the installed version `$version` of M2;
   - Wi-Fi has an address and the gateway answers.

   Then:
   ```sh
   panel 'wallview-state mark-good --manual && kill -USR1 $(pidof wallview-guard) && echo marked'
   sleep 5; panel 'wallview-state status | grep -E "^(primary|slot_a_status|manual_good|tries)="; dmesg | grep wallview-guard | tail -3'
   ```
   The guard logs `slot A is marked good: plain feeder` (prefixed `SIGUSR1:`, or `re-read:` if its 30 s re-read came first), which is the proof of the mode now, `slot_a_status=good`, `manual_good=1`, `tries=0`. If any condition does not hold by 9:00, do not mark good: the trial fails by itself, and the [way back](#way-back-from-todays-golden) follows.
8. The good path: one more reboot as in command 5 (tag `m4-good`). In slot A again, `panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*plain feeder"'` shows `wallview-init: guard mode: feeder` and `slot A is good: plain feeder`; `slot_a_status=good`, and the counter, 1 at first, reads 0 once userspace is up (`wallview-state userspace-up` of the health service).
9. Save A's boot copy:
   ```sh
   len=$(panel 'wallview-state status' | sed -n 's/^slot_a_boot_length=//p')
   panel "head -c $len /dev/$(check_part cache 573440 786432)" > "$STORE/m4/slot-a-boot-copy.img"
   [ "$(bootlen "$STORE/m4/slot-a-boot-copy.img")" = "$len" ] && dd if="$STORE/m4/slot-a-boot-copy.img" bs=1 skip=64 count=12 2>/dev/null; echo
   shasum -a 256 "$STORE/m4/slot-a-boot-copy.img" | tee "$STORE/m4/SHA256SUMS"
   [ "$(cut -d' ' -f1 "$STORE/m4/SHA256SUMS")" = "$(panel "head -c $len /dev/$(check_part cache 573440 786432) | sha256sum" | cut -d' ' -f1)" ] && echo saved-copy-ok
   ```
   The command line starts with `rauc.slot=A `, and `saved-copy-ok`.

Then release the lock.

## If set-primary fails

- Exit 1 or 2: nothing was written. Stop and report.
- Exit 3 (a write started and failed): do not reboot. From the running legacy system, still under the lock:
  1. `write_boot_copy "$STORE/m2/legacy-boot.img"` prints `boot-copy-written`;
  2. `panel 'wallview-state --admin --dry-run clear && wallview-state --admin clear'`, then M2's command 5 again with M2's values (`read -r version len_a sha_a commit < "$STORE/m2/slot-a.txt"` first, and the `state` helper of the README), and `state manual-good on`;
  3. `panel 'wallview-state --admin tries 0'`; `status` is as in `status-before.txt` with `manual_good=1`.

  Report in #54 with the tool's output; M4 is not retried before that is understood.
- If the panel loses power or SSH in the middle: the boot copy is then either the legacy one, A's complete one (sector 0 is written last), or one without magic, which the loader skips for today's golden. All three are covered: the legacy system, a trial of A (continue at command 6), or the way back below.

## Way back from today's golden

Today's golden is reached when A fails twice: `panel 'cat /proc/cmdline'` shows `wallview.slot=golden`. Golden never resets the counter; the commands below set it to 0 last, after the boot copy is verified, so a failure in between leaves the panel in golden. Under the lock:
1. `golden_hold` prints `golden-hold` (stop otherwise).
2. `IMAGE=$STORE/m2/legacy-boot.img "$REPO"/tools/install-panel.sh $PANEL primary` (from golden it writes and reads back without rebooting).
3. Each command with a dry run first (`golden_hold` uploaded the state tool):
   ```sh
   [ "$(panel '/tmp/wallview-state status' | sed -n 's/^copy_pending=//p')" = 0 ] &&
   for c in "slot-set A status=bad reason=trial-failed" "slot-set B primary" "tries 0"; do
   	panel "/tmp/wallview-state --admin --dry-run $c && /tmp/wallview-state --admin $c" || break
   done
   panel '/tmp/wallview-state status'
   ```
   `primary=B`, `slot_b_status=good`, `slot_a_status=bad`, `slot_a_reason=trial-failed`, `copy_pending=0`, `tries=0`. If `copy_pending=1` (a `set-primary` torn by a power cut), `slot-set` does not clear it, so the loop does not run and the counter stays 3: stop before step 4 and report in #54; the panel stays in golden.
4. `panel 'sh /tmp/wallview-boot reboot --force m4-way-back'`. The legacy system starts; its counter goes from 1 to 0.

Save the failed boots' lines of `/data/wallview/log/boots` and the pstore records, and report in #54. M4 is repeated only with a fixed release: M2's slot A write and `expect` again.

If neither slot A nor golden answers within 25 minutes of the reboot, it is a hang before the watchdog probe: the agent runs the breaker procedure with the plug ([README](README.md#approvals-power-and-the-screen)), and the start after the second `on` is golden at the latest.

## `Done` in #7

> Done: OTA M4, slot A passed its trial on the real path (manual mark-good) and started good a second time; A is primary, manual mark-good stays on until M6; A's boot copy is saved on the Mac. Way back: from today's golden, the legacy boot copy (`install-panel.sh primary`), A bad, B primary, counter 0. Lock released.
