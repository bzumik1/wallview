#!/bin/bash
set -euo pipefail

if [ $# -ne 5 ]; then
	echo "usage: resign-bundle.sh <in bundle> <out bundle> <old root cert> <signing cert> <signing key>" >&2
	exit 2
fi

in=$1
out=$2
old_root=$3
cert=$4
key=$5
OPENSSL=${OPENSSL:-openssl}

passin=()
[ -z "${PASS_FILE:-}" ] || passin=(-passin "file:$PASS_FILE")

for file in "$in" "$old_root" "$cert" "$key"; do
	[ -f "$file" ] || { echo "resign-bundle: $file is not a file" >&2; exit 1; }
done
[ ! -e "$out" ] || { echo "resign-bundle: $out exists" >&2; exit 1; }

tmp=$(mktemp -d "${TMPDIR:-/tmp}/resign-bundle.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

total=$(wc -c < "$in" | tr -d ' ')
[ "$total" -gt 8 ] || { echo "resign-bundle: $in is too small" >&2; exit 1; }

cms_size=0
for byte in $(tail -c 8 "$in" | od -An -v -tu1); do
	cms_size=$((cms_size * 256 + byte))
done
payload_size=$((total - 8 - cms_size))
[ "$cms_size" -gt 0 ] && [ "$payload_size" -gt 0 ] || { echo "resign-bundle: $in has no valid CMS size trailer" >&2; exit 1; }

head -c "$payload_size" "$in" > "$tmp/payload"
tail -c $((cms_size + 8)) "$in" | head -c "$cms_size" > "$tmp/old.cms"

if ! "$OPENSSL" cms -verify -binary -inform DER -in "$tmp/old.cms" -CAfile "$old_root" -no-CApath -no-CAstore -out "$tmp/manifest.raucm" 2> "$tmp/verify.err"; then
	echo "resign-bundle: the signature of $in does not verify against $old_root" >&2
	cat "$tmp/verify.err" >&2
	exit 1
fi

grep -qx 'format=verity' <(awk '/^[[:space:]]*\[/ { group = $0; gsub(/[[:space:]]/, "", group) } group == "[bundle]" { gsub(/[[:space:]]/, ""); print }' "$tmp/manifest.raucm") ||
	{ echo "resign-bundle: the manifest does not state format=verity in [bundle]" >&2; exit 1; }

"$OPENSSL" cms -sign -binary -nodetach -nosmimecap -md sha256 -in "$tmp/manifest.raucm" -signer "$cert" -inkey "$key" \
	${passin[@]+"${passin[@]}"} -outform DER -out "$tmp/new.cms"

new_size=$(wc -c < "$tmp/new.cms" | tr -d ' ')
trailer=""
for shift in 56 48 40 32 24 16 8 0; do
	trailer="$trailer$(printf '\\%03o' $(((new_size >> shift) & 255)))"
done

{
	cat "$tmp/payload" "$tmp/new.cms"
	printf "$trailer"
} > "$out"
cp "$tmp/manifest.raucm" "$out.manifest"
echo "$out.manifest"
