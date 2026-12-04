#!/bin/bash
set -euo pipefail

usage() {
	echo "usage: rauc-keys.sh dev <dir>" >&2
	echo "       rauc-keys.sh release-root <dir> [--temporary]" >&2
	echo "       rauc-keys.sh release-signing <dir> <root dir> [--temporary]" >&2
	echo "PASS_FILE names a file with the passphrase of the new release key, ROOT_PASS_FILE that of the release root" >&2
	echo "(default PASS_FILE); without them openssl asks." >&2
	exit 2
}

OPENSSL=${OPENSSL:-openssl}

new_key() {
	local curve=$1 key=$2 encrypt=$3
	[ ! -e "$key" ] || { echo "$key exists, not overwriting" >&2; exit 1; }
	if [ "$encrypt" = yes ]; then
		if [ -n "${PASS_FILE:-}" ]; then
			"$OPENSSL" genpkey -algorithm EC -pkeyopt "ec_paramgen_curve:$curve" -aes-256-cbc -pass "file:$PASS_FILE" -out "$key"
		else
			"$OPENSSL" genpkey -algorithm EC -pkeyopt "ec_paramgen_curve:$curve" -aes-256-cbc -out "$key"
		fi
	else
		"$OPENSSL" genpkey -algorithm EC -pkeyopt "ec_paramgen_curve:$curve" -out "$key"
	fi
	chmod 0400 "$key"
}

passin() {
	passin_args=()
	if [ "$1" = yes ] && [ -n "${2:-}" ]; then
		passin_args=(-passin "file:$2")
	fi
}

new_root() {
	local key=$1 crt=$2 subject=$3 days=$4 encrypted=$5
	passin "$encrypted" "${PASS_FILE:-}"
	"$OPENSSL" req -x509 -new -key "$key" ${passin_args[@]+"${passin_args[@]}"} -sha384 -days "$days" -subj "$subject" \
		-addext "basicConstraints=critical,CA:true,pathlen:0" \
		-addext "keyUsage=critical,keyCertSign,cRLSign" \
		-addext "subjectKeyIdentifier=hash" \
		-out "$crt"
}

new_signing() {
	local key=$1 crt=$2 subject=$3 days=$4 root_key=$5 root_crt=$6 encrypted=$7 work
	work=$(mktemp -d)
	printf 'basicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n' > "$work/extensions"
	passin "$encrypted" "${PASS_FILE:-}"
	"$OPENSSL" req -new -key "$key" ${passin_args[@]+"${passin_args[@]}"} -subj "$subject" -out "$work/request"
	passin "$encrypted" "${ROOT_PASS_FILE:-${PASS_FILE:-}}"
	"$OPENSSL" x509 -req -in "$work/request" -CA "$root_crt" -CAkey "$root_key" ${passin_args[@]+"${passin_args[@]}"} \
		-set_serial "0x$("$OPENSSL" rand -hex 16)" -sha256 -days "$days" -extfile "$work/extensions" -out "$crt"
	rm -rf "$work"
	"$OPENSSL" verify -CAfile "$root_crt" "$crt" > /dev/null
}

[ $# -ge 2 ] || usage
command=$1
dir=$2
mkdir -p "$dir"
chmod 0700 "$dir"

case "$command" in
dev)
	[ $# -eq 2 ] || usage
	new_key P-256 "$dir/dev-root.key" no
	new_root "$dir/dev-root.key" "$dir/dev-root.crt" "/O=WallView/CN=WallView Development Root" 3650 no
	new_key P-256 "$dir/dev-signing.key" no
	new_signing "$dir/dev-signing.key" "$dir/dev-signing.crt" "/O=WallView/CN=WallView Development Signing" 1825 \
		"$dir/dev-root.key" "$dir/dev-root.crt" no
	;;
release-root)
	suffix=""
	cn="WallView Release Root"
	days=7305
	case "${3:-}" in
	"") ;;
	--temporary) suffix=-TEMPORARY cn="WallView Release Root TEMPORARY" days=730 ;;
	*) usage ;;
	esac
	new_key P-384 "$dir/release-root$suffix.key" yes
	new_root "$dir/release-root$suffix.key" "$dir/release-root$suffix.crt" "/O=WallView/CN=$cn" "$days" yes
	;;
release-signing)
	[ $# -ge 3 ] || usage
	root_dir=$3
	suffix=""
	cn="WallView Release Signing"
	days=1825
	case "${4:-}" in
	"") ;;
	--temporary) suffix=-TEMPORARY cn="WallView Release Signing TEMPORARY" days=730 ;;
	*) usage ;;
	esac
	new_key P-256 "$dir/release-signing$suffix.key" yes
	new_signing "$dir/release-signing$suffix.key" "$dir/release-signing$suffix.crt" "/O=WallView/CN=$cn" "$days" \
		"$root_dir/release-root$suffix.key" "$root_dir/release-root$suffix.crt" yes
	;;
*) usage ;;
esac
