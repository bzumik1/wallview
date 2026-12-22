# M4: trial of slot A on the real boot path

**Historical procedure. Do not start.** Recovery from golden requires a separately reviewed replacement.

The manual mark-good flag is set, `set-primary A` writes A's boot copy into `cache` 0–64 MiB from the legacy system, and the panel reboots: the loader starts slot A, the guard runs its trial on the real watchdog, and A becomes good only by `mark-good --manual` over SSH. A second reboot proves the good path. A's boot copy is then saved on the Mac.

- **Lock text:** `<agent> · OTA M4 trial slot A`
- **Writes on the panel:** `metadata` (the record: manual flag, A on trial, then good), `cache` 0–64 MiB (A's boot copy), the counter.
- **Review:** `risk-reviewer`; covered by Jakub's one confirmation; the agent cuts the power with the plug if needed ([README](README.md#approvals-power-and-the-screen)).
- **Way back unavailable.** A failed trial can reach golden, where the legacy installer refuses the disk layout.

Why `wallview-state set-primary` and not `wallview-ab set-primary`: on the legacy system no slot is booted, so `wallview-ab` has nothing to restore after a failed write and only turns the state tool's exit status 3 into 1. Calling the tool directly keeps the status that the [common rules](README.md#common-rules) stop on.

## Preconditions

1. M3 passed. The panel runs the legacy system; the counter is 0; the record is as after M2 (`primary=B`, `slot_a_status=installing` with M2's expected values).
2. `backup` still has the golden reference of M0 (M2 precondition 4).
3. The breaker procedure's wait `W` is measured (M1 breaker session).
4. Jakub's one confirmation covers M4 ([README](README.md#approvals-power-and-the-screen)), and `risk-reviewer` has given GO.

## `Start` in #7

The original message promised a restore from golden. That procedure is unavailable.

## Commands

1. The last resort works before anything is written: Home Assistant answers, `switch.zasuvka` reads `on`, and a `switch.turn_on` on it succeeds. Stop otherwise. Then the lock and the state before:
   ```sh
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M4 trial slot A"
   mkdir -p "$STORE/m4" && cd "$STORE/m4"
   panel 'wallview-state status' | tee status-before.txt
   read -r version len_a sha_a commit < "$STORE/m2/slot-a.txt"; echo "$version"
   ```
   Note the panel's OS update entity in Home Assistant (`update.<device>_wallview_os`, its `installed_version` today is `$version`); command 7 reads it.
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
5. The last resort still works, checked as in command 1. Otherwise keep the lock and tell Jakub at once: A's boot copy and trial record are written, so any reboot now, of any cause, starts the trial of A without the plug. Then reboot into the trial, and note the time:
   ```sh
   cd - >/dev/null
   panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot
   panel '(sleep 1; sh /tmp/wallview-boot reboot --force m4-trial) </dev/null >/dev/null 2>&1 &'; date
   sleep 30; for i in $(seq 1 100); do panel true 2>/dev/null && break; sleep 15; done
   panel 'cat /proc/cmdline'
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M4 trial slot A"
   ```
   The loop waits up to 25 minutes. Read the command line before anything else: `wallview.slot=golden` means the trial failed, so [stop in golden](#way-back-from-todays-golden).
6. In slot A, at once (saved to `$STORE/m4/trial.txt`):
   ```sh
   panel 'cat /proc/cmdline; echo; cut -d" " -f1 /proc/uptime; grep -c dw_wdt.start_at_boot=1 /proc/cmdline; dmesg | grep "started at boot"; dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*reboot at"; wallview-state is-trial && echo on-trial; wallview-state status; dmesg | grep -E "wallview-(guard|init)" | tail -20; grep " / " /proc/mounts; pidof wallview-agent; pidof wallview-browser cog' | tee "$STORE/m4/trial.txt"
   ```
   - `rauc.slot=A` and `wallview.slot=primary` on the command line, no `wallview.test=1`;
   - `dw_wdt.start_at_boot=1` counted once on the command line, and the kernel's `started at boot` line of the watchdog patch. This is the first cold start of that patch; if either is missing, judge the trial as below all the same, but stop before M5 and report in #54;
   - `wallview-init: guard mode: trial` and the guard's `slot A is on trial: reboot at 600 s ...` line, `on-trial`, `booted=A`, `tries=1`; an empty grep means "not proven", not "mode none";
   - the guard's line `feeding /dev/watchdog, timeout <n> s`;
   - the rootfs from `stback` as in M3; the agent and the browser run.
7. Decide on mark-good, between 60 s and 9:00 of uptime (the guard's deadline is 10:00). The health checks can pass from about 2:30; read from about 3:00:
   ```sh
   panel 'cut -d" " -f1 /proc/uptime; dmesg | grep "wallview-health: trial:" | tail -3; netstat -tn | grep -c ":6053 .*ESTABLISHED"; ip -4 addr show wlan0 | grep -c inet; ping -c 2 -W 2 $(ip route | sed -n "s/^default via \([^ ]*\).*/\1/p") >/dev/null && echo gateway-ok'
   ```
   and in Home Assistant the OS update entity of command 1. Mark good only when all of these hold:
   - the health service logged `trial: health passed, waiting for manual mark-good` (`docs/ota.md`, "Migration"); this also proves the running browser with a fresh heartbeat ([README](README.md#approvals-power-and-the-screen)), not by looking at the screen;
   - the agent has run for at least 60 s, and Home Assistant is connected to it: the update entity is not `unavailable`, its `installed_version` is `$version`, and the panel shows at least one established connection on the agent's API port 6053. If Home Assistant itself does not answer, the connection on 6053 alone counts;
   - the last `wallview-health: trial:` line, read again immediately before `mark-good`, is the "health passed" one;
   - Wi-Fi has an address and the gateway answers (`gateway-ok`).

   Then:
   ```sh
   panel 'wallview-state mark-good --manual && kill -USR1 $(pidof wallview-guard) && echo marked'
   sleep 5; panel 'wallview-state status | grep -E "^(primary|slot_a_status|manual_good|tries)="; dmesg | grep wallview-guard | tail -3'
   ```
   The guard logs `slot A is marked good: plain feeder` (prefixed `SIGUSR1:`, or `re-read:` if its 30 s re-read came first), which is the proof of the mode now, `slot_a_status=good`, `manual_good=1`, `tries=0`. If any condition does not hold by 9:00, do not mark good: the trial fails by itself, so [stop in golden](#way-back-from-todays-golden).
8. The good path: one more reboot as in command 5 (tag `m4-good`). In slot A again, `panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*plain feeder"'` shows `wallview-init: guard mode: feeder` and `slot A is good: plain feeder`; `slot_a_status=good`, and the counter, 1 at first, reads 0 once userspace is up (`wallview-state userspace-up` of the health service).
   Here the wait loop is cut to about 5 minutes (20 tries). If slot A does not answer SSH within that, it is [a good A without a remote path](#a-good-a-without-ssh).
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
- If the panel loses power or SSH in the middle: the boot copy is then either the legacy one, A's complete one (sector 0 is written last), or one without magic, which the loader skips for today's golden. If golden starts, [stop there](#way-back-from-todays-golden). In the legacy system the record may already read `primary=A`, `slot_a_status=trial`, `copy_pending=1`: stop and report; the record is restored as in step 2 of the exit 3 case above.

## Way back from today's golden

**Stop here.** The [legacy layout check](../bring-up-guide.md#legacy-layout-check) refuses the saved image even from golden after M2. Leave golden running. Do not write `cache`, change or clear either state record, adjust the counter or reboot. Preserve the images and logs for independent review. USB loader repair cannot restore the boot copy.

## A good A without SSH

If golden starts, stop there. Leave the boot copy, both records and the counter untouched.

## `Done` in #7

The original message promised a restore from golden. That procedure is unavailable.
