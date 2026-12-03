#!/bin/bash
set -euo pipefail

usage() {
	echo "usage: publish-channel.sh [--check] <stable|beta|dev> <release tag> <bundle> <version> <min-version> [notes file]" >&2
	echo "The min-version is empty for the dev channel (null in dev.json) and required for stable and beta." >&2
	echo "--check runs every check and publishes nothing." >&2
	exit 2
}

check_only=0
if [ "${1:-}" = --check ]; then
	check_only=1
	shift
fi
[ $# -ge 5 ] && [ $# -le 6 ] || usage
channel=$1
tag=$2
bundle=$3
version=$4
min_version=$5
notes_file=${6:-}

repo=${GH_REPO:-bzumik1/wallview}
channels_tag=channels
notes_limit=4000
version_re='[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)(b[1-9][0-9]*|\.dev(0|[1-9][0-9]*))?'

fail() {
	echo "publish-channel: $*" >&2
	exit 1
}

case "$channel" in
stable | beta | dev) ;;
*) usage ;;
esac
[ -f "$bundle" ] || fail "no bundle $bundle"
printf '%s\n' "$version" | grep -Eqx "$version_re" || fail "invalid version '$version'"
if [ -n "$min_version" ]; then
	printf '%s\n' "$min_version" | grep -Eqx "$version_re" || fail "invalid min-version '$min_version'"
else
	[ "$channel" = dev ] || fail "the $channel channel needs a min-version"
fi

version_key() {
	local main kind=2 number=0 year month patch
	case $1 in
	*.dev*) main=${1%.dev*} kind=0 number=${1##*.dev} ;;
	*b*) main=${1%b*} kind=1 number=${1##*b} ;;
	*) main=$1 ;;
	esac
	IFS=. read -r year month patch <<< "$main"
	echo "$year $month $patch $kind $number"
}

newer_than() {
	local -a a b
	local i
	read -r -a a <<< "$(version_key "$1")"
	read -r -a b <<< "$(version_key "$2")"
	for i in 0 1 2 3 4; do
		[ "${a[i]}" -gt "${b[i]}" ] && return 0
		[ "${a[i]}" -lt "${b[i]}" ] && return 1
	done
	return 1
}

if [ -n "$notes_file" ]; then
	[ -f "$notes_file" ] || fail "no notes file $notes_file"
	[ "$(wc -c < "$notes_file" | tr -d ' ')" -le "$notes_limit" ] || fail "notes are longer than $notes_limit bytes"
	notes=$(cat "$notes_file")
elif [ "$channel" = dev ]; then
	notes="Development build $version"
else
	notes=""
fi

asset=$(basename "$bundle")
download_base=https://github.com/$repo/releases/download
sha256=$(shasum -a 256 "$bundle" | cut -d' ' -f1)
size=$(wc -c < "$bundle" | tr -d ' ')

release_exists() {
	local out
	out=$(gh release view "$1" --repo "$repo" --json tagName 2>&1) && return 0
	case $out in
	*"release not found"*) return 1 ;;
	esac
	fail "cannot query the release $1: $out"
}

work=$(mktemp -d "${TMPDIR:-/tmp}/publish-channel.XXXXXX")
trap 'rm -rf "$work"' EXIT

if release_exists "$channels_tag"; then
	assets=$(gh release view "$channels_tag" --repo "$repo" --json assets --jq '.assets[].name')
	if printf '%s\n' "$assets" | grep -qxF "$channel.json"; then
		gh release download "$channels_tag" --repo "$repo" --pattern "$channel.json" --dir "$work/current"
		current=$(jq -r '.version // empty' "$work/current/$channel.json")
		printf '%s\n' "$current" | grep -Eqx "$version_re" || fail "the current $channel.json has an invalid version '$current'"
		newer_than "$version" "$current" || fail "$version is not newer than $current in $channel.json"
	fi
fi

if [ "$check_only" = 1 ]; then
	echo "publish-channel: $version can go to the $channel channel"
	exit 0
fi

if ! release_exists "$tag"; then
	[ "$channel" = dev ] || fail "release $tag does not exist"
	gh release create "$tag" --repo "$repo" --prerelease --latest=false --title "WallView OS development builds" \
		--notes "Rolling prerelease that holds the newest development bundle."
fi

if ! release_exists "$channels_tag"; then
	gh release create "$channels_tag" --repo "$repo" --prerelease --latest=false --title "Update channels" \
		--notes "Rolling prerelease that holds the channel files stable.json, beta.json and dev.json."
fi

gh release upload "$tag" "$bundle" --repo "$repo" --clobber

jq -n \
	--arg channel "$channel" \
	--arg version "$version" \
	--arg min_version "$min_version" \
	--arg bundle "$download_base/$tag/$asset" \
	--argjson size "$size" \
	--arg sha256 "$sha256" \
	--arg title "WallView OS $version" \
	--arg release_url "https://github.com/$repo/releases/tag/$tag" \
	--arg notes "$notes" \
	--arg published "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
	'{format: 1, channel: $channel, version: $version, min_version: (if $min_version == "" then null else $min_version end), bundle: $bundle, size: $size, sha256: $sha256, title: $title, release_url: $release_url, notes: $notes, published: $published}' \
	> "$work/$channel.json"

gh release upload "$channels_tag" "$work/$channel.json" --repo "$repo" --clobber

if [ "$channel" = dev ]; then
	gh release view "$tag" --repo "$repo" --json assets --jq '.assets[].name' | while IFS= read -r name; do
		case "$name" in
		*.raucb)
			[ "$name" = "$asset" ] || gh release delete-asset "$tag" "$name" --repo "$repo" --yes
			;;
		esac
	done
fi
echo "published $channel $version"
