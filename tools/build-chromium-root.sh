#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
CONFIG=$WALLVIEW/buildroot/board/wallview/chromium
OUT=${OUT:-$WALLVIEW/out/chromium}
ROOT=${ROOT:-$OUT/root}
CACHE=${CACHE:-}
SUITE=trixie
KIOSK_ID=1100
WAYLAND_GID=1101
EROFS_UUID=5d9c7a42-6f1e-4c3b-9a8d-2e7f0b1c4a65

. "$CONFIG/pin"
SOURCE_DATE_EPOCH=$(date -u -d "$(sed -E 's/^(....)(..)(..)T(..)(..)(..)Z$/\1-\2-\3T\4:\5:\6Z/' <<< "$SNAPSHOT")" +%s)
export SOURCE_DATE_EPOCH
NAME=chromium-root-$SNAPSHOT

mirror_options=(
	--aptopt='Acquire::Check-Valid-Until "false"'
	--aptopt='Acquire::Retries "5"'
	--aptopt='Acquire::http::Timeout "60"'
	--aptopt='APT::Install-Recommends "false"'
)
trim_options=(
	--dpkgopt='path-exclude=/usr/share/man/*'
	--dpkgopt='path-exclude=/usr/share/info/*'
	--dpkgopt='path-exclude=/usr/share/doc/*'
	--dpkgopt='path-include=/usr/share/doc/*/copyright'
	--dpkgopt='path-exclude=/usr/share/locale/*'
	--dpkgopt='path-include=/usr/share/locale/cs/*'
	--dpkgopt='path-include=/usr/share/locale/en*'
	--dpkgopt='path-exclude=/usr/lib/chromium/locales/*'
	--dpkgopt='path-include=/usr/lib/chromium/locales/en-US.pak'
	--dpkgopt='path-include=/usr/lib/chromium/locales/cs.pak'
)
cache_options=()
if [ -n "$CACHE" ]; then
	mkdir -p "$CACHE"
	cache_options=(
		--skip=download/empty
		--skip=essential/unlink
		--setup-hook='mkdir -p "$1"/var/cache/apt/archives/'
		--setup-hook="sync-in $CACHE /var/cache/apt/archives/"
		--customize-hook="sync-out /var/cache/apt/archives/ $CACHE"
	)
fi

normalize_root() {
	local days=$((SOURCE_DATE_EPOCH / 86400))

	echo "kiosk:x:$KIOSK_ID:$KIOSK_ID::/nonexistent:/usr/sbin/nologin" | sudo tee -a "$ROOT/etc/passwd" >/dev/null
	echo "kiosk:!:$days::::::" | sudo tee -a "$ROOT/etc/shadow" >/dev/null
	printf 'kiosk:x:%s:\nwayland:x:%s:kiosk\n' "$KIOSK_ID" "$WAYLAND_GID" | sudo tee -a "$ROOT/etc/group" >/dev/null
	printf 'kiosk:!::\nwayland:!::kiosk\n' | sudo tee -a "$ROOT/etc/gshadow" >/dev/null

	sudo mkdir -p "$ROOT/usr/share/wallview"
	sudo chroot "$ROOT" dpkg-query -W -f '${binary:Package} ${Version} ${source:Package} ${source:Version} ${Installed-Size}\n' |
		LC_ALL=C sort | sudo tee "$ROOT/usr/share/wallview/chromium-packages.txt" >/dev/null
	sudo chroot "$ROOT" dpkg-query -W -f '${Version}' chromium | sed 's/-[^-]*$//' |
		sudo tee "$ROOT/usr/share/wallview/chromium-version" >/dev/null
	echo "SNAPSHOT=$SNAPSHOT" | sudo tee "$ROOT/usr/share/wallview/chromium-snapshot" >/dev/null

	sudo find "$ROOT/dev" "$ROOT/run" "$ROOT/tmp" "$ROOT/var/tmp" "$ROOT/var/log" "$ROOT/var/cache" -mindepth 1 -delete
	sudo rm -f "$ROOT"/var/lib/dpkg/*-old "$ROOT/etc/hostname" "$ROOT/etc/resolv.conf"
	sudo truncate -s 0 "$ROOT/etc/machine-id"
	sudo touch "$ROOT/etc/resolv.conf"
	sudo find "$ROOT" -newermt "@$SOURCE_DATE_EPOCH" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
}

sudo rm -rf "$ROOT"
mkdir -p "$OUT"
sudo env SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" mmdebstrap \
	--mode=root --variant=essential --architectures=arm64 \
	--include="$(paste -sd, "$CONFIG/packages")" \
	--keyring="$CONFIG/keys" \
	"${mirror_options[@]}" "${trim_options[@]}" "${cache_options[@]}" \
	"$SUITE" "$ROOT" \
	"deb https://snapshot.debian.org/archive/debian/$SNAPSHOT/ $SUITE main" \
	"deb https://snapshot.debian.org/archive/debian-security/$SNAPSHOT/ $SUITE-security main"
normalize_root

sudo tar --sort=name --format=pax --numeric-owner --xattrs --xattrs-include='security.capability' \
	--pax-option='exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime' \
	--mtime="@$SOURCE_DATE_EPOCH" --clamp-mtime \
	-C "$ROOT" -cf - . | zstd -q -T1 -12 -o "$OUT/$NAME.tar.zst" -f
sudo rm -f "$OUT/$NAME.erofs"
sudo mkfs.erofs -zlz4hc,9 -T"$SOURCE_DATE_EPOCH" -U "$EROFS_UUID" "$OUT/$NAME.erofs" "$ROOT" >/dev/null
sudo chown "$(id -u):$(id -g)" "$OUT/$NAME.erofs"
cp "$ROOT/usr/share/wallview/chromium-packages.txt" "$OUT/$NAME.packages.txt"
(cd "$OUT" && sha256sum "$NAME.tar.zst" "$NAME.erofs" "$NAME.packages.txt" > "$NAME.sha256")

cat "$OUT/$NAME.sha256"
echo "chromium $(cat "$ROOT/usr/share/wallview/chromium-version"), tree $(sudo du -sm "$ROOT" | cut -f1) MiB, erofs $(($(stat -c %s "$OUT/$NAME.erofs") / 1048576)) MiB"
echo "largest packages (KiB installed):"
sort -k5 -n -r "$OUT/$NAME.packages.txt" | head -n 15 | awk '{print "  " $5 " " $1}'
