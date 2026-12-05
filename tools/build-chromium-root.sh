#!/bin/bash
set -euo pipefail

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
CONFIG=$WALLVIEW/buildroot/board/wallview/chromium
OUT=${OUT:-$WALLVIEW/out/chromium}
TREE=${TREE:-$OUT/root}
CACHE=${CACHE:-}
SUITE=trixie
KIOSK_ID=1100
WAYLAND_GID=1101
EROFS_UUID=5d9c7a42-6f1e-4c3b-9a8d-2e7f0b1c4a65
EROFS_LIMIT_MIB=550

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
	--dpkgopt='path-exclude=/usr/share/fonts/opentype/inter/InterDisplay-*'
)
cache_options=()
mkdir -p "$OUT"
case "$(realpath -m "$TREE")" in
"$(realpath -m "$OUT")"/*) ;;
*) echo "TREE must be inside OUT" >&2; exit 1 ;;
esac
if [ -n "$CACHE" ]; then
	[[ "$CACHE" != *[[:space:]]* ]] || { echo "CACHE must not contain spaces" >&2; exit 1; }
	mkdir -p "$CACHE"
	foreign=$(find "$CACHE" -mindepth 1 -maxdepth 1 ! -name '*.deb' ! -name partial ! -name lock | head -n 1)
	[ -z "$foreign" ] || { echo "CACHE holds something other than .deb files: $foreign" >&2; exit 1; }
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
		sudo test -f "$TREE/etc/$file" || { echo "missing /etc/$file in the tree" >&2; exit 1; }
	done
	echo "kiosk:x:$KIOSK_ID:$KIOSK_ID::/nonexistent:/usr/sbin/nologin" | sudo tee -a "$TREE/etc/passwd" >/dev/null
	printf 'kiosk:x:%s:\nwayland:x:%s:kiosk\n' "$KIOSK_ID" "$WAYLAND_GID" | sudo tee -a "$TREE/etc/group" >/dev/null
	if sudo test -f "$TREE/etc/gshadow"; then
		printf 'kiosk:!::\nwayland:!::kiosk\n' | sudo tee -a "$TREE/etc/gshadow" >/dev/null
	fi
	if sudo test -f "$TREE/etc/shadow"; then
		echo "kiosk:!::::::" | sudo tee -a "$TREE/etc/shadow" >/dev/null
		sudo awk -F: -v OFS=: -v days="$days" '{ $3 = days; print }' "$TREE/etc/shadow" | sudo tee "$TREE/etc/shadow.new" >/dev/null
		sudo chmod --reference="$TREE/etc/shadow" "$TREE/etc/shadow.new"
		sudo chown --reference="$TREE/etc/shadow" "$TREE/etc/shadow.new"
		sudo mv "$TREE/etc/shadow.new" "$TREE/etc/shadow"
	fi

	sudo mkdir -p "$TREE/usr/share/wallview"
	sudo chroot "$TREE" dpkg-query -W -f '${binary:Package} ${Version} ${source:Package} ${source:Version} ${Installed-Size}\n' |
		LC_ALL=C sort | sudo tee "$TREE/usr/share/wallview/chromium-packages.txt" >/dev/null
	{
		awk '{ print $3 "=" $4 }' "$TREE/usr/share/wallview/chromium-packages.txt"
		sudo chroot "$TREE" dpkg-query -W -f '${Built-Using}, ${Static-Built-Using}\n' |
			tr ',' '\n' | sed -nE 's/^ *([^ ]+) \(= ([^)]+)\).*$/\1=\2/p'
	} | LC_ALL=C sort -u | sudo tee "$TREE/usr/share/wallview/chromium-sources.txt" >/dev/null
	sudo chroot "$TREE" dpkg-query -W -f '${Version}' chromium | sed 's/-[^-]*$//' |
		sudo tee "$TREE/usr/share/wallview/chromium-version" >/dev/null
	echo "SNAPSHOT=$SNAPSHOT" | sudo tee "$TREE/usr/share/wallview/chromium-snapshot" >/dev/null

	echo "packages that depend on systemd, udev or dbus:"
	sudo chroot "$TREE" dpkg-query -W -f '${Package}: ${Pre-Depends}, ${Depends}\n' |
		grep -E '(^| |,)(systemd|libpam-systemd|udev|dbus|dbus-user-session|default-dbus-session-bus|dbus-session-bus|default-dbus-system-bus|dbus-system-bus)( |,|$)' | sed 's/^/  /' || true

	sudo find "$TREE/dev" "$TREE/run" "$TREE/tmp" "$TREE/var/tmp" "$TREE/var/log" "$TREE/var/cache" -mindepth 1 -delete
	sudo rm -rf "$TREE/etc/apt" "$TREE/var/lib/apt"
	sudo rm -f "$TREE"/var/lib/dpkg/*-old "$TREE"/etc/*- "$TREE/etc/hostname" "$TREE/etc/resolv.conf"
	sudo truncate -s 0 "$TREE/etc/machine-id"
	sudo touch "$TREE/etc/resolv.conf"
	sudo find "$TREE" -newermt "@$SOURCE_DATE_EPOCH" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
}

echo "mmdebstrap $(mmdebstrap --version | awk '{print $2}'), $(tar --version | head -n 1), $(zstd --version), erofs-utils $(dpkg-query -W -f '${Version}' erofs-utils 2>/dev/null || echo unknown)"
sudo rm -rf "$TREE"
sudo env SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" mmdebstrap \
	--mode=root --variant=essential --architectures=arm64 \
	--include="$(paste -sd, "$CONFIG/packages")" \
	--keyring="$CONFIG/keys" \
	"${mirror_options[@]}" "${trim_options[@]}" "${cache_options[@]}" \
	"$SUITE" "$TREE" \
	"deb https://snapshot.debian.org/archive/debian/$SNAPSHOT/ $SUITE main" \
	"deb https://snapshot.debian.org/archive/debian-security/$SNAPSHOT/ $SUITE-security main"
if [ -n "$CACHE" ]; then
	sudo rm -rf "$CACHE/partial" "$CACHE/lock"
	sudo chown -R "$(id -u):$(id -g)" "$CACHE"
fi
normalize_root

sudo tar --sort=name --format=pax --numeric-owner --xattrs --xattrs-include='security.capability' \
	--pax-option='exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime' \
	--mtime="@$SOURCE_DATE_EPOCH" --clamp-mtime \
	-C "$TREE" -cf "$OUT/$NAME.tar" .
sudo chown "$(id -u):$(id -g)" "$OUT/$NAME.tar"
tar_sha256=$(sha256sum "$OUT/$NAME.tar" | cut -d' ' -f1)
zstd -q -T1 -12 -f "$OUT/$NAME.tar" -o "$OUT/$NAME.tar.zst"
rm -f "$OUT/$NAME.erofs"
mkfs.erofs --tar=f -zlz4hc,9 -T"$SOURCE_DATE_EPOCH" -U "$EROFS_UUID" "$OUT/$NAME.erofs" "$OUT/$NAME.tar" >/dev/null
fsck.erofs "$OUT/$NAME.erofs" >/dev/null
rm -f "$OUT/$NAME.tar"
cp "$TREE/usr/share/wallview/chromium-packages.txt" "$OUT/$NAME.packages.txt"
cp "$TREE/usr/share/wallview/chromium-sources.txt" "$OUT/$NAME.sources.txt"
echo "$tar_sha256" > "$OUT/$NAME.tar.sha256"

echo "tar (uncompressed) sha256: $tar_sha256"
(cd "$OUT" && sha256sum "$NAME.tar.zst" "$NAME.erofs")
echo "chromium $(cat "$TREE/usr/share/wallview/chromium-version"), tree $(sudo du -sm "$TREE" | cut -f1) MiB, erofs $(($(stat -c %s "$OUT/$NAME.erofs") / 1048576)) MiB"
echo "largest packages (KiB installed):"
sort -k5 -n -r "$OUT/$NAME.packages.txt" | head -n 15 | awk '{print "  " $5 " " $1}'
erofs_mib=$(($(stat -c %s "$OUT/$NAME.erofs") / 1048576))
[ "$erofs_mib" -le "$EROFS_LIMIT_MIB" ] || { echo "EROFS is $erofs_mib MiB, over the limit of $EROFS_LIMIT_MIB MiB" >&2; exit 1; }
