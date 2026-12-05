# M1, part 1: Wi-Fi and SSH from `/data`

CI images contain no Wi-Fi and no SSH keys: Wi-Fi comes from `/data/wallview/wpa_supplicant.conf` (`S40wallview-network` prefers it over `/etc/wpa_supplicant.conf`), and `/root/.ssh` is a link to `/data/wallview/ssh` (`post-build.sh`, for images built without `local/ssh`). Slot A in M3 is such an image. This part copies the legacy system's own Wi-Fi configuration and Jakub's key to `/data/wallview` and proves that both work from there. Part 2, the breaker timing, is the [breaker session](m1-breaker-session.md).

- **Lock text:** `<agent> · OTA M1 persistent access`
- **Writes on the panel:** `/data/wallview/wpa_supplicant.conf` and `/data/wallview/ssh/authorized_keys`, copies of files already on the panel. Nothing passes through the Mac or the agent's context.
- **Way back:** `panel 'rm -rf /data/wallview/ssh /data/wallview/wpa_supplicant.conf; sync'`. The legacy system then uses `/etc/wpa_supplicant.conf` and its own `/root/.ssh` again.
- **Automatic way back if Wi-Fi fails after the reboot:** the legacy health supervisor confirms a boot only once Wi-Fi is valid; without it, its deadman reboots after 600 s, the counter rises, and the third start is today's golden with its built-in Wi-Fi and SSH. Golden does not mount `/data` and never resets the counter, so from there, under the lock:
  ```sh
  panel "set -e; l=\$(losetup -f); losetup -o 335544320 \$l /dev/$(check_part cache 573440 786432); mkdir -p /mnt/data; mount -t ext4 \$l /mnt/data; rm -rf /mnt/data/wallview/ssh /mnt/data/wallview/wpa_supplicant.conf; sync; umount /mnt/data; losetup -d \$l; echo removed" &&
  panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot &&
  panel 'sh /tmp/wallview-boot reset && sh /tmp/wallview-boot reboot --force m1-way-back'
  ```
  `/data` is the ext4 at `cache` offset 320 MiB (`S05wallview-data`). The legacy system then starts with `/etc/wpa_supplicant.conf`.

## Preconditions

- M0 is done.
- The panel runs the legacy system with development files (`DEV_FILES=1`): `/etc/wpa_supplicant.conf` exists and `/root/.ssh` is a directory with `authorized_keys`.
  ```sh
  panel 'ls -ld /etc/wpa_supplicant.conf /root/.ssh /root/.ssh/authorized_keys /data/wallview/wpa_supplicant.conf /data/wallview/ssh 2>&1; grep -q " / erofs " /proc/mounts && echo legacy-erofs; grep -c rauc.slot= /proc/cmdline'
  ```
  Expected: the first three exist, the two in `/data/wallview` do not, `legacy-erofs`, and `0`. If one in `/data/wallview` exists already, stop and ask who made it.

## `Start` in #7

> Start: OTA M1 part 1, copy the panel's own Wi-Fi configuration and SSH key to `/data/wallview`, then one plain reboot. Lock `<agent> · OTA M1 persistent access`. Way back: delete `/data/wallview/ssh` and `/data/wallview/wpa_supplicant.conf`; if Wi-Fi fails after the reboot, the supervisor's deadman leads to today's golden, from which the same delete runs.

## Commands

1. Lock and copy, with a fresh file renamed into place:
   ```sh
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M1 persistent access"
   panel 'set -e; umask 077
   	mkdir -p /data/wallview/ssh; chmod 700 /data/wallview/ssh
   	cp /etc/wpa_supplicant.conf /data/wallview/wpa_supplicant.conf.new
   	cp /root/.ssh/authorized_keys /data/wallview/ssh/authorized_keys.new
   	chmod 600 /data/wallview/wpa_supplicant.conf.new /data/wallview/ssh/authorized_keys.new
   	sync
   	mv /data/wallview/wpa_supplicant.conf.new /data/wallview/wpa_supplicant.conf
   	mv /data/wallview/ssh/authorized_keys.new /data/wallview/ssh/authorized_keys
   	sync
   	cmp /etc/wpa_supplicant.conf /data/wallview/wpa_supplicant.conf
   	cmp /root/.ssh/authorized_keys /data/wallview/ssh/authorized_keys
   	echo copied'
   ```
2. Prove SSH from `/data` before any reboot, with a second Dropbear that reads only `/data/wallview/ssh` and is killed by its PID:
   ```sh
   panel 'dropbear -h 2>&1 | grep -q -- "-D[[:space:]]" && echo has-D'
   pid=$(panel 'dropbear -F -E -R -s -j -k -p 2222 -D /data/wallview/ssh </dev/null >/tmp/m1-dropbear.log 2>&1 & echo $!')
   ssh "${SSH_OPTIONS[@]}" -p 2222 -o PreferredAuthentications=publickey "root@$PANEL" 'echo ssh-from-data'
   panel "kill $pid"; panel 'cat /tmp/m1-dropbear.log | tail -5'
   ```
   If Dropbear has no `-D` (no `has-D`), skip this command: M3's kexec of slot A is then the proof, with the guard's 900 s reboot as its way back.
3. One plain reboot, through the same helper `install-panel.sh` uses:
   ```sh
   panel 'cat > /tmp/wallview-boot' < "$REPO"/initramfs/wallview-boot
   panel '(sleep 1; sh /tmp/wallview-boot reboot --force m1-persistent-access) </dev/null >/dev/null 2>&1 &'
   sleep 30; for i in $(seq 1 60); do panel true 2>/dev/null && break; sleep 5; done
   "$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M1 persistent access"
   ```
   If the panel does not answer after 6 minutes, wait for the supervisor's deadman (about 20 more minutes: two more starts of 10 minutes each) and look for today's golden; there, run the automatic way back's commands above.

## Checks

1. After the reboot: `panel 'grep "starting with" /data/wallview/network.log | tail -1'` names `/data/wallview/wpa_supplicant.conf`.
2. `ssh-from-data` was printed in command 2 (or command 2 was skipped for a missing `-D`, which is noted in the `Done` comment and in #54).
3. `panel 'wallview-state tries'` reads 0 once the supervisor has confirmed the boot (Wi-Fi valid for 60 s).

Then release the lock: `"$REPO"/tools/panel-lock.sh root@$PANEL release "<agent> · OTA M1 persistent access"`.

## `Done` in #7

> Done: OTA M1 part 1, Wi-Fi from `/data` proven by a reboot; SSH from `/data` proven by a second Dropbear on `/data/wallview/ssh` (or: left to M3). Way back: delete `/data/wallview/ssh` and `/data/wallview/wpa_supplicant.conf`. Lock released.
