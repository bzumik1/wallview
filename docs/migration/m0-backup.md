# M0: backup of the panel to the Mac

Read only. Saves `recovery`, `backup`, `cache`, `misc`, `stback`, `system`, `vendor` and `metadata` with SHA-256 to `$STORE/m0`, and the files of `/data` as a tar. It is the only full backup known to come from this unit (`docs/phase0-findings.md` does not say which unit its backup came from), and the way back of every later write. Variables and helpers: [README](README.md#variables-and-helpers).

- **Lock text:** `<agent> · OTA M0 backup`
- **Writes on the panel:** nothing.
- **Takes:** about 3.7 GB over Wi-Fi; plan for an hour. The lock is held so that no install or reboot happens in the middle of a copy.
- **Way back:** none needed. A failed or partial copy is deleted and read again.

## Preconditions

- At least 8 GB free on the Mac: `df -h ~/WallView/local`.
- `$STORE/m0` does not exist yet, or is moved aside first (an older M0 is never overwritten).

## `Start` in #7

> Start: OTA M0, read-only backup of all eight partitions and `/data` to the Mac. Lock `<agent> · OTA M0 backup`. Nothing is written on the panel; way back: none needed.

## Commands

```sh
"$REPO"/tools/panel-lock.sh root@$PANEL acquire "<agent> · OTA M0 backup"
mkdir -p "$STORE/m0" && cd "$STORE/m0"
for spec in misc:32768:8192 recovery:204800:131072 backup:335872:229376 cache:573440:786432 \
	system:1359872:3145728 metadata:4505600:32768 vendor:4538368:786432 stback:5883904:2097152; do
	IFS=: read -r name start size <<< "$spec"
	dev=$(check_part "$name" "$start" "$size") || break
	panel "dd if=/dev/$dev bs=1M 2>/dev/null" > "$name.img"
	local_sum=$(shasum -a 256 "$name.img" | cut -d' ' -f1)
	panel_sum=$(panel "sha256sum /dev/$dev" | cut -d' ' -f1)
	echo "$name $((size * 512)) $(wc -c < "$name.img" | tr -d ' ') $local_sum $panel_sum"
done | tee m0.log
panel 'tar -C /data -cf - .' > data.tar
panel 'cat /proc/cmdline; uname -a; cat /etc/os-release; sh /tmp/wallview-boot status 2>/dev/null; wallview-state tries 2>/dev/null' > panel-state.txt
```

If `check_part` refuses for any name, the loop stops: stop the step and report the partition table that `panel 'cat /proc/partitions'` shows.

## Checks

1. Every line of `m0.log` has the partition's size twice (the table size and the file size) and two equal hashes, except as below.
2. `cache` and `misc` change while the system runs (`/data` at `cache` 320–384 MiB, `init`'s log slots in `misc`). If their two hashes differ, read the stable part again and compare that instead:
   ```sh
   dev=$(check_part cache 573440 786432)
   [ "$(head -c 335544320 cache.img | shasum -a 256 | cut -d' ' -f1)" = "$(panel "head -c 335544320 /dev/$dev | sha256sum" | cut -d' ' -f1)" ] && echo cache 0-320 MiB ok
   dev=$(check_part misc 32768 8192)
   [ "$(head -c 1048576 misc.img | shasum -a 256 | cut -d' ' -f1)" = "$(panel "head -c 1048576 /dev/$dev | sha256sum" | cut -d' ' -f1)" ] && echo misc first MiB ok
   ```
   The first MiB of `misc` holds the BCB, the counter (sector 2046) and the loader's marker sector, which do not change while the system runs; the log slots (1 MiB each from 1 MiB on) may differ. `cache` 0–320 MiB (boot image and legacy rootfs) must match. Any other partition that differs is read again once; if it differs again, stop.
3. Golden's reference: `echo golden $(bootlen backup.img) $(bootsum backup.img) >> m0.log`. Both must succeed (magic `ANDROID!`, page size 2048). From here on this is the golden reference: M2 checks `backup` against it, and `golden-adopt` must derive the same values.
4. `tar -tf data.tar | grep -c .` is not 0, and `wallview/` is in it.
5. Write `SHA256SUMS` of everything saved: `shasum -a 256 *.img data.tar > SHA256SUMS`.

Then release the lock: `"$REPO"/tools/panel-lock.sh root@$PANEL release "<agent> · OTA M0 backup"`.

## `Done` in #7

> Done: OTA M0, eight partitions and `/data` saved on the Mac with SHA-256 (hashes in the OTA thread, not here). Panel unchanged; way back: none needed. Lock released.

Post the partition sizes and which hashes matched (not the hashes of `/data` or anything with credentials) in #54.
