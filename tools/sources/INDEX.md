# Check a Dev source directory

Use Python 3.11 or later and zstd on an isolated host. Keep a flat staging directory with one writer. Use a separate, reviewed JSON receipt and its SHA-256 from the approver. A digest computed from the current staging directory cannot establish what was approved. All receipt fields will be public. Include only reviewed distribution metadata.

```sh
python3 tools/sources/source_index.py create "$STAGE" "$RECEIPT" "$APPROVED_SHA256"
python3 tools/sources/source_index.py check "$STAGE" "$RECEIPT" "$APPROVED_SHA256"
python3 tools/sources/test_source_index.py
```

Create adds a canonical copy of the receipt as `SOURCE-INDEX.json` and writes `SHA256SUMS` over the index and all delivered files. Check compares both byte for byte and validates the whole directory again. Discard partial staging on failure.

## Receipt fields

- `identity` contains `version` (Dev version), `commit` (40 lowercase hex digits) and `profile` (`dev-without-radio-firmware`). Use the same identity in `BUILD-INFO.json` and each job. Include the run and attempt there for a CI build.
- `jobs` maps each name in `JOBS` in source_index.py to an object containing `identity` and `files`. Each files map uses basenames as keys. Include the required names and the signed `wallview-<version>.raucb` in the bundle job. List any additional parts explicitly.
- `objects` maps generated object names to metadata. Include at least the boot image, initramfs base tar, pre-Chromium rootfs, Chromium tree and completed slot under `boot`, `initramfs`, `rootfs`, `chromium` and `slot`. Retain intermediate binaries separately.
- Each file and object has `sha256`, `package`, `license`, `source` and `notices` (both refer to delivered filenames), and descriptions or paths for `patches`, `config` and `scripts`. State when none apply. Files also have `bytes` and a durable HTTPS `url`.
- `remedies` has one map per legal-info archive, keyed by its filename. For every distinct Buildroot `WARNING:` line in `legal-info/README`, use the entire line as the key. Give an `explanation` and the delivered `file` supplying the remedy. Use an empty map for a clean report. Archive the collector record contents at the tar root, including `wallview.commit` and `image.sha256`.

The fixture in test_source_index.py constructs a minimal receipt. Reviewers still need to reconcile package contents, nested source archives, warning remedies, actual jobs and intermediate digests, test the URLs and rebuild, and verify signatures and extracted images. This local check does not publish anything.

## Comparing collector records

The project archive must contain the single Git record `revision` produced by `git show -s --format='%H %cI' HEAD`. The Cargo archive must contain the same commit in `wallview.commit`. The validator compares the SHA-256 of every file in Cargo's `inputs/` with its project copy under `wallview/`. This includes both manifests and locks, the agent build script, radio pins, API schemas and voice notices. Check the original Git inventories separately.

The Linux archive must list exactly five files in `boot.sha256`, each once. Compare `Image` and `initramfs.cpio.gz` against the retained boot inputs during review. The compressed ramdisk includes files added after the Buildroot base tar was made. The validator checks `vendor.dtb`, `px30-itead-nspanel-pro.dtb` and `recovery-wallview.img` against the indexed objects.

## Build isolation and private paths

Record `builds` in the receipt and BUILD-INFO.json. Use keys `initramfs` and `rootfs`, each with the Buildroot `commit` pinned at build start, `restored` set to false, and absolute `output` and `downloads` paths. Use four separate empty directories under `/build` on an isolated builder. Verify the checkouts have stayed unchanged and inspect each entire output and download tree. Shared caches and previously built targets cannot supply this evidence. The validator checks the declarations, checkout records and common private path patterns in reports, configs and delivery metadata. It streams both legal-info manifests, checksum lists, generated absolute link maps and runtime linker maps. Check matches privately because target paths can also match. Review extra files, archive names and link targets, URLs, credentials and nested content separately. On failure rebuild under neutral paths so the captured hashes stay valid.

Run the validator from the reviewed checkout. Both radio filenames must have distinct SHA-256 pins matching the package recipe. The validator checks file names and hashes of individual tar members directly, including renamed payloads. The builder still has to examine nested archives, extracted images and the final signed slot separately.

## Boot source and verification plan

The Dev download is a slot update for existing installations. The current packer uses a shared image layout, so even the slot carries a second stage. The installed loader takes its mainline device tree from the ramdisk. Keep separate `ramdisk-dtb` and `rsce-dtb` objects with hashes, preferred source and notices. This index covers only the shared layout with the pinned resource. A future slot-only format with zero second-stage length needs explicit separation from recovery, refusal by every loader installer and its own end-to-end install and rollback tests.

- Use the unmodified Android [ITEAD NSPro_Kernel board source](https://github.com/itead/NSPro_Kernel/blob/7da873a2a40b54383cd5966dcee1d08fad90cb7d/arch/arm64/boot/dts/rockchip/px30-evb-ddr3-v10.dts), SHA-256 `d81ad78dcde71ecdefc3f480e2079ecc99ee06af6b2453e7262933bde5f800dd`. The boot job must supply `itead-rsce.tar.zst`. Set `rsce-dtb.source_commit` to `7da873a2a40b54383cd5966dcee1d08fad90cb7d` and `rsce-dtb.sha256` to `8ed6b1b15a281806569155cd85a4e192daa2741c20180aded255b743cfdfabe2` for the padded output. Verify all 21 preprocessor inputs against Git, including the four DTS files, the binding headers, the input-event-codes link and its target. Preserve the published sensor and regulator definitions. Include the dependency list and hashes, COPYING, notices, build script, exact tool versions, flags and dated changes. Review each header's terms, the proposed GPLv2 choice and the authority for additions. Preserve the Rockchip notices and document the mainline display driver's separate adaptation of the 31 panel commands and delays.
- Independently reproduce the 74,693-byte tree (SHA-256 `5c09af195de58ab9dfde5ca46e7752d047d8bfe3c56311ed4c156dd963aee293`) and the exact 74,770-byte result of `dtc -S 74770`. Check the FDT size and contents, the 81,920-byte RSCE with `rk-kernel.dtb` at block 13, the 2048-byte Android page layout, padding and image ID. Exercise direct and cached offsets, bootloader fixups on a copy, both BusyBox loader ABI checks, state, RAUC, OTA and rollback. Compare the signed payload with these same inputs.
- The index checks the resource declaration and digest. Source provenance review, offline reproduction and early boot qualification are independent. Slot and kexec tests bypass early device tree selection. Recovery needs separate evidence of early selection on an authorised, recoverable bench unit with a verified restore path. Leave installed recovery unchanged.
