# M1, part 2: the breaker session

Jakub's single visit to the breaker serves three threads: the logging power-cut calibration ([#76](https://github.com/bzumik1/wallview/issues/76#issuecomment-7400573244)), the timing of the [breaker procedure](../ota.md#breaker-procedure) (OTA M1), and touch batch F. One agent runs the whole session under one lock and talks to Jakub in its own thread; Jakub says `off` and `on` there as he switches.

- **Lock text:** `<agent> · breaker session: OTA M1, logging #76, touch F`
- **Writes on the panel:** nothing by hand. The power cuts make the loader count starts, as on every start, and the logging service records them.
- **Way back:** none needed: the legacy system runs before and after, and nothing is installed. If more cuts than planned make the counter reach 3, the loader starts today's golden: that is the breaker procedure working. Golden never resets the counter, so a plain reboot would start golden again: upload `initramfs/wallview-boot` to `/tmp`, then `panel 'sh /tmp/wallview-boot reset && sh /tmp/wallview-boot reboot --force breaker-session'` returns to the legacy system.

## Preconditions

- M1 part 1 is done ([m1-persistent-access.md](m1-persistent-access.md)).
- #110 (restart counters created as 0) is installed, or the #76 check of HA "Power cuts" reads `unknown` and is noted as such.
- Touch batch F: the touch thread has linked its own reviewed procedure for batch F in #7 or here. Without that link, part B is skipped and the touch thread is told in #7; the session is not delayed for it.
- Jakub is at the breaker with a stopwatch and can see the panel's screen.

## `Start` in #7

> Start: breaker session (OTA M1 timing, logging #76, touch batch F), Jakub at the breaker. Lock `<agent> · breaker session: OTA M1, logging #76, touch F`. Nothing is installed; way back: none needed. If golden starts, reboot from it once it has reset the counter.

## Part A: logging calibration (#76)

1. Agent: `mkdir -p "$STORE/breaker"`, `"$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · breaker session: OTA M1, logging #76, touch F"`, then the read helper from the #76 comment (baseline), saved to `$STORE/breaker/a1.txt`. Also `panel 'wallview-state tries'` must be 0.
2. **Jakub:** breaker off, wait at least 30 s, breaker on. With the stopwatch from the moment of `on`: the time until the first image appears on the screen (`T_image`). He reports it.
3. Agent, once the panel answers: the lock again with the same text (the cut dropped it), then the read helper again (`a3.txt`), and the checks of #76: the boot record says `power_loss`, there is no console record, HA "Power cuts" = 1.
4. Optional, only if Jakub is still at the breaker for it: off for about 1 s, then on; the agent takes the lock again and runs the read helper again (`a4.txt`).

## Part B: touch batch F

Only with the touch thread's linked procedure. Its reads that need a cold start run here, on the boot that followed step A2 or A4, before part C. Its steps, its checks and its way back are in its own file; this session only provides the lock, Jakub at the panel and the cold start.

## Part C: breaker procedure timing (OTA M1)

The wait `W` must be long enough that the loader has written the counter, and well below the earliest reset (60 s of uptime of the slot's kernel; the legacy supervisor only after Wi-Fi has been valid for 60 s). The loader writes the counter before it loads the slot, within seconds of its own kernel's start, and the first image on the screen comes from that kernel at the earliest; 15 s after `T_image` is therefore past the counter write. `W` is 30 s if `T_image` + 15 s is at most 30 s; otherwise `W` = `T_image` + 15 s, if that is at most 50 s. Above 50 s, stop part C and report: the procedure then needs another design.

1. Agent: `panel 'wallview-state tries'` reads 0 (the supervisor has confirmed the last boot). Start this loop in the background and keep its PID; it prints one line for every new boot it reaches (boot id, counter, uptime):
   ```sh
   seen=$(panel 'cat /proc/sys/kernel/random/boot_id')
   while :; do
   	line=$(panel 'echo $(cat /proc/sys/kernel/random/boot_id) $(wallview-state tries) $(cut -d" " -f1 /proc/uptime)' 2>/dev/null) || { sleep 2; continue; }
   	[ "${line%% *}" != "$seen" ] && { echo "$line" | tee -a "$STORE/breaker/c-tries.txt"; seen=${line%% *}; }
   	sleep 2
   done
   ```
2. **Jakub:** breaker off for at least 10 s; on, and start the stopwatch; at `W`, off; wait at least 10 s; on.
3. Agent: once Jakub's second `on` is followed by a line of the loop, stop the loop by its PID. The last line's counter must be 2 (a line from the first start, if SSH came up before `W`, reads 1): the first start counted 1, the second 2, and nothing reset it in between. Then:
   - 2: the procedure works with `W`. Record `W` in `docs/ota.md`'s breaker procedure (a follow-up pull request) and in #54.
   - 1: the cut came before the first start's counter write. Wait for the counter to read 0 again, then repeat part C once with `W` + 15 s (at most 50 s).
   - 0 or 3 and more: stop and report; do not repeat.
4. Agent: take the lock again with the same text, wait until the counter reads 0 again (the supervisor's confirm), check that the legacy system runs normally (`panel 'grep " / erofs " /proc/mounts; pidof wallview-agent'`), release the lock.

The extra cuts of part C also count as power cuts for the logging service: tell the logging thread in the `Done` comment, so it does not read them as a fault.

## `Done` in #7

> Done: breaker session. Logging #76: A1/A3 read (results in #76). OTA M1: counter read 2 after one cycle with `W` = … s; the breaker procedure is now measured (#54). Touch F: done / skipped (no linked procedure). Part C added 2 power cuts to the logging counters. Panel on the legacy system, counter 0; way back: none needed. Lock released.
