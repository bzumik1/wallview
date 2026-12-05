#!/bin/sh
set -u
D=/tmp/spike
CAGE=${CAGE:-/usr/bin/cage}
NAME=${1:?name}
CYCLES=${2:-20}
OUT=$D/out/$NAME
mkdir -p $OUT $D/run
chmod 0711 $D $D/run
chmod -R a+rX $D/fonts $D/wallview-ui
ORDER=${ORDER:-browser-first}
XDG_RUNTIME_DIR=$D/run WLR_DRM_DEVICES=/dev/dri/by-path/platform-display-subsystem-card CAGE_UI_UID=1199 \
	$CAGE > $OUT/cage.log 2>&1 &
CAGE_PID=$!
echo $CAGE_PID > $D/cage.pid
n=0; while [ ! -S $D/run/wayland-0 ] && [ $n -lt 50 ]; do sleep 0.1; n=$((n+1)); done
chmod 0666 $D/run/wayland-0
export XDG_RUNTIME_DIR=$D/run WAYLAND_DISPLAY=$D/run/wayland-0
SECONDS_RUN=$((CYCLES * 2 + 8))
grep -E '^(ctxt|intr)' /proc/stat > $OUT/stat-before
dmesg | grep -cE 'flip_done timed out|commit wait timed out' > $OUT/drm-errors-before
if [ "$ORDER" = browser-first ]; then
	$D/wallview-ui spike-browser 1100 $SECONDS_RUN > $OUT/browser.log 2>&1 &
	B=$!; sleep 2
	$D/wallview-ui spike-ui $D/fonts 1199 $CYCLES 1000 1000 > $OUT/ui.log 2>&1 &
	U=$!
else
	$D/wallview-ui spike-ui $D/fonts 1199 $CYCLES 1000 1000 > $OUT/ui.log 2>&1 &
	U=$!; sleep 0.5
	$D/wallview-ui spike-browser 1100 $SECONDS_RUN > $OUT/browser.log 2>&1 &
	B=$!
fi
if [ -n "${TAPS:-}" ]; then
	sleep 1
	$D/wallview-ui spike-taps 240 240 $TAPS 1300 > $OUT/taps.log 2>&1 &
	T=$!
fi
wait $U
wait $B
[ -n "${TAPS:-}" ] && wait $T
grep -E '^(ctxt|intr)' /proc/stat > $OUT/stat-after
dmesg | grep -cE 'flip_done timed out|commit wait timed out' > $OUT/drm-errors-after
kill $CAGE_PID; wait $CAGE_PID
echo "cage exit $?" >> $OUT/cage.log
rm -f $D/cage.pid
