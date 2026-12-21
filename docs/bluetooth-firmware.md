# RTL8723DS Bluetooth firmware: findings

What we know about the Bluetooth firmware of the NSPanel Pro's RTL8723DS, written down so that Realtek, other users of the chip and later agents can check it. Issue #305, PR #417. How the image ships and loads the files is in [WallView OS](wallview-os.md#bluetooth-firmware); this page holds the evidence.

Marks: **[M]** measured on the development panel, **[S]** read from source code or a file, **[G]** a guess that nobody has tested. The raw results and the scripts of the measurements are in `out/bt-fw/` on the Mac of the project, which is not in git. Nothing here contains addresses of the panel's network.

## Files

Realtek published the UART firmware for the RTL8723D in linux-firmware (merge request !1455, signed off by Max Chou of Realtek, "Release Version 0xBAB8_07C7"; merged 2026-12-14 as commit `8731ca92`, merge commit `80ed7577` in `main`). The image ships these files from that commit, byte for byte:

| File | Size | SHA-256 | What it is |
|---|---|---|---|
| `rtl_bt/rtl8723ds_fw.bin` | 59756 | `455f2616f050a377c6410f5d1b2c83737819b4d2a667288913a1fd7a6102f2ed` | `Realtech` header, project id 9, `fw_version 0xbab807c7`, three patches for ROM v0 / v1 / v2 (4168 / 14460 / 40868 bytes) **[S]** |
| `rtl_bt/rtl8723ds_config.bin` | 29 | `d327455f8bea779c461aab361eaa73fced3e488a6379a01d080fc883e8810213` | config with the entries `0x000c` (UART) and `0x00d9` **[S]** |
| `LICENSES/LICENCE.rtlwifi-firmware.txt` | 2115 | `a61351665b4f264f6c631364f85b907d8f8f41f8b369533ef4021765f9f3b62e` | the licence of the Realtek files |

The commit the tests ran on, `85eca755`, was rebased to `8731ca92` before the merge, with the same content. `tools/fetch-bluetooth-firmware.sh` downloads the three files at `80ed7577` and rejects any other hash.

For comparison, the vendor pair that earlier images took from the panel's `vendor` partition **[S]**:

| | Realtek (!1455) | vendor (development panel) | linux-firmware `rtl8723d_fw.bin` (USB chip) |
|---|---|---|---|
| firmware size | 59756 | 53468 | 52080 |
| header `fw_version` | `0xbab807c7` | `0xaa897e1b` | `0x828a96f1` |
| patch lengths ROM v0 / v1 / v2 | 4168 / 14460 / 40868 | 4168 / 14460 / 34580 | 4168 / 14352 / 33256 |
| config size | 29 | 25 | none |

- The ROM v0 and v1 patches of Realtek's file are byte-identical to the vendor's. The ROM v2 patch, the one this chip uses (`chip_id 3`, ROM version 2), is new and 6 KB bigger. The last four bytes of it are replaced by btrtl with the header's `fw_version`, so the chip reports `0xbab807c7` **[S]**, **[M]**.
- The vendor firmware of the other panel (58812 bytes, `0xbfe6bb3e`) was not compared; that panel stays untouched.

## The config and its flow control bit

Format **[S]**: `le32` magic `0x8723ab55`, `le16` total length, then entries of `le16 offset`, `u8 len`, data. btrtl reads only the entry `0x000c` (UART): bytes 0 to 3 are the chip's baud rate code, and bit 2 of byte 12 asks for hardware flow control. The whole file is also sent to the chip behind the patch.

| config | size | entries | `0x000c` entry (16 bytes) |
|---|---|---|---|
| Realtek `rtl8723ds_config.bin` | 29 | `0x000c`, `0x00d9` (1 byte, `0f`) | `02809204 50c5ea19 e11bfdaf 5b01a40b` |
| vendor `rtl8723ds_config` | 25 | `0x000c` | `02809204 50c5ea19 e11bfdaf 5f01a40b` |

- The baud code `0x04928002` is the same in both; btrtl maps it to 1 500 000, and the panel's 24 MHz UART clock gives an exact divisor of 1 **[S]**.
- The two UART entries differ only in byte 12: `0x5b` in Realtek's file (bit 2 clear), `0x5f` in the vendor's (bit 2 set). The device tree of the panel has `uart-has-rtscts` on UART1, so the board wires RTS/CTS.
- `h5_btrtl_setup` takes the host's flow control from that bit (`serdev_device_set_flow_control`), so with Realtek's file the host UART runs without RTS/CTS **[S]**.
- Evidence **[M]**, 2026-12-15: the DesignWare UART's `MCR` register (`0xFF158010`) reads `0x2B` (AFE on) with the vendor pair, and with Realtek's patch with the vendor config and with Realtek's patch with its own config changed to `0x5f`. It reads `0x0B` with Realtek's config unmodified. With Realtek's unmodified config this was a probe only; the paired test of 2026-12-16 below measured it under load.
- The entry `0x00d9` is new. The kernel skips it; it goes to the chip, and its meaning is not documented. In 8 interleaved pairs, Realtek's patch with the vendor config (no `0x00d9`) and with Realtek's config edited to `0x5f` showed no significant difference **[M]**.
- **Realtek's answer.** We asked Realtek by email whether the bit is clear on purpose. Realtek answered on 2026-12-17:
  - Yes, on purpose. H5 already gives reliable transport through acknowledgements and retransmission, and some platforms do not enable RTS/CTS by default, which can stop initialisation.
  - Realtek verified the RTL8723DS on a Raspberry Pi 5 with flow control both on and off.
  - Enabling it is fine if RTS/CTS are cross-connected and the host and config settings match.
- What this means for WallView:
  - Shipping Realtek's config unmodified and setting the bit in memory only when the device tree has `uart-has-rtscts` meets that condition: host and config match, and the board has RTS/CTS.
  - Our paired test of 2026-12-16, `0x5b` against `0x5f`, showed no difference in bind failures (1 of 12 binds with `0x5b`, 1 of 11 with `0x5f`), median Wi-Fi throughput during scan + download (29.5 Mbit/s with both) or UART overruns (none) **[M]**. The UART interrupt rate was higher with `0x5f`.
  - So flow control off would also be acceptable.
  - Realtek neither asked for nor objected to a btrtl change, so the upstream status of patch `0012` in [upstream.md](upstream.md) stays as it is.

Our change: kernel patch `0012` sets the bit in btrtl's own copy of the config (the last `0x000c` entry, as btrtl's own parser reads it) when the UART node has `uart-has-rtscts`, and logs one line when it does, so the file stays as Realtek published it. It changes nothing when the entry is missing or shorter than 13 bytes. One caveat for a submission: `uart-has-rtscts` says only that the host UART has the lines, so on a board where the chip's RTS is not wired to the host's CTS and the config's bit is clear on purpose, the patch would turn on a flow control that stalls the download. For this board the wiring is known (the vendor config sets the bit). Test status on the panel: not yet tested (PR #417).

## Boot timing, and why the fix is in btrtl

**[M]** From a saved boot log of the development panel (2026-12-10, an image without the files): `Run /init as init process` at 2.0349 s, `hci0: RTL: loading rtl_bt/rtl8723ds_fw.bin` at 2.0634 s, and the mount of the root file system at about 3.06 s.

**[S]** `h5_open` sets `HCI_UART_INIT_PENDING`. `hci_register_dev` runs once the H5 link to the controller is up and queues `hci_power_on`, which calls `hdev->setup` (`h5_btrtl_setup`) with no user space involved. Its `request_firmware` waits for the initramfs to be unpacked (`wait_for_initramfs()`) and reads the initramfs copy of `/lib/firmware`.

So the config is read about 28 ms after `/init` starts, and a step in `init` cannot change it before. Changing the file in the build would be a modification of Realtek's file (see the licence below). A kernel patch changes only the copy in kernel memory, deterministically, before the UART settings are read and before the config goes to the chip.

## Vendor pair against Realtek's pair

### Method **[M]**

Development panel, one access point, RAM only (the two files in the tmpfs `/lib/firmware/rtl_bt/` replaced, `hci_uart_h5` unbound and bound again; no reboot, no install). Each measurement lasts 30 s:

- scan idle: `bluetoothctl --timeout 30 scan le`;
- scan + download: the same scan with a `wget` from an HTTP server on the Mac and 150 pings at 0.2 s intervals;
- download: `wget` and ping without an explicit scan;
- quiet: nothing.

Counters: Wi-Fi rate from `wlan0` `rx_bytes`, UART interrupts (IRQ 24, `/proc/interrupts` in session 2) and received bytes from `/proc/tty/driver/serial`, overruns, beacon loss, kernel log lines per window. Pairs were interleaved and the order swapped in every other pair; numbers are compared only within one session, because the Wi-Fi conditions differed between nights.

Variants: A = vendor patch and config; B = Realtek's patch with Realtek's config changed to `0x5f` (the file patch `0012` is meant to produce in memory); C = Realtek's patch with the vendor config.

### Session 1, 2026-12-14: Realtek's files unmodified (flow control off), against the vendor pair

Medians of 4 to 10 runs, not paired **[M]**.

| | vendor | Realtek |
|---|---|---|
| probe, `cfg_sz` to `fw version` | 0.56 to 0.58 s | 0.64 to 0.65 s |
| LE devices, scan idle | 26 | 28 |
| LE devices, scan + download | 24 | 27.5 |
| UART IRQ/s, scan + download | 15.5 | 21.5 |
| Wi-Fi Mbit/s, scan + download | 21.5 | 17.5 |
| `Opcode 0x200b failed: -16` per full phase | 14 | 0 |

One Realtek run of 8 lost 3 % of its pings (5 of 150, on a weak link at -63 dBm); none of the 16 vendor runs with ping did. Wi-Fi was slower that night than on 2026-12-11 (20 to 31 Mbit/s against 43).

### Session 2, 2026-12-15: variant B against A (16 interleaved pairs), and against C (8)

Medians **[M]**; "B better / worse" counts pairs.

| measurement | A (vendor) | B (Realtek, flow control on) | pairs B better / equal / worse |
|---|---|---|---|
| LE devices, scan idle | 28 | 33 | 15 / 1 / 0 |
| LE devices, scan + download | 23 | 28 | 15 / 0 / 0 |
| RSSI updates, scan idle | 166 | 270 | 16 / 0 / 0 |
| `Opcode 0x200b failed: -16`, total of all windows | 92 | 0 | |
| `start background scanning failed`, total | 60 | 0 | |
| first discovery after a bind failed | 14 of 16 | 0 of 16 | |
| Wi-Fi Mbit/s, scan + download | 37.4 | 36.8 | 3 / 0 / 12 (paired median -0.6, sign test p = 0.035) |
| Wi-Fi Mbit/s, download without scan | 39.6 | 37.1 | 1 / 0 / 15 |
| ping average RTT, scan + download, ms | 45.2 | 46.9 | 6 / 0 / 9 (p = 0.61, within the noise) |
| ping loss | 0 % | 0 % | equal in all pairs |
| probe time, s | 0.575 | 0.659 | worse in all |
| UART IRQ/s, scan + download | 18.0 | 27.9 | worse in 15 of 15 |
| UART RX bytes/s, quiet | 0 | 398 | worse in 16 of 16 |
| UART overruns, frame or parity errors, beacon loss | 0 | 0 | equal |
| `Out-of-order` lines in the paired windows | 0 | 1 | |

C against B (8 pairs): no difference reaches significance (Wi-Fi in scan + download 36.8 and 37.1 Mbit/s, p = 0.07; LE devices 28 and 30). So no effect of the entry `0x00d9` was seen in these 8 pairs, and C does not remove the differences between B and A.

### What is better, what is worse

Better with Realtek's pair **[M]**:
- the kernel's background (passive) LE scan starts again after an explicit discovery (0 failures of `0x200b` against 92 in the vendor windows); with the vendor pair that scan fails and the UART stays silent until the next explicit scan;
- the first discovery after a bind starts (the vendor's failed in 14 of 16 binds);
- more LE devices and RSSI updates in every scan measurement.

Worse **[M]**, no more than a description of the numbers:
- Wi-Fi during an explicit scan is 0.6 Mbit/s lower in the paired median (lower in 12 of 15 pairs) with flow control on, and was 4 Mbit/s lower in the first session without it. Without an explicit scan it is 2.6 Mbit/s lower (lower in 15 of 16 pairs);
- probe takes 0.66 s against 0.58 s;
- the UART load is 1.5 to 1.6 times higher while scanning, and between explicit scans the background scan runs (36 IRQ/s, 398 B/s) where the vendor's UART is silent. This follows from Realtek's patch delivering more advertisements and from the vendor's background scan failing, so part of the Wi-Fi difference without an explicit scan compares a working background scan with an idle radio **[G]**.

### Not explained

1. **Ping loss in the soak.** On B (2 h 7 min, 62 cycles, 248 windows, no rebind) 4 of the 124 windows with ping lost packets (24 %, 6 %, 3 % and 22 %), at -53 dBm and with no beacon loss. None of the 32 A, 32 B and 32 C/B windows with ping in the pairs lost any. There was no soak with the vendor pair, so whether the loss belongs to Realtek's patch, to flow control, or to the radio environment is not known **[M]**. No soak with the vendor pair has been run yet.
2. **`Out-of-order packet arrived (6 != 7)`.** `hci_h5` logs this when a reliable packet carries the previous sequence number; it drops the packet and acknowledges again, so the chip retransmitted and no data is lost **[S]**. All four lines seen with Realtek's patch read `(6 != 7)` (B: 2 in 3 h, C: 2 in 20 min); the vendor pair logged `(0 != 1)` and `(1 != 2)` in about 1.9 h before the test and 15 lines in 10 h before the first session. The counts are too small to rank the patches, and the reason for the repeated `(6 != 7)` is unknown **[M]**.
3. **Wi-Fi during scans.** The RTL8723DS shares its antenna between Wi-Fi and Bluetooth. Candidate causes, none of them tested **[G]**: more airtime spent receiving advertisements (1.6 to 1.7 times the UART RX bytes), a different coexistence arbitration in the chip, proxy traffic of the agent over the same Wi-Fi (`tx_bytes` was not recorded), and signal strength (the sampled signal in the first session was weaker for Realtek's runs, -61.5 against -55 dBm, and may itself depend on Bluetooth activity).
4. One Realtek run in the first session had 67 UART IRQ/s at only 290 RX bytes/s and a ping maximum of 0.76 s, with no error logged **[M]**; it was not reproduced.

### Limits

One panel, one access point, one night per session. LE devices are distinct addresses with an RSSI line in the scan, possibly not counted exactly the same in both sessions. Realtek's unmodified config was probed in the second session, not measured; the improvement of the Wi-Fi gap from 4 to 0.6 Mbit/s between the sessions cannot be credited to flow control alone, because the Wi-Fi conditions were better on the second night.

## Licence reasoning

WHENCE lists both files in the Realtek Bluetooth block as "Redistributable. See LICENCE.rtlwifi-firmware.txt". The licence allows "redistribution and use in binary form, without modification" when the copyright notice, the conditions and the disclaimer are reproduced with the distribution, and forbids reverse engineering. Hence:

- the image carries the licence as `/lib/firmware/LICENCE.rtlwifi-firmware.txt` (the same text covers `rtw88/rtw8723d_fw.bin`);
- the files are never edited by the build; the bit is changed only in the kernel's memory, which is use, not redistribution of a modified file (btrtl already rewrites the patch in memory the same way: it copies the header's `fw_version` over the last four bytes of the ROM v2 patch before sending it);
- the vendor pair from the panel's `vendor` partition was never redistributable, which is why earlier CI images had no working Bluetooth until a boot script copied it (#305, #306).

## Way back

Boot the other A/B slot: an older image takes the vendor pair from `/data/wallview/bluetooth/` again (`RTL: fw version 0xaa897e1b`) and has no patch `0012`. Nothing is written to the `vendor` partition or `/data` by this change.
