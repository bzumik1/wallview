#!/bin/bash
set -euo pipefail

LIST=$(realpath "${1:?usage: chromium-sources.sh <sources.txt> <work dir> [--print-uris]}")
WORK=${2:?usage: chromium-sources.sh <sources.txt> <work dir> [--print-uris]}
shift 2
extra=("$@")
CONFIG=$(cd "$(dirname "$0")/.." && pwd)/buildroot/board/wallview/chromium

. "$CONFIG/pin"
mkdir -p "$WORK/state/lists/partial" "$WORK/cache/archives/partial" "$WORK/files"
WORK=$(realpath "$WORK")
for archive in "debian trixie" "debian-security trixie-security"; do
	set -- $archive
	echo "deb-src https://snapshot.debian.org/archive/$1/$SNAPSHOT/ $2 main"
done > "$WORK/sources.list"
apt_options=(
	-o "Dir::Etc::SourceList=$WORK/sources.list" -o Dir::Etc::SourceParts=/dev/null
	-o "Dir::Etc::TrustedParts=$CONFIG/keys" -o Dir::Etc::Trusted=/dev/null
	-o "Dir::State=$WORK/state" -o "Dir::Cache=$WORK/cache" -o Dir::State::status=/dev/null
	-o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 -o Debug::NoLocking=1
)
apt-get "${apt_options[@]}" -qq update

missing=()
if ! xargs -a "$LIST" apt-get "${apt_options[@]}" -qq --only-source source --print-uris < /dev/null > /dev/null 2>&1; then
	while read -r entry; do
		apt-get "${apt_options[@]}" -qq --only-source source --print-uris "$entry" < /dev/null > /dev/null 2>&1 || missing+=("$entry")
	done < "$LIST"
fi
for entry in "${missing[@]}"; do
	source=${entry%%=*}
	version=${entry#*=}
	found=$(curl -fsSL --retry 5 "https://snapshot.debian.org/mr/package/$source/$version/srcfiles?fileinfo=1" |
		jq -r '.fileinfo | to_entries[] | .value[] | select(.name | endswith(".dsc")) | "\(.archive_name) \(.first_seen)"' | head -n 1)
	[ -n "$found" ] || { echo "no snapshot has $entry" >&2; exit 1; }
	set -- $found
	case "$1" in
	debian) suite=trixie ;;
	debian-security) suite=trixie-security ;;
	*) echo "$entry is only in archive $1" >&2; exit 1 ;;
	esac
	echo "deb-src https://snapshot.debian.org/archive/$1/$2/ $suite main" >> "$WORK/sources.list"
	echo "$entry: from snapshot $1 $2" >&2
done
[ ${#missing[@]} -eq 0 ] || apt-get "${apt_options[@]}" -qq update

cd "$WORK/files"
xargs -a "$LIST" apt-get "${apt_options[@]}" --only-source source --download-only "${extra[@]}" < /dev/null
