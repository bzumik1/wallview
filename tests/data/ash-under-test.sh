#!/bin/sh

exec busybox ash -c '
timeout() { /usr/bin/timeout "$@"; }
od() { /usr/bin/env od "$@"; }
tr() { /usr/bin/env tr "$@"; }
wc() { /usr/bin/env wc "$@"; }
umount() { /usr/bin/env umount "$@"; }
. "$0"
' "$@"
