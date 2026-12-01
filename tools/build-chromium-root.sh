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
	--dpkgopt='path-include=/usr/lib/chromium/locales/en-US*.pak'
	--dpkgopt='path-include=/usr/lib/chromium/locales/cs*.pak'
)
cache_options=()
if [ -n "$CACHE" ]; then
	[[ "$CACHE" != *[[:space:]]* ]] || { echo "CACHE must not contain spaces" >&2; exit 1; }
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
	local file

	for file in passwd group; do
		sudo test -f "$ROOT/etc/$file" || { echo "missing /etc/$file in the tree" >&2; exit 1; }
	done
	echo "kiosk:x:$KIOSK_ID:$KIOSK_ID::/nonexistent:/usr/sbin/nologin" | sudo tee -a "$ROOT/etc/passwd" >/dev/null
	printf 'kiosk:x:%s:\nwayland:x:%s:kiosk\n' "$KIOSK_ID" "$WAYLAND_GID" | sudo tee -a "$ROOT/etc/group" >/dev/null
	if sudo test -f "$ROOT/etc/gshadow"; then
		printf 'kiosk:!::\nwayland:!::kiosk\n' | sudo tee -a "$ROOT/etc/gshadow" >/dev/null
	fi
	if sudo test -f "$ROOT/etc/shadow"; then
		echo "kiosk:!::::::" | sudo tee -a "$ROOT/etc/shadow" >/dev/null
		sudo awk -F: -v OFS=: -v days="$days" '{ $3 = days; print }' "$ROOT/etc/shadow" | sudo tee "$ROOT/etc/shadow.new" >/dev/null
		sudo chmod --reference="$ROOT/etc/shadow" "$ROOT/etc/shadow.new"
		sudo chown --reference="$ROOT/etc/shadow" "$ROOT/etc/shadow.new"
		sudo mv "$ROOT/etc/shadow.new" "$ROOT/etc/shadow"
	fi

	sudo mkdir -p "$ROOT/usr/share/wallview"
	sudo chroot "$ROOT" dpkg-query -W -f '${binary:Package} ${Version} ${source:Package} ${source:Version} ${Installed-Size}\n' |
		LC_ALL=C sort | sudo tee "$ROOT/usr/share/wallview/chromium-packages.txt" >/dev/null
	{
		awk '{ print $3 "=" $4 }' "$ROOT/usr/share/wallview/chromium-packages.txt"
		sudo chroot "$ROOT" dpkg-query -W -f '${Built-Using}, ${Static-Built-Using}\n' |
			tr ',' '\n' | sed -nE 's/^ *([^ ]+) \(= ([^)]+)\).*$/\1=\2/p'
	} | LC_ALL=C sort -u | sudo tee "$ROOT/usr/share/wallview/chromium-sources.txt" >/dev/null
	sudo chroot "$ROOT" dpkg-query -W -f '${Version}' chromium | sed 's/-[^-]*$//' |
		sudo tee "$ROOT/usr/share/wallview/chromium-version" >/dev/null
	echo "SNAPSHOT=$SNAPSHOT" | sudo tee "$ROOT/usr/share/wallview/chromium-snapshot" >/dev/null

	echo "packages that depend on systemd, udev or dbus:"
	sudo chroot "$ROOT" dpkg-query -W -f '${Package}: ${Pre-Depends}, ${Depends}\n' |
		grep -E '(^| |,)(systemd|libpam-systemd|udev|dbus|dbus-user-session|default-dbus-session-bus|dbus-session-bus|default-dbus-system-bus|dbus-system-bus)( |,|$)' | sed 's/^/  /' || true

	sudo find "$ROOT/dev" "$ROOT/run" "$ROOT/tmp" "$ROOT/var/tmp" "$ROOT/var/log" "$ROOT/var/cache" -mindepth 1 -delete
	sudo rm -rf "$ROOT/etc/apt" "$ROOT/var/lib/apt"
	sudo rm -f "$ROOT"/var/lib/dpkg/*-old "$ROOT"/etc/*- "$ROOT/etc/hostname" "$ROOT/etc/resolv.conf"
	sudo truncate -s 0 "$ROOT/etc/machine-id"
	sudo touch "$ROOT/etc/resolv.conf"
	sudo find "$ROOT" -newermt "@$SOURCE_DATE_EPOCH" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
}

echo "mmdebstrap $(mmdebstrap --version | awk '{print $2}'), $(tar --version | head -n 1), $(zstd --version), erofs-utils $(dpkg-query -W -f '${Version}' erofs-utils 2>/dev/null || echo unknown)"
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
if [ -n "$CACHE" ]; then
	sudo find "$CACHE" -mindepth 1 ! -name '*.deb' -exec rm -rf {} +
	sudo chown -R "$(id -u):$(id -g)" "$CACHE"
fi
normalize_root

sudo tar --sort=name --format=pax --numeric-owner --xattrs --xattrs-include='security.capability' \
	--pax-option='exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime' \
	--mtime="@$SOURCE_DATE_EPOCH" --clamp-mtime \
	-C "$ROOT" -cf "$OUT/$NAME.tar" .
sudo chown "$(id -u):$(id -g)" "$OUT/$NAME.tar"
tar_sha256=$(sha256sum "$OUT/$NAME.tar" | cut -d' ' -f1)
zstd -q -T1 -12 -f "$OUT/$NAME.tar" -o "$OUT/$NAME.tar.zst"
rm -f "$OUT/$NAME.erofs"
mkfs.erofs --tar=f -zlz4hc,9 -T"$SOURCE_DATE_EPOCH" -U "$EROFS_UUID" "$OUT/$NAME.erofs" "$OUT/$NAME.tar" >/dev/null
fsck.erofs "$OUT/$NAME.erofs" >/dev/null
rm -f "$OUT/$NAME.tar"
cp "$ROOT/usr/share/wallview/chromium-packages.txt" "$OUT/$NAME.packages.txt"
cp "$ROOT/usr/share/wallview/chromium-sources.txt" "$OUT/$NAME.sources.txt"
echo "$tar_sha256" > "$OUT/$NAME.tar.sha256"

echo "tar (uncompressed) sha256: $tar_sha256"
(cd "$OUT" && sha256sum "$NAME.tar.zst" "$NAME.erofs")
echo "chromium $(cat "$ROOT/usr/share/wallview/chromium-version"), tree $(sudo du -sm "$ROOT" | cut -f1) MiB, erofs $(($(stat -c %s "$OUT/$NAME.erofs") / 1048576)) MiB"
echo "largest packages (KiB installed):"
sort -k5 -n -r "$OUT/$NAME.packages.txt" | head -n 15 | awk '{print "  " $5 " " $1}'
