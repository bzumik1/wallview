#!/bin/bash
set -euo pipefail
unset CDPATH

repo=$(cd "$(dirname "$0")/.." && pwd -P)
collect=$repo/tools/collect-buildroot-sources.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
git init -q br
cat > br/Makefile <<'MAKE'
legal-info:
	test -f "$(BR2_EXTERNAL)/configs/wallview_defconfig"
	touch $(O)/ran
	mkdir -p $(LEGAL_INFO_DIR)
	cp $(O)/.config $(LEGAL_INFO_DIR)/buildroot.config
	cd $(LEGAL_INFO_DIR) && sh $(CURDIR)/generate
MAKE
cat > br/generate <<'GENERATE'
set -eu
echo "WARNING: the Buildroot source code has not been saved" > README
for prefix in '' host-; do
	printf '"PACKAGE","VERSION"\n"pkg","1"\n' > "${prefix}manifest.csv"
	mkdir -p "${prefix}sources/pkg-1" "${prefix}licenses/pkg-1"
	echo archive > "${prefix}sources/pkg-1/pkg.tar.gz"
	echo license > "${prefix}licenses/pkg-1/COPYING"
done
case $fault in
	make) exit 1 ;;
	config) echo changed >> buildroot.config ;;
	host) rm -r host-sources ;;
	empty) : > licenses/pkg-1/COPYING ;;
	manifest) echo header > manifest.csv ;;
	symlink) ln -s README link ;;
	radio) echo firmware > sources/pkg-1/extra.GBL ;;
esac
find README buildroot.config manifest.csv host-manifest.csv sources licenses host-sources host-licenses -type f -exec sha256sum {} + | LC_ALL=C sort -k2 > legal-info.sha256
case $fault in
	corrupt) echo changed >> sources/pkg-1/pkg.tar.gz ;;
	extra) echo extra > unlisted ;;
esac
GENERATE
git -C br add Makefile generate
git -C br -c user.name=test -c user.email=test@example.invalid commit --no-gpg-sign -qm fixture

setup() {
	out=$work/$1
	mkdir -p "$out/images" "$out/build/busybox-1"
	echo CONFIG_SH=y > "$out/build/busybox-1/.config"
	echo '# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set' > "$out/.config"
	if [ "$2" = initramfs ]; then
		echo BR2_INIT_NONE=y >> "$out/.config"
		echo ramdisk > "$out/images/rootfs.tar"
	else
		echo BR2_TARGET_ROOTFS_EROFS=y >> "$out/.config"
		echo erofs > "$out/images/rootfs.erofs"
	fi
}

reject() {
	if fault=$1 "$collect" rootfs br "$out" > log 2>&1; then
		echo "unexpected success for $1" >&2
		exit 1
	fi
	[ ! -e "$out/rootfs-sources" ]
}

for kind in initramfs rootfs; do
	setup "$kind" "$kind"
	fault='' "$collect" "$kind" br "$out"
	record=$out/$kind-sources
	(cd "$record" && sha256sum -c SHA256SUMS)
	(cd "$record/legal-info" && sha256sum -c legal-info.sha256)
	(cd "$out/images" && sha256sum -c "$record/image.sha256")
	cmp "$record/busybox.config" "$out/build/busybox-1/.config"
	grep -q WARNING "$record/legal-info/README"
	[ "$(cat "$record/buildroot.commit")" = "$(git -C br rev-parse HEAD)" ]
	if fault='' "$collect" "$kind" br "$out" > log 2>&1; then exit 1; fi
	grep -q 'already exists' log
done

for problem in make config host empty manifest symlink radio corrupt extra; do
	setup "$problem" rootfs
	reject "$problem"
	[ -f "$out/ran" ]
	[ -z "$(find "$out" -name '.sources.*')" ]
done

setup enabled rootfs
echo BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE=y >> "$out/.config"
reject enabled
[ ! -f "$out/ran" ]
setup pruned rootfs
rm "$out/build/busybox-1/.config"
reject pruned
[ ! -f "$out/ran" ]
setup swapped initramfs
echo stale > "$out/images/rootfs.erofs"
reject swapped
[ ! -f "$out/ran" ]
echo "Buildroot source collection tests passed"
