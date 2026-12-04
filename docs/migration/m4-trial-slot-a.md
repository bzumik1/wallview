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

> Start: OTA M4, slot A's boot copy into `cache` 0–64 MiB, manual mark-good on, reboot into a trial of slot A on the real path. Lock `<agent> · OTA M4 trial slot A` (gone at each reboot, taken again at once; the guard's 10 minutes run regardless). Way back: a failed trial ends in today's golden, which gets the legacy boot copy back over SSH (A bad, B primary, counter 0); a hang before the watchdog probe needs two power cuts with the plug; a good A without SSH after the second reboot needs three in a row.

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
   The loop waits up to 25 minutes. Read the command line before anything else: `wallview.slot=golden` means the trial failed, and the [way back](#way-back-from-todays-golden) follows instead of command 6.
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
   The guard logs `slot A is marked good: plain feeder` (prefixed `SIGUSR1:`, or `re-read:` if its 30 s re-read came first), which is the proof of the mode now, `slot_a_status=good`, `manual_good=1`, `tries=0`. If any condition does not hold by 9:00, do not mark good: the trial fails by itself, and the [way back](#way-back-from-todays-golden) follows.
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
- If the panel loses power or SSH in the middle: the boot copy is then either the legacy one, A's complete one (sector 0 is written last), or one without magic, which the loader skips for today's golden. All three are covered: the legacy system, a trial of A (continue at command 6), or the way back below. In the legacy system the record may already read `primary=A`, `slot_a_status=trial`, `copy_pending=1`: stop and report; the record is restored as in step 2 of the exit 3 case above.

## Way back from today's golden

Today's golden is reached when A fails twice: `panel 'cat /proc/cmdline'` shows `wallview.slot=golden`. Golden never resets the counter; the commands below set it to 0 last, after the boot copy is verified, so a failure in between leaves the panel in golden. Under the lock:
1. `golden_hold` prints `golden-hold` (stop otherwise).
2. The image is the one M2 saved: `[ -s "$STORE/m2/legacy-boot.img" ] && [ "$(wc -c < "$STORE/m2/legacy-boot.img" | tr -d ' ')" = "$(bootlen "$STORE/m2/legacy-boot.img")" ] && grep -q "$(shasum -a 256 < "$STORE/m2/legacy-boot.img" | cut -d' ' -f1)  legacy-boot.img" "$STORE/m2/SHA256SUMS" && echo legacy-image-ok` (stop otherwise). Then `IMAGE=$STORE/m2/legacy-boot.img "$REPO"/tools/install-panel.sh $PANEL primary` (from golden it writes and reads back without rebooting).
3. Each command with a dry run first (`golden_hold` uploaded the state tool):
   ```sh
   [ "$(panel '/tmp/wallview-state status' | sed -n 's/^copy_pending=//p')" = 0 ] &&
   for c in "slot-set A status=bad reason=trial-failed" "slot-set B primary" "tries 0"; do
   	panel "/tmp/wallview-state --admin --dry-run $c && /tmp/wallview-state --admin $c" || break
   done
   panel '/tmp/wallview-state status'
   ```
   `primary=B`, `slot_b_status=good`, `slot_a_status=bad`, `slot_a_reason=trial-failed`, `copy_pending=0`, `tries=0`. If `copy_pending=1` (a `set-primary` torn by a power cut), `slot-set` does not clear it, so the loop does not run and the counter stays 3: stop before step 4 and report in #54; the panel stays in golden, with the legacy boot copy already written. The completion, for review in #54 before it runs: `/tmp/wallview-state --admin clear`, M2's command 5 with M2's values (as in step 2 of the exit 3 case above, with `/tmp/wallview-state`), `manual-good on`, then `tries 0`.
4. `panel 'sh /tmp/wallview-boot reboot --force m4-way-back'`. The legacy system starts; its counter goes from 1 to 0.

Save the failed boots' lines of `/data/wallview/log/boots` and the pstore records, and report in #54. M4 is repeated only with a fixed release: M2's slot A write and `expect` again.

If neither slot A nor golden answers within 25 minutes of the trial's reboot (command 5), it is a hang before the watchdog probe: the agent runs the breaker procedure with the plug ([README](README.md#approvals-power-and-the-screen)). While A is on trial the counter is at least 1, so the start after the second `on` is golden at the latest.

## A good A without SSH

After command 7, A is good: its guard never reboots, and the health service sets the counter to 0 about 60 s after userspace is up, with or without Wi-Fi. Two power cuts then end at counter 2, which is A again. So if A does not answer SSH within about 5 minutes of command 8's reboot, the agent cuts the power three times in a row, each start cut at 30 s after its `on` (off, at least 10 s, on, off at 30 s, at least 10 s, on, off at 30 s, at least 10 s, on). The third start is golden: wait for SSH and require `wallview.slot=golden` on the command line. If golden does not answer within 5 minutes of the third `on`, one more such cycle (off at 30 s, at least 10 s, on) at a time until it does. From golden, the [way back](#way-back-from-todays-golden) follows, and the report names this case.

## `Done` in #7

> Done: OTA M4, slot A passed its trial on the real path (manual mark-good) and started good a second time; A is primary, manual mark-good stays on until M6; A's boot copy is saved on the Mac. Way back: from today's golden, the legacy boot copy (`install-panel.sh primary`), A bad, B primary, counter 0; to reach golden from a good A without SSH, three power cuts in a row with the plug, each start cut at 30 s. Lock released.
