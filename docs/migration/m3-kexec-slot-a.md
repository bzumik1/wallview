# M3: kexec smoke test of slot A

Slot A's kernel and initramfs (the CI boot image artifact saved in M2) are started by kexec from the running legacy system, with `rauc.slot=A wallview.test=1`: the first run of the A/B path of `init`, of the guard on the real watchdog, and of the slot's rootfs from `stback`. Under `wallview.test=1` the state tool is a dry run, so nothing writes the counter, the record or the boot copy; `init` still writes its own log slots in `misc` (slot 1 at `switch-root`, slot 3 on a failed start). A second kexec adds `wallview.deadman=1` and must end in a watchdog reset.

- **Lock text:** `<agent> · OTA M3 kexec slot A`
- **Writes on the panel:** nothing persistent by hand (`kexec-panel.sh` uploads to `/tmp`). Every return to the legacy system goes through the loader and counts one start; the legacy supervisor resets the counter.
- **Review:** `risk-reviewer`; covered by Jakub's one confirmation ([README](README.md#approvals-power-and-the-screen)).
- **Way back:** automatic in every case, and the boot copy is never touched: a hang resets through the watchdog the legacy system started (the kexec'd kernel keeps pinging only until `watchdog.open_timeout`, 60 s); a system that runs but cannot be reached is rebooted by the guard at 900 s of uptime; a failed start reboots at once. The loader then starts the unchanged legacy boot copy, because the counter was 0 before each kexec.

## Preconditions

1. M2 is done; `panel 'wallview-state status'` matches its checks, and the freeze holds.
2. `$STORE/m2/boot` holds the artifact (`Image`, `initramfs.cpio.gz`, `px30-itead-nspanel-pro.dtb`, `recovery-wallview.img`, `SHA256SUMS`), and `(cd "$STORE/m2/boot" && shasum -a 256 -c SHA256SUMS)` passes.
3. The panel runs the legacy system and the counter is 0: `panel 'wallview-state tries; grep -c rauc.slot= /proc/cmdline'` prints `0` and `0`. Before **each** kexec below the counter must read 0 again: a return through the loader adds 1, and two returns without a reset in between would make the third start today's golden.

## `Start` in #7

> Start: OTA M3, two kexec tests of slot A from the legacy system (`wallview.test=1`, then `wallview.deadman=1`); nothing is written by hand, the counter and the record stay as they are. Lock `<agent> · OTA M3 kexec slot A` (gone after each kexec, taken again at once). Way back: automatic, the watchdog or the guard's 900 s test deadline returns to the unchanged legacy boot copy.

## Test 1: slot A with `wallview.test=1`

1. Lock, the state before, the kexec:
   ```sh
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M3 kexec slot A"
   mkdir -p "$STORE/m3" && cd "$STORE/m3"
   [ -d boot ] || cp -R "$STORE/m2/boot" boot
   (cd boot && shasum -a 256 -c SHA256SUMS)
   panel 'wallview-state status' > status-before.txt
   panel 'cat /proc/sys/kernel/random/boot_id' > boot-id-legacy.txt
   OUT=$STORE/m3/boot SLOT=primary EXTRA_CMDLINE="rauc.slot=A wallview.test=1" "$REPO"/tools/kexec-panel.sh $PANEL
   date +%s > kexec-time.txt
   sleep 30; for i in $(seq 1 60); do b=$(panel 'cat /proc/sys/kernel/random/boot_id' 2>/dev/null) && [ -n "$b" ] && [ "$b" != "$(cat boot-id-legacy.txt)" ] && break; sleep 5; done
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M3 kexec slot A"
   panel 'cat /proc/sys/kernel/random/boot_id' > boot-id-a.txt
   for i in $(seq 1 24); do panel 'test -e /run/wallview/boot-complete' && break; sleep 5; done
   ```
   `kexec-panel.sh` writes `running.dtb` and `kexec.dtb` into `$OUT`, so it runs on the copy in `$STORE/m3/boot`, never on M2's artifact directory. The checks wait for `/run/wallview/boot-complete` (at most 2 minutes), so that the agent and the browser have had their start. If the panel does not answer within 6 minutes, wait: the guard reboots at 900 s, or the watchdog has already reset it; the legacy system answers within about 20 minutes of the kexec. Then go to "If test 1 fails".
2. Checks, all on slot A, saved to `a-checks.txt`:
   ```sh
   panel 'cat /proc/cmdline; echo; cat /etc/os-release; grep " / " /proc/mounts; losetup -a; dmesg | grep "wallview-init: guard mode:"; dmesg | grep -E "wallview-(guard|init)" | tail -30; readlink /root/.ssh; grep "starting with" /data/wallview/network.log | tail -1; pidof wallview-agent; pidof wallview-browser cog; cut -d" " -f1 /proc/uptime; cat /run/wallview/browser.alive; dmesg | grep -cE "flip_done timed out|commit wait timed out"; rauc status; wallview-state status' | tee a-checks.txt
   ```
   - `/proc/cmdline` contains `rauc.slot=A` and `wallview.test=1`; `VERSION_ID` is M2's `$version`;
   - `/` is the EROFS on a loop device whose backing device is `stback` (the device `check_part stback 5883904 2097152` returns) at offset 67108864;
   - the kernel log has `wallview-init: guard mode: test`; the guard's kernel log has `feeding /dev/watchdog, timeout <n> s` and `wallview.test=1: reboot at 900 s of uptime unless SIGUSR2 arrives`; note `<n>`;
   - `wallview-init` lines show the A/B path and no failed start;
   - `/root/.ssh` is a link to `/data/wallview/ssh`, and this SSH session itself is the proof that Jakub's key works from `/data` (the CI image has no built-in key);
   - `network.log` names `/data/wallview/wpa_supplicant.conf`;
   - the agent and the browser run, and the browser's heartbeat in `/run/wallview/browser.alive` (`<boot seconds> <pid>`) names the running browser and is at most 30 s older than the uptime printed before it, and the count of display timeouts in the kernel log is 0; this proves a running browser on a working display, not the dashboard's pixels; nobody watches the screen ([README](README.md#approvals-power-and-the-screen));
   - `rauc status` answers (over D-Bus) and names A as the booted slot;
   - `wallview-state status` equals `status-before.txt` except `booted=A` (no record write, `tries=0`).
3. Leave it to the guard: do nothing until the guard reboots at 900 s of uptime. This proves the test deadline that every later kexec test relies on. Wait for the legacy system:
   ```sh
   for i in $(seq 1 120); do b=$(panel 'cat /proc/sys/kernel/random/boot_id' 2>/dev/null); [ -n "$b" ] && [ "$b" != "$(cat boot-id-a.txt)" ] && break; [ "$b" = "$(cat boot-id-a.txt)" ] && panel 'cut -d" " -f1 /proc/uptime'; sleep 10; done
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M3 kexec slot A"
   panel 'grep -c rauc.slot= /proc/cmdline; grep " / erofs " /proc/mounts; pidof watchdog; pidof wallview-agent; wallview-state tries'
   ```
   The wait ends only on a boot id other than slot A's. If slot A still answers at 1000 s of uptime, the test deadline failed: save `panel 'dmesg | grep wallview-guard | tail -10'` to `deadline-failed.txt`, then `panel 'reboot -f'` (the loader starts the legacy boot copy, the counter was 0), and M3 stops there with a report in #54.
   The legacy system runs (no `rauc.slot=`, the BusyBox `watchdog`), the agent runs (slot A's agent may have changed files in `/data/wallview`; the legacy agent must still start and connect to Home Assistant), and the counter is 1, then 0 once the supervisor has confirmed. `panel 'tail -3 /data/wallview/log/boots'` shows the slot A boot and how it ended, as the logging service classified it; save it to `boots-test1.txt`.

## Test 2: slot A with `wallview.deadman=1`

1. The counter reads 0. Then:
   ```sh
   panel 'cat /proc/sys/kernel/random/boot_id' > boot-id-legacy-2.txt
   OUT=$STORE/m3/boot SLOT=primary EXTRA_CMDLINE="rauc.slot=A wallview.test=1 wallview.deadman=1" "$REPO"/tools/kexec-panel.sh $PANEL
   ```
   `wallview.test=1` stays on, so the state tool remains a dry run.
2. If slot A answers before the reset (within about a minute): `panel 'dmesg | grep -E "wallview-init: guard mode:|wallview-guard: .*not opened"; cut -d" " -f1 /proc/uptime'` says `wallview-init: guard mode: deadman` and `wallview.deadman=1 is on the kernel command line: the watchdog is not opened`. The grep is anchored on `wallview-init: guard mode:` because `wallview-health: deadman started` is logged on every boot. An empty grep means "not proven", not "mode none". Do not wait for it.
3. Within about 3 minutes of the kexec, the legacy system answers with a boot id other than `boot-id-legacy-2.txt` and with no `rauc.slot=` on its command line. If slot A still answers 3 minutes after the kexec, the deadman did not reset: it runs without a guard and without a deadline, so `panel 'reboot -f'` at once (the loader starts the legacy boot copy), and M3 stops with a report in #54. Otherwise the legacy system answers, its counter reads 1, then 0. Take the lock again. Save `panel 'tail -3 /data/wallview/log/boots'` to `boots-test2.txt`: the slot A boot ends in a sudden reset, which `docs/logging.md` reads as most likely the hardware watchdog.

Then release the lock and post `Done`.

## If test 1 fails

Whatever failed, the panel returns to the legacy system by itself; the step stops there. Collect what survived, without the lock held for longer than that:
- `panel 'wallview-state tries; wallview-state status'` (the counter and record must be as before);
- the failed boot's line in `/data/wallview/log/boots` and its pstore records in `/data/wallview/pstore` (`docs/logging.md`); `init`'s own `failed-start` log in `misc` log slot 3 is overwritten by the legacy boot's 60 s log, so it is not relied on.

Report in #54. A fix to the image means a new bundle, so M2's slot A write is repeated with it (`expect` again) before M3 runs again.

If the panel answers in neither system within 25 minutes of a kexec, the counter has gone further than planned or a reset did not happen: if today's golden answers, set the counter to 0 from there and reboot (golden never resets it itself): `panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot; panel 'sh /tmp/wallview-boot reset && sh /tmp/wallview-boot reboot --force m3-way-back'`; if nothing answers, the agent cuts the power twice with the plug; the loader did not count the kexec'd start, so from a counter of 0 the start after the second `on` is the legacy boot copy at counter 2, and golden only if the counter was 1 or more ([breaker procedure](../ota.md#breaker-procedure), [README](README.md#approvals-power-and-the-screen)).

## `Done` in #7

> Done: OTA M3, slot A started by kexec: A/B path, guard on the watchdog (timeout … s), test deadline rebooted at 900 s, rootfs from `stback`, agent, browser, Wi-Fi and SSH from `/data`, `rauc status` over D-Bus; the deadman kexec ended in a watchdog reset. Counter and record unchanged; the legacy system runs. Way back: none needed. Lock released.
