#!/bin/sh
set -eu
PANEL=${1:-}
CLOCK=${2:-}
DURATION=${3:-}
[ -n "$PANEL" ] && [ -n "$CLOCK" ] && [ -n "$DURATION" ] || { echo "usage: $0 root@PANEL <clock-kHz> <seconds>" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
BINARY=${REFRESHTEST_BINARY:-$HERE/refreshtest}
[ -x "$BINARY" ] || { echo "build tools/perf/refreshtest first (or set REFRESHTEST_BINARY)" >&2; exit 2; }
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3"
SCP="scp -q -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10"

"$HERE/../panel-lock.sh" "$PANEL" status | grep -q '^held by' || { echo "take the panel lock first (tools/panel-lock.sh)" >&2; exit 2; }
$SSH "$PANEL" "mkdir -p /tmp/refreshtest && rm -f /tmp/refreshtest/done /tmp/refreshtest/failed"
$SCP "$BINARY" "$PANEL:/tmp/refreshtest/refreshtest"
$SCP "$HERE/refreshtest-run.sh" "$PANEL:/tmp/refreshtest/run.sh"
$SSH "$PANEL" "chmod 755 /tmp/refreshtest/refreshtest /tmp/refreshtest/run.sh && setsid sh /tmp/refreshtest/run.sh $CLOCK $DURATION </dev/null >/dev/null 2>&1 &"
echo "started on the panel; waiting for the run to finish"
i=0
while [ $i -lt $((DURATION + 60)) ]; do
	sleep 2
	i=$((i + 2))
	if $SSH "$PANEL" "test -e /tmp/refreshtest/done" 2>/dev/null; then
		break
	fi
done
$SSH "$PANEL" "cat /tmp/refreshtest/run-$CLOCK.log; test ! -e /tmp/refreshtest/failed"
