# Capture the OS build inputs

Run on the isolated Linux builder with Python 3.11 or later, Git, zstd and bsdtar from libarchive-tools. Use a clean checkout with history, no local inputs and no restored targets. Build with `LC_ALL=C` so the shell applies kernel patches in filename order. Keep the Linux tar.xz verified by the boot workflow, the built Linux tree, the entire boot output including vendor.dtb, both clean Buildroot checkouts and both output trees. Save the current revision in `$BOOT/commit` and the resolved Linux .config as `$BOOT/kernel.config`.

Run the loader ABI tests, then collect each Buildroot record before any pruning. Use the root filesystem profile without radio firmware. Stop all writers until capture and verification finish. Choose a new destination outside the checkouts.

```sh
tools/collect-buildroot-sources.sh initramfs "$IBR" "$I"
tools/collect-buildroot-sources.sh rootfs "$RBR" "$R"
python3 tools/sources/archives.py --linux "$LINUX" --upstream "$LINUX_TAR" \
  --boot "$BOOT" --initramfs-br "$IBR" --initramfs "$I" \
  --rootfs-br "$RBR" --rootfs "$R" --dest "$NEW_DIRECTORY"
```

- `wallview.tar.zst` contains tracked OS sources, workflows, scripts, tests and the exact installed loader fixture. For an offline ABI test, use `loader/init` as the input to the sed command in test-loader-abi.sh in place of its Git lookup. The file comes from the revision in `loader/commit`.
- `linux.tar.zst` contains the pinned upstream tarball, ordered patches, dated revision history, resolved config and command line. Apply the patches in `patches/series` order, then reproduce the DTS, logo and Makefile edits in build-recovery.sh. Compare the resulting files with `applied/`. The collector compares the mainline DTB against the kernel output and ramdisk and repacks the image with the separate RSCE DTB for a byte comparison. See `boot.sha256`. These checks establish which bytes went into the image. They cannot establish the provenance of the resource or replace an ABI test. The vendor decompile is excluded. Keep these records private until the resource has a cleared preferred source, that input is included and an independent rebuild succeeds.
- Each `*-buildroot.tar.zst` has the upstream checkout, external tree, both revisions and resolved Buildroot and BusyBox configs. The rootfs archive adds the generated profile. Absolute symlinks are recorded in `buildroot-absolute-links.json` as paths relative to the upstream root and literal target strings. Review the map and restore these links only inside a disposable, isolated build environment. The pinned release uses one for the OpenRC skeleton.
- Each `*-legal-info.tar.zst` freezes a separate collector record, including the report, host and target manifests, licences, source packages and their patch series. Review the contents and supply remedies for warnings before approving their hashes in the [index](INDEX.md). Keep the original inputs for comparison. The archives may contain build paths and need review before distribution.

Run `python3 tools/sources/test_archives.py` with cpio installed for synthetic boot and filesystem checks.
