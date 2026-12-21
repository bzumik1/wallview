# Development environment

## Test station (macOS on Apple Silicon)

- Flashing and backups run directly on macOS:
  - `adb`: `brew install --cask android-platform-tools`
  - `rkdeveloptool`: build from [rockchip-linux/rkdeveloptool](https://github.com/rockchip-linux/rkdeveloptool) (`brew install libusb automake autoconf pkg-config`, then `autoreconf -i && ./configure && make CXXFLAGS=-Wno-error`), copy the binary to `~/.local/bin`
- Builds run in an arm64 Linux VM, so kernel and U-Boot are compiled natively for the panel's architecture.

## Build VM (Lima)

```
limactl create --name=wallview --vm-type=vz --cpus=6 --memory=12 --disk=60 \
  --mount-only ~/WallView:w --mount-type=virtiofs \
  --set '.images=[{"location":"https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-arm64.img","arch":"aarch64"}]' \
  template:ubuntu-24.04
limactl start wallview
```

The `.images` override is needed because the template's dated Ubuntu image redirects to the slow archive server.

Packages inside the VM:

```
sudo apt-get install build-essential git bc bison flex libssl-dev libelf-dev \
  libgnutls28-dev uuid-dev swig python3-dev python3-pyelftools python3-setuptools \
  device-tree-compiler cpio kmod rsync ccache u-boot-tools xz-utils zstd lz4 \
  busybox-static qemu-user-static wpasupplicant dropbear-bin kexec-tools alsa-utils
```

`kexec-tools` asks whether to load kexec at shutdown; answer no (`echo "kexec-tools kexec-tools/load_kexec boolean false" | sudo debconf-set-selections` before installing).

Wi-Fi firmware for the RTL8723DS, from linux-firmware tag 20251111 (the version CI pins; SHA-256 `9c64e079815a333a3f7b731be7cc0be65206ebc883891659dc8ff5ed36a5e2f5`):

```
mkdir -p ~/src/firmware/rtw88
curl -fsSL -o ~/src/firmware/rtw88/rtw8723d_fw.bin \
  'https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtw88/rtw8723d_fw.bin?h=20251111'
```

Sources (in `~/src` inside the VM):

| Source | Version |
|---|---|
| Linux stable | v6.18.63 |
| U-Boot | v2026.10 |
| TF-A | v2.15.0 |
| rkbin (sparse) | `bin/rk33/px30_*`, `RKBOOT/PX30MINIALL.ini`, `tools/boot_merger` |

## Test image through the vendor U-Boot

> [!WARNING]
> **Do not write this image to a stock panel.** The old single-boot experiment predates the two-stage loader. Writing `recovery` and starting the loader also changes `misc`. The code suggests a reboot before Wi-Fi or SSH starts without a prepared slot. This has not been tried on a stock unit ([#251](https://github.com/bzumik1/wallview/issues/251)). See [read-only backup and boot history](bring-up-guide.md).

`tools/build-recovery.sh` (run inside the VM) builds:

1. the kernel `Image` and `kernel/dts/px30-itead-nspanel-pro.dts`,
2. a busybox initramfs from `initramfs/init` (backlight blink, USB gadget with ACM serial + NCM network, logs saved to the unused part of `misc`, and with local Wi-Fi credentials also Wi-Fi, SSH and `kexec`),
3. an Android boot image v0 with the DTB in an `RSCE` resource at block 13, using `tools/mkbootimg.py`.

Kernel patches in `kernel/patches/` are applied to the kernel tree by the build script (skipped if already applied). Currently: the panel driver `panel-itead-nspanel-pro`, Hynitron CST226SE touch support, a `hynitron_cstxxx` fix (acknowledge a touch read even when its check byte is wrong, as the vendor driver does), a Bluetooth quirk for the RTL8723DS (`btrtl`: like the RTL8723CS it reports a second page of local extended features but rejects its commands; without the quirk `Read Synchronization Train Parameters` fails with `Opcode 0x0c77 failed: -56`, the controller never powers on and BlueZ sees no adapter), and `dw_wdt` starting the hardware watchdog at probe with `dw_wdt.start_at_boot=1` (`0009`, see the bring-up guide). `kernel/config/wallview.config` also builds in device mapper and dm-verity, which RAUC needs for its verity bundles (OTA design, #54).

Kernel configuration: `defconfig` plus the fragment `kernel/config/wallview.config`, merged by the build script. Notable: `RESET_GPIO=y` (needed by `mmc-pwrseq-simple` for the Wi-Fi reset), `RTW88_8723DS=y`, `CFG80211`/`MAC80211` built in, so no modules are needed in the initramfs. `ROCKCHIP_SARADC=y` lets Linux read the BOOT key (SARADC channel 2, `/sys/bus/iio/devices/*/in_voltage2_raw`) for the open boot chain work (#133); `KEYBOARD_ADC` is off, so `adc-keys` has no driver and the key sends no input events. `IPV6=y` with `IPV6_ROUTER_PREF`, `IPV6_ROUTE_INFO` and `IPV6_MROUTE` for the Thread border router (`defconfig` has IPv6 as a module, and the rootfs carries no modules); IPv6 stays disabled at boot by `/etc/sysctl.d/wallview-ipv6.conf` until Radio mode Thread runs ([radio modes](radio-modes.md#thread-border-router)).

**Never** boot a mainline DTB through the vendor U-Boot's own DTB selection (BCB `boot-recovery` in `misc`); the vendor U-Boot hangs on it. See the [incident report](incident-2026-11-11-recovery-boot.md).

## Local build inputs

[`tools/build-recovery.sh`](../tools/build-recovery.sh) reads these inputs from the checkout. Keep `local/` and the resulting image private. The derived Wi-Fi key in the image is enough to join the network.

| Input | Use |
|---|---|
| `local/wifi/ssid` | Wi-Fi network name |
| `local/wifi/psk` | Passphrase used to derive the network key |
| `local/ssh/authorized_keys` | Public keys for root SSH access. The script requires this file and both Wi-Fi files when `local/wifi/` exists. |
| `local/firmware/` | Everything here is copied into the initramfs, including subdirectories. Keep unrelated files out. |
| `WALLVIEW_EXTRA_CMDLINE` | Optional environment variable appended to the kernel command line. Never put secrets here. |

### Optional Bluetooth firmware from your own backup

WallView OS can [load the pair from the panel's vendor partition](wallview-os.md#bluetooth-firmware). To include it in a private local boot image, use only a verified [backup of that panel](bring-up-guide.md#step-1-full-backup) with the [surveyed partition table](phase0-findings.md#partition-table-gpt). This extraction reads an image file on the build host and needs `debugfs` from e2fsprogs.

Start in a new private directory with the backup and its checksum. Set `REPO` to the absolute path of your checkout. Stop on any error or unexpected size. Use a fresh destination so an old file cannot mask a failed extraction.

```sh
shasum -a 256 -c nspanel-emmc-full.img.sha256 &&
  dd if=nspanel-emmc-full.img of=vendor.img bs=512 skip=4538368 count=786432 &&
  test "$(wc -c < vendor.img)" -eq 402653184 &&
  debugfs -R 'dump /etc/firmware/rtl8723ds_fw rtl8723ds_fw.bin' vendor.img &&
  debugfs -R 'dump /etc/firmware/rtl8723ds_config rtl8723ds_config.bin' vendor.img &&
  wc -c rtl8723ds_fw.bin rtl8723ds_config.bin
```

Check both files against the [known sizes and SHA-256 values](wallview-os.md#bluetooth-firmware) with `shasum -a 256 rtl8723ds_fw.bin rtl8723ds_config.bin`. Only on a match, copy them into the checkout. Stop if the target directory already exists.

```sh
dest="${REPO:?set REPO first}/local/firmware/rtl_bt"
mkdir -p "$REPO/local/firmware" &&
  mkdir "$dest" &&
  cp rtl8723ds_fw.bin rtl8723ds_config.bin "$dest/"
```

## MaskROM loader

Built from rkbin with the official merger:

```
qemu-x86_64-static tools/boot_merger RKBOOT/PX30MINIALL.ini
```

Output `px30_loader_v2.12.135.bin` (DDR init v2.12, usbplug v1.42, miniloader v1.35). Binary blobs are not committed to this repository.
