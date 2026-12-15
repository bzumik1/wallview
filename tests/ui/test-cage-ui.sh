#!/bin/sh
set -eu

usage() {
	echo "usage: sudo $0 BUILDROOT_TARGET_WITH_PATCHED_CAGE WALLVIEW_UI_STATIC FONTS" >&2
	echo "       sudo $0 views BUILDROOT_TARGET_WITH_TEST_CAGE CAGE_PROBE" >&2
	echo "       sudo $0 centre BUILDROOT_TARGET_WITH_TEST_CAGE CAGE_PROBE WALLVIEW_UI_STATIC FONTS [WALLVIEW_UI_OF_MAIN] [SCREENSHOT_PNG]" >&2
	exit 2
}

[ $# -ge 3 ] || usage
[ "$1" != centre ] || [ $# -ge 5 ] || usage
[ "$1" = centre ] || [ $# -eq 3 ] || usage
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
SCRIPT=cage_ui.py
[ "$1" = centre ] && SCRIPT=cage_centre.py
exec unshare -m --propagation private python3 "$HERE/$SCRIPT" "$@"
