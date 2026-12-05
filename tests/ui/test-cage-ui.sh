#!/bin/sh
set -eu

if [ $# -ne 3 ]; then
	echo "usage: sudo $0 BUILDROOT_TARGET_WITH_PATCHED_CAGE WALLVIEW_UI_STATIC FONTS" >&2
	exit 2
fi
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
exec unshare -m --propagation private python3 "$HERE/cage_ui.py" "$1" "$2" "$3"
