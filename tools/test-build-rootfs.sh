#!/bin/bash
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir -p tools buildroot/configs buildroot/package/wallview-radio-firmware br
cp "$repo/tools/build-rootfs.sh" tools/
cp "$repo/buildroot/configs/wallview_defconfig" buildroot/configs/
printf 'radio bytes' > firmware
sha256sum firmware | awk '{ print "sha256  " $1 "  example.gbl" }' > buildroot/package/wallview-radio-firmware/wallview-radio-firmware.hash

cat > br/Makefile <<'MAKE'
.SILENT:

all:
	mkdir -p $(O)/target $(O)/images $(O)/host/bin
	touch $(O)/images/rootfs.erofs
	cp fsck.erofs $(O)/host/bin/
	if [ "$(CASE)" = target ]; then mkdir -p $(O)/target/usr/share/wallview/radio; fi

wallview_defconfig:
	cp $(BR2_EXTERNAL)/configs/wallview_defconfig $(O)/.config

defconfig:
	cp $(BR2_DEFCONFIG) $(O)/.config
	if [ "$(CASE)" = enabled ]; then echo BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE=y > $(O)/.config; fi
MAKE

cat > br/fsck.erofs <<'SH'
#!/bin/sh
set -eu
[ -f "$2" ]
dir=${1#--extract=}
mkdir "$dir"
case "$CASE" in
stray) touch "$dir/other.GBL" ;;
renamed) cp firmware "$dir/renamed" ;;
corrupt) echo "unreadable image" >&2; exit 1 ;;
esac
SH
chmod +x br/fsck.erofs

refuse() {
	if CASE=$1 tools/build-rootfs.sh --without-radio-firmware br "$1" > log 2>&1; then
		echo "unexpected success for $1" >&2
		exit 1
	fi
	grep -qF "$2" log || { cat log >&2; exit 1; }
}

tools/build-rootfs.sh br default
cmp default/.config buildroot/configs/wallview_defconfig
CASE=clean tools/build-rootfs.sh --without-radio-firmware br clean
grep -qxF '# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set' clean/.config
grep -v WALLVIEW_RADIO_FIRMWARE default/.config > expected
grep -v WALLVIEW_RADIO_FIRMWARE clean/.config | cmp expected -
cmp "$repo/buildroot/configs/wallview_defconfig" buildroot/configs/wallview_defconfig

refuse default default
cmp default/.config buildroot/configs/wallview_defconfig
refuse enabled 'resolved configuration'
[ ! -e enabled/target ]
refuse target 'usr/share/wallview/radio'
refuse stray 'other.GBL'
refuse renamed 'renamed'
refuse corrupt 'unreadable image'
: > buildroot/package/wallview-radio-firmware/wallview-radio-firmware.hash
refuse unpinned 'missing radio hashes'
echo "rootfs profile tests passed"
