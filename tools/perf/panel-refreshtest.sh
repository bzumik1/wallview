#!/bin/sh
set -eu
PANEL=${1:-}
CLOCK=${2:-}
DURATION=${3:-}
OWNER=${4:-}
[ -n "$PANEL" ] && [ -n "$CLOCK" ] && [ -n "$DURATION" ] && [ -n "$OWNER" ] || {
	echo "usage: $0 root@PANEL <clock-kHz> <seconds> <lock owner> [<hfp> <hsa> <hbp> <vfp> [<pattern>]]" >&2
	exit 2
}
shift 4
case $# in
0 | 4 | 5) ;;
*) echo "timing needs hfp hsa hbp vfp and an optional pattern" >&2; exit 2 ;;
esac
TIMING="$*"
case "$CLOCK$DURATION$(printf '%s' "$TIMING" | tr -d ' ')" in
*[!0-9]*) echo "clock, seconds and timing must be numbers" >&2; exit 2 ;;
esac
HERE=$(cd "$(dirname "$0")" && pwd)
BINARY=${REFRESHTEST_BINARY:-$HERE/refreshtest}
[ -x "$BINARY" ] || { echo "build tools/perf/refreshtest first (or set REFRESHTEST_BINARY)" >&2; exit 2; }
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3"
SCP="scp -O -q -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10"

LOCK=$("$HERE/../panel-lock.sh" "$PANEL" status)
case "$LOCK" in
"held by: $OWNER since"*) ;;
*) echo "the panel lock is not held by \"$OWNER\": $LOCK" >&2; exit 2 ;;
esac
$SSH "$PANEL" 'mkdir -p /tmp/refreshtest && if [ -e /tmp/refreshtest/run.pid ] && kill -0 "$(cat /tmp/refreshtest/run.pid)" 2>/dev/null; then echo "a previous run is still active" >&2; exit 75; fi; rm -f /tmp/refreshtest/done /tmp/refreshtest/failed'
$SCP "$BINARY" "$PANEL:/tmp/refreshtest/refreshtest"
$SCP "$HERE/refreshtest-run.sh" "$PANEL:/tmp/refreshtest/run.sh"
$SSH "$PANEL" "chmod 755 /tmp/refreshtest/refreshtest /tmp/refreshtest/run.sh && setsid sh /tmp/refreshtest/run.sh $CLOCK $DURATION $TIMING </dev/null >/dev/null 2>&1 &"
echo "started on the panel; waiting for the run to finish"
i=0
while [ $i -lt $((DURATION + 90)) ]; do
	sleep 2
	i=$((i + 2))
	if $SSH "$PANEL" "test -e /tmp/refreshtest/done" 2>/dev/null; then
		break
	fi
done
$SSH "$PANEL" "cat /tmp/refreshtest/run.log; test -e /tmp/refreshtest/done && test ! -e /tmp/refreshtest/failed"
