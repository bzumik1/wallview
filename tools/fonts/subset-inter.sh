#!/bin/sh
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
source="$root/buildroot/board/wallview/rootfs-overlay/usr/share/wallview/fonts/InterVariable.woff2"
target="$root/custom_components/wallview/frontend/inter.woff2"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fonttools varLib.instancer "$source" opsz=14 --no-overlap-flag --no-recalc-timestamp -q -o "$work/inter.ttf"
pyftsubset "$work/inter.ttf" \
	--unicodes="U+0020-007E,U+00A0-017F,U+2010-2027,U+2030-203A,U+2070-209F,U+20AC,U+2116,U+2190-2193,U+2212,U+2215,U+2248,U+2260,U+2264-2265,U+25CF" \
	--layout-features="kern,tnum,lnum,case,ccmp,locl,mark,mkmk" \
	--flavor=woff2 --no-hinting --desubroutinize --drop-tables+=STAT,DSIG \
	--output-file="$target"
cp "$root/buildroot/board/wallview/rootfs-overlay/usr/share/wallview/fonts/Inter-LICENSE.txt" "$root/custom_components/wallview/frontend/Inter-LICENSE.txt"
