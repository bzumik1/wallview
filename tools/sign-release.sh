#!/bin/bash
set -euo pipefail

usage() {
	echo "usage: sign-release.sh [--dry-run] <tag> <bundle sha256> [notes file]" >&2
	echo "The bundle SHA-256 is that of the CI bundle tested on the development panel." >&2
	exit 2
}

dry_run=0
args=()
for arg in "$@"; do
	case $arg in
	--dry-run) dry_run=1 ;;
	*) args+=("$arg") ;;
	esac
done
[ ${#args[@]} -ge 2 ] && [ ${#args[@]} -le 3 ] || usage
tag=${args[0]}
expected_sha=${args[1]}
notes=${args[2]:-}

here=$(cd "$(dirname "$0")/.." && pwd)
GH_REPO=${GH_REPO:-bzumik1/wallview}
OPENSSL=${OPENSSL:-$(command -v openssl || true)}
KEYS=${KEYS:-$here/local/keys}
RELEASE_KEY=${RELEASE_KEY:-release-signing}
LIMA_INSTANCE=${LIMA_INSTANCE:-wallview}
VM_RAUC=${VM_RAUC:-/var/tmp/wallview-rauc-host/host/bin/rauc}
RELEASES=${RELEASES:-$here/out/release}
BUNDLE_WORKFLOW=bundle.yml
BUNDLE_JOB=bundle
ARTIFACT=wallview-bundle
KEYS_IN_TREE=buildroot/board/wallview/keys
COMPATIBLE=wallview-nspanel-pro-86
NOTES_LIMIT=4000
export OPENSSL PASS_FILE

die() {
	echo "sign-release: $*" >&2
	exit 1
}

sha256_of() {
	shasum -a 256 "$1" | cut -d' ' -f1
}

manifest_value() {
	awk -v group="$2" -v key="$3" '
		/^[[:space:]]*\[/ { current = $0; gsub(/[[:space:]]/, "", current); next }
		current == "[" group "]" && match($0, "^[[:space:]]*" key "[[:space:]]*=") {
			value = substr($0, RLENGTH + 1)
			gsub(/^[[:space:]]+|[[:space:]]+$/, "", value)
			print value
		}' "$1"
}

first_line() {
	printf '%s\n' "${1%%$'\n'*}"
}

version=${tag#v}
[ "$tag" != "$version" ] || die "the tag '$tag' does not start with v"
printf '%s\n' "$version" | grep -Eq '^[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)(b[1-9][0-9]*)?$' || die "'$version' is not a release version"
printf '%s\n' "$expected_sha" | grep -Eqx '[0-9a-f]{64}' || die "'$expected_sha' is not a SHA-256 in lower-case hex"

"${OPENSSL:-openssl}" version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.' || die "OpenSSL 3 or newer is required (not LibreSSL): set OPENSSL"
cert=$KEYS/$RELEASE_KEY.crt
key=$KEYS/$RELEASE_KEY.key
[ -f "$cert" ] && [ -f "$key" ] || die "$cert and $key are required"
[ -z "${PASS_FILE:-}" ] || [ -f "$PASS_FILE" ] || die "PASS_FILE $PASS_FILE is not a file"
if [ "$dry_run" = 0 ]; then
	names=$("$OPENSSL" x509 -in "$cert" -noout -subject -issuer) || die "cannot read $cert"
	case "$RELEASE_KEY $names" in
	*TEMPORARY*) die "$RELEASE_KEY is a temporary key: use it only with --dry-run" ;;
	esac
fi
if [ -n "$notes" ]; then
	[ -f "$notes" ] || die "$notes is not a file"
	[ "$(wc -c < "$notes" | tr -d ' ')" -le "$NOTES_LIMIT" ] || die "$notes is longer than $NOTES_LIMIT bytes"
fi
[ "$dry_run" = 1 ] || [ ! -e "${RELEASES:?}/$version" ] || die "${RELEASES}/$version exists"

cd "$here"

git rev-parse -q --verify "refs/tags/$tag" > /dev/null || die "the tag $tag does not exist locally"
commit=$(git rev-parse "$tag^{commit}")
remote_commit=$(git ls-remote origin "refs/tags/$tag^{}" | cut -f1)
[ -n "$remote_commit" ] || die "the tag $tag is not on origin (or is not annotated)"
[ "$remote_commit" = "$commit" ] || die "the tag $tag points to $commit locally and to $remote_commit on origin"
git fetch -q origin main
git merge-base --is-ancestor "$commit" origin/main || die "the commit $commit of $tag is not on origin/main"

runs=$(gh run list -R "$GH_REPO" --workflow "$BUNDLE_WORKFLOW" --event push --status success --branch "$tag" --limit 50 \
	--json databaseId,headSha,headBranch,conclusion \
	--jq ".[] | select(.headBranch == \"$tag\" and .headSha == \"$commit\" and .conclusion == \"success\") | .databaseId")
[ -n "$runs" ] || die "no successful push run of $BUNDLE_WORKFLOW for $tag at $commit"
run=""
for candidate in $runs; do
	job=$(gh run view "$candidate" -R "$GH_REPO" --json jobs --jq "[.jobs[] | select(.name == \"$BUNDLE_JOB\")] | .[0].databaseId // empty")
	[ -n "$job" ] || continue
	logged=$(gh run view "$candidate" -R "$GH_REPO" --log --job "$job" | sed -n 's/.*bundle sha256 \([0-9a-f]\{64\}\).*/\1/p') || {
		echo "sign-release: cannot read the log of run $candidate, skipping it" >&2
		continue
	}
	if [ "$(first_line "$logged")" = "$expected_sha" ]; then
		run=$candidate
		break
	fi
done
[ -n "$run" ] || die "no successful push run of $BUNDLE_WORKFLOW for $tag at $commit logged the bundle SHA-256 $expected_sha"

published=0
if [ "$dry_run" = 1 ]; then
	mkdir -p "$RELEASES"
	dir=$(mktemp -d "$RELEASES/dry-run.XXXXXX")
else
	dir=$RELEASES/$version
	[ ! -e "$dir" ] || die "$dir exists"
	mkdir -p "$dir"
fi
trap '[ "$published" = 1 ] || rm -rf "$dir"' EXIT
limactl shell "$LIMA_INSTANCE" -- test -d "$dir" || die "the build VM $LIMA_INSTANCE is not running or does not see $dir: RELEASES must be inside the checkout the VM mounts"
gh run download "$run" -R "$GH_REPO" -n "$ARTIFACT" -D "$dir/artifact"

ci_bundle=
for file in "$dir"/artifact/*.raucb; do
	[ -f "$file" ] || die "the artifact has no .raucb file"
	[ -z "$ci_bundle" ] || die "the artifact has more than one .raucb file"
	ci_bundle=$file
done
[ -f "$dir/artifact/SHA256SUMS" ] || die "the artifact has no SHA256SUMS"

ci_sha=$(sha256_of "$ci_bundle")
[ "$ci_sha" = "$expected_sha" ] || die "SHA-256 of the artifact $ci_sha differs from the tested bundle $expected_sha"
sums_sha=$(awk -v name="${ci_bundle##*/}" '$2 == name || $2 == "*" name { print $1 }' "$dir/artifact/SHA256SUMS")
[ "$ci_sha" = "$sums_sha" ] || die "SHA-256 of the artifact $ci_sha differs from its SHA256SUMS ($sums_sha)"

git show "$tag:$KEYS_IN_TREE/dev-root.crt" > "$dir/dev-root.crt"
git show "$tag:$KEYS_IN_TREE/release-root.crt" > "$dir/release-root.crt"

bundle=$dir/wallview-$version.raucb
"$here/tools/resign-bundle.sh" "$ci_bundle" "$bundle" "$dir/dev-root.crt" "$cert" "$key" > /dev/null
manifest=$bundle.manifest

[ "$(manifest_value "$manifest" update compatible)" = "$COMPATIBLE" ] || die "the manifest is not for $COMPATIBLE"
[ "$(manifest_value "$manifest" update version)" = "$version" ] || die "the manifest version is not $version"
[ "$(manifest_value "$manifest" meta.wallview variant)" = release ] || die "the manifest variant is not release"
[ "$(manifest_value "$manifest" meta.wallview commit)" = "$commit" ] || die "the manifest commit is not $commit"
min_version=$(manifest_value "$manifest" meta.wallview min-version)
[ -n "$min_version" ] || die "the manifest has no min-version"

vm_version() {
	limactl shell "$LIMA_INSTANCE" -- "$VM_RAUC" info --keyring="$1" --output-format=json "$bundle" 2> /dev/null |
		python3 -I -c 'import json, sys; m = json.load(sys.stdin); print(m["version"])'
}
verified=$(vm_version "$dir/release-root.crt") || die "RAUC does not verify the bundle against release-root.crt"
[ "$verified" = "$version" ] || die "RAUC reports version '$verified', not $version"
if vm_version "$dir/dev-root.crt" > /dev/null; then
	die "RAUC verifies the release bundle against dev-root.crt"
fi

bundle_sha=$(sha256_of "$bundle")
(cd "$dir" && shasum -a 256 "wallview-$version.raucb" > SHA256SUMS)

notes_file=$notes
if [ -z "$notes_file" ]; then
	notes_file=$dir/notes.txt
	git tag -l --format='%(contents)' "$tag" > "$notes_file"
	[ "$(wc -c < "$notes_file" | tr -d ' ')" -le "$NOTES_LIMIT" ] || die "the message of $tag is longer than $NOTES_LIMIT bytes; give a notes file"
fi

channel=stable
prerelease=()
case $version in
*b*)
	channel=beta
	prerelease=(--prerelease)
	;;
esac
"$here/tools/publish-channel.sh" --check "$channel" "$tag" "$bundle" "$version" "$min_version" "$notes_file" ||
	die "the $channel channel refuses $version"

echo "version:      $version"
echo "commit:       $commit"
echo "CI run:       $run"
echo "CI SHA-256:   $ci_sha"
echo "release SHA:  $bundle_sha"
echo "min-version:  $min_version"
echo "signer:       $("$OPENSSL" x509 -in "$cert" -noout -subject)"
echo "notes:        $notes_file"

if [ "$dry_run" = 1 ]; then
	echo "dry run: nothing published, $dir removed"
	exit 0
fi

echo "files:        $dir"
printf 'Type the version %s to publish it: ' "$version"
read -r answer
[ "$answer" = "$version" ] || die "not confirmed"

published=1
gh release create "$tag" -R "$GH_REPO" --verify-tag --title "$tag" --notes-file "$notes_file" ${prerelease[@]+"${prerelease[@]}"} \
	"$bundle" "$dir/SHA256SUMS"
"$here/tools/publish-channel.sh" "$channel" "$tag" "$bundle" "$version" "$min_version" "$notes_file"

if [ "$channel" = stable ]; then
	printf 'Also point Beta at %s? [y/N] ' "$version"
	read -r answer
	case $answer in
	y | Y) "$here/tools/publish-channel.sh" beta "$tag" "$bundle" "$version" "$min_version" "$notes_file" ;;
	esac
fi
