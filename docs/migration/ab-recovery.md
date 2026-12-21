# Recovery after A/B migration

> [!WARNING]
> **Only for an NSPanel Pro 86 development panel already migrated to A/B and still using vendor U-Boot.** This does not apply to a stock panel, a legacy installation, the open boot chain or an unknown layout. Read [Safety first](../recovery.md#safety-first) and [identify the layout](../recovery.md#identify-the-layout). If a manual write or restore already failed, [stop here](../recovery.md#if-a-write-failed).

## Save the crash record

[Golden](../ota.md#golden) normally tries to repair the boot copy and reboot. Let it finish. Use these steps only if it stays in rescue with no repair in progress and you have root SSH access. Verify the panel on a trusted network. Golden generates a new host key each boot. On the panel, check `cat /proc/cmdline` for `wallview.slot=golden` and **no** `rauc.slot=`.

Golden has already overwritten the boot logs in `misc`. A [crash record](../wallview-os.md#crash-records) from the previous boot may still be in RAM. If `cat /proc/mounts` shows no pstore mount, run `mount -t pstore pstore /sys/fs/pstore` on the panel. Check `ls -l /sys/fs/pstore`. If present, copy the console **before another reboot**. Leave the original in place.

On the PC, in an empty private directory, set `PANEL` to the verified host. Keep the files private. A failed copy can leave a partial file.

```sh
umask 077
ssh "root@$PANEL" 'cat /sys/fs/pstore/console-ramoops-0' > console.txt &&
  test -s console.txt && echo 'Console copied'
```

## Read persistent logs from golden

On the panel, check `cat /proc/mounts` first. Stop if the data area is already mounted. Run `grep -l '^PARTNAME=cache$' /sys/class/block/*/uevent`. Expect exactly one file. Read it and set `dev` to its `DEVNAME` value without `/dev/`. In the same SSH session, check the geometry in 512-byte sectors and mount the last 64 MiB of `cache` [as golden does](../../initramfs/ab.sh).

```sh
test "$(cat "/sys/class/block/$dev/start")" = 573440 &&
  test "$(cat "/sys/class/block/$dev/size")" = 786432 &&
  mkdir /tmp/wv-data &&
  loop=$(losetup -f) &&
  losetup -r -o 335544320 "$loop" "/dev/$dev" &&
  if mount -t ext4 -o ro,noload,nodev,nosuid,noexec,errors=remount-ro "$loop" /tmp/wv-data
  then echo 'Mounted read-only'
  else losetup -d "$loop"
  fi
```

Continue only on `Mounted read-only`. Never retry writable or enable journal replay. The [logs](../wallview-os.md#logs) may be stale. Look under `/tmp/wv-data/wallview/` for `log/messages`, `log/messages.*.gz`, `health.log`, `log/boots` and `pstore/`. To copy a file, use the PC command above with its full remote path and a new local filename. Afterwards, in the same panel shell, run `umount /tmp/wv-data && losetup -d "$loop"`. Leave golden running and [ask for help](../recovery.md#asking-for-help).

## Rewrite a damaged WallView loader from USB Loader mode

> [!WARNING]
> **Migrated development panel with vendor U-Boot only.** A wrong or interrupted write can remove USB Loader access. The [26 November test](../test-log.md#2026-11-26--panel-2-autoboot-redesign-after-review-autoboot-enabled) established that panel 2 could boot after setting the boot control block (BCB) in Loader mode. The full sequence below has **not** been tested on hardware. It cannot repair the slots, the boot copy or Android.

### Check the panel and backups first

1. Confirm damage to the WallView loader in `recovery` and have the repair plan and way back independently reviewed before writing. A failed boot or a different hash alone cannot establish damage. If any read or write fails, a check is inconclusive or USB disconnects, **stop**. Keep the panel connected if safe. [Do not retry, reset or power-cycle](../recovery.md#if-a-write-failed).
2. Follow the [USB power, inventory and backup steps](../bring-up-guide.md#step-1-full-backup). Never connect mains or the mains base with the panel open. Keep stable USB power from the PC throughout. Check `rkdeveloptool ld` for exactly one device, this panel in `Loader` mode. Stop on MaskROM. Match `rkdeveloptool rfi` and `rkdeveloptool ppt` to the [surveyed layout](../phase0-findings.md#partition-table-gpt) and this panel's records. Verify the A/B layout, intact vendor `boot` and a separate, verified backup of the current eMMC.
3. You need this panel's [M0 backup](m0-backup.md) of its known-working WallView loader with the vendor device tree at block 13 of the `RSCE` resource. Never substitute stock `recovery`, an OTA image, a new build or another unit's files. Obtain the original SHA-256 of `recovery.img` from a trusted copy of the M0 manifest kept separately from the image. Stop if it is missing or its provenance is uncertain. On the PC set `M0_SHA256` to those 64 lowercase hex digits and `M0` to the absolute path of that backup. In a **new, empty, private directory**, use one terminal for all steps. Run one block at a time.

```sh
umask 077
readonly M0_SHA256
stage=checking
(cd "$M0" && shasum -a 256 -c SHA256SUMS) &&
  test "$(wc -c < "$M0/recovery.img")" -eq 67108864 &&
  rkdeveloptool rl 32768 64 bcb-before.img &&
  test "$(wc -c < bcb-before.img)" -eq 32768 &&
  rkdeveloptool rl 204800 131072 loader-before.img &&
  test "$(wc -c < loader-before.img)" -eq 67108864 &&
  shasum -a 256 "$M0/recovery.img" loader-before.img &&
  stage=read && echo 'Reads complete'
```

Require `Reads complete`, `recovery.img: OK` in the manifest check and a confirmed explanation for the difference between the two images. If identical, stop. Preserve both reads. On the PC, use Python 3 to check the loader against both the original digest and the saved manifest, save a private copy and prepare two 32 KiB files. The two command offsets are 0 and 16384.

```sh
test "$stage" = read && python3 - "$M0" "$M0_SHA256" <<'PY' &&
import hashlib
import sys
from pathlib import Path

backup = Path(sys.argv[1])
loader = (backup / 'recovery.img').read_bytes()
digest = hashlib.sha256(loader).hexdigest()
if digest != sys.argv[2]:
    sys.exit('Stop. Original M0 digest missing or different.')
entry = digest + '  recovery.img'
if len(loader) != 67108864 or entry not in (backup / 'SHA256SUMS').read_text().splitlines():
    sys.exit('Stop. Loader size or checksum mismatch.')
if loader == Path('loader-before.img').read_bytes():
    sys.exit('Stop. The loader already matches.')
with open('loader.img', 'xb') as f:
    f.write(loader)
half = b'boot-recovery'.ljust(16384, bytes(1))
with open('clear.img', 'xb') as f:
    f.write(bytes(32768))
with open('enable.img', 'xb') as f:
    f.write(half * 2)
PY
  stage=prepared && echo 'Files ready'
```

### Write and verify each stage

**Only after all checks above pass.** Require the indicated confirmation before each next step. Any error or missing confirmation means [stop immediately](../recovery.md#if-a-write-failed). Stay in the same Loader session.

Only after `Files ready`, check the current BCB against the expected `boot-recovery` commands and padding. Clear only the first 64 sectors of `misc`. This selects the device tree in vendor `boot` if power is lost during the loader rewrite. [U-Boot reads the selected device tree before checking BOOT](../phase0-findings.md#vendor-u-boot-behaviour).

```sh
test "$stage" = prepared &&
  test "$(wc -c < clear.img)" -eq 32768 &&
  cmp enable.img bcb-before.img &&
  rkdeveloptool wl 32768 clear.img &&
  rkdeveloptool rl 32768 64 cleared.img &&
  cmp clear.img cleared.img &&
  stage=clear && echo 'BCB clear'
```

Only after `BCB clear`, verify the private copy, restore the full 64 MiB `recovery` partition and verify the device readback against the same original digest. On failure leave the BCB clear, stay connected in Loader mode and stop. Never write back the suspected damaged loader.

```sh
verify_loader() {
  test "$(wc -c < "$1")" -eq 67108864 &&
    printf '%s  %s\n' "${M0_SHA256:?Missing original digest}" "$1" | shasum -a 256 -c -
}
test "$stage" = clear &&
  verify_loader loader.img &&
  rkdeveloptool wl 204800 loader.img &&
  rkdeveloptool rl 204800 131072 restored.img &&
  verify_loader restored.img &&
  stage=restored && echo 'Loader verified'
```

Only after `Loader verified`, re-enable autoboot and verify both BCB copies.

```sh
test "$stage" = restored &&
  verify_loader restored.img &&
  cmp enable.img bcb-before.img &&
  rkdeveloptool wl 32768 enable.img &&
  rkdeveloptool rl 32768 64 enabled.img &&
  cmp enable.img enabled.img &&
  stage=enabled && echo 'BCB verified'
```

Only after `BCB verified` and with no errors, run `test "$stage" = enabled && rkdeveloptool rd` to reset the panel. If it does not boot, [ask for help](../recovery.md#asking-for-help) without repeating the writes.
