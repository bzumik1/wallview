#!/usr/bin/env bash
set -euo pipefail

LOCK_TEXT="T3 Code · AEC night ERLE #165"
REMOTE_DIR=/tmp/aec-night
MASTER=168
REPEAT_GAP_S=60
MIN_UPTIME_S=600
MIN_TMP_FREE_KB=262144
TMP_MARGIN_KB=131072
MEM_MARGIN_KB=307200
GUARD_S=1200
REPLAY_TIMEOUT_S=120
PASS_TIMEOUT_S=300
MAX_LOAD=2.0

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
HELPER="$HERE/night-signals.py"
LOCK_TOOL="$ROOT/tools/panel-lock.sh"

usage() {
	echo "usage: $0 [--panel root@PANEL] [--out DIR] [--render-current BIN --render-r2m BIN] [--replay COMMAND] [--no-tonal] [--signals-only]" >&2
	echo "       the panel can also come from WALLVIEW_PANEL" >&2
	exit 2
}

PANEL=${WALLVIEW_PANEL:-}
OUT=""
RENDER_CURRENT=""
RENDER_R2M=""
REPLAY=""
SIGNALS_ONLY=0
TONAL=()
while [ $# -gt 0 ]; do
	case "$1" in
	--panel) [ $# -ge 2 ] || usage; PANEL=$2; shift 2 ;;
	--out) [ $# -ge 2 ] || usage; OUT=$2; shift 2 ;;
	--render-current) [ $# -ge 2 ] || usage; RENDER_CURRENT=$2; shift 2 ;;
	--render-r2m) [ $# -ge 2 ] || usage; RENDER_R2M=$2; shift 2 ;;
	--replay) [ $# -ge 2 ] || usage; REPLAY=$2; shift 2 ;;
	--no-tonal) TONAL=(--no-tonal); shift ;;
	--signals-only) SIGNALS_ONLY=1; shift ;;
	*) usage ;;
	esac
done
if [ -n "$RENDER_CURRENT" ] || [ -n "$RENDER_R2M" ]; then
	[ -x "$RENDER_CURRENT" ] && [ -x "$RENDER_R2M" ] || { echo "--render-current and --render-r2m need two executable renderers" >&2; exit 2; }
fi
[ "$SIGNALS_ONLY" = 1 ] || [ -n "$PANEL" ] || usage

OUT=${OUT:-$HOME/WallView/out/aec-165/night-$(date +%Y%m%d-%H%M)}
if [ "$SIGNALS_ONLY" != 1 ]; then
	case "$OUT" in
	*..*) echo "--out must not contain .." >&2; exit 2 ;;
	"$HOME/WallView/out/aec-165/"*) ;;
	*) echo "a panel run writes only under $HOME/WallView/out/aec-165/" >&2; exit 2 ;;
	esac
	[ -d "$HOME/WallView/out/aec-165" ] && [ ! -L "$HOME/WallView/out/aec-165" ] && git -C "$HOME/WallView" check-ignore -q "${OUT#"$HOME/WallView/"}" \
		|| { echo "$HOME/WallView/out/aec-165 is missing or not ignored by git" >&2; exit 2; }
fi
[ ! -e "$OUT" ] || { echo "$OUT exists" >&2; exit 2; }
mkdir -p "$OUT/stage/signals" "$OUT/captures"
STAGE="$OUT/stage"

STARTED=$(date '+%Y-%m-%dT%H:%M:%S%z')
LOCKED=0
REMOTE_MADE=0
GUARD_PID=""
M0=""
SUMS_OK=""
PASS_END=0
MIXER_RESTORED=unknown
TMP_REMOVED=unknown
LOCK_RELEASED=unknown

log() {
	printf '%s %s\n' "$(date +%H:%M:%S)" "$*" | tee -a "$OUT/run.log"
}

SSH_OPTS=(-o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o IPQoS=none)

remote() {
	ssh "${SSH_OPTS[@]}" "$PANEL" "$@"
}

release_panel() {
	[ "$LOCKED" = 1 ] || return 0
	local errexit=""
	case $- in *e*) errexit=1 ;; esac
	set +e
	if [ "$REMOTE_MADE" = 1 ]; then
		if [ -n "$GUARD_PID" ]; then
			remote "if tr '\\0' ' ' </proc/$GUARD_PID/cmdline 2>/dev/null | grep -q guard.sh; then kill $GUARD_PID; fi" 2>&1 | tee -a "$OUT/run.log"
		fi
		remote "if [ -f $REMOTE_DIR/run.pid ]; then p=\$(cat $REMOTE_DIR/run.pid); if tr '\\0' ' ' </proc/\$p/cmdline 2>/dev/null | grep -q run.sh; then kill \$p 2>/dev/null; i=0; while kill -0 \$p 2>/dev/null && [ \$i -lt 30 ]; do sleep 1; i=\$((i+1)); done; fi; fi" 2>&1 | tee -a "$OUT/run.log"
		if [ -n "$M0" ]; then
			if remote "amixer -c Pro sset Master playback $M0 >/dev/null && amixer -c Pro" >"$OUT/mixer-final.txt" 2>>"$OUT/run.log" && cmp -s "$OUT/mixer-before.txt" "$OUT/mixer-final.txt"; then
				MIXER_RESTORED=true
			else
				MIXER_RESTORED=false
			fi
			log "mixer restored: $MIXER_RESTORED"
		fi
		if remote "rm -rf $REMOTE_DIR && [ ! -e $REMOTE_DIR ]"; then TMP_REMOVED=true; else TMP_REMOVED=false; fi
		log "panel $REMOTE_DIR removed: $TMP_REMOVED"
	else
		TMP_REMOVED=true
		MIXER_RESTORED=true
	fi
	if "$LOCK_TOOL" "$PANEL" release "$LOCK_TEXT" 2>&1 | tee -a "$OUT/run.log"; then LOCK_RELEASED=true; else LOCK_RELEASED=false; fi
	LOCKED=0
	[ -z "$errexit" ] || set -e
}

write_summary() {
	python3 -I "$HELPER" summary --out-dir "$OUT" --rc "$1" --started "$STARTED" --finished "$(date '+%Y-%m-%dT%H:%M:%S%z')" \
		--master-before "$M0" --sums-ok "$SUMS_OK" --mixer-restored "$MIXER_RESTORED" --tmp-removed "$TMP_REMOVED" \
		--lock-released "$LOCK_RELEASED" 2>&1 | tee -a "$OUT/run.log"
}

cleanup() {
	local rc=$?
	trap - EXIT INT TERM HUP PIPE
	set +e
	release_panel
	write_summary "$rc"
	log "exit $rc, summary $OUT/summary.json"
	exit "$rc"
}

write_panel_runner() {
	cat >"$STAGE/run.sh" <<'RUNNER'
#!/bin/sh
set -u
D=/tmp/aec-night
P=$1
cd "$D" || exit 1
[ -f "$P.txt" ] || { echo "no plan $P.txt"; exit 1; }
M0=$(cat master0.txt)
p1=""
p2=""
pa=""
echo $$ > run.pid
restore() {
	trap - EXIT INT TERM HUP PIPE
	for p in $pa $p1 $p2; do kill "$p" 2>/dev/null; done
	amixer -c Pro sset Master playback "$M0" >/dev/null
	amixer -c Pro > "$P/mixer-after.txt" 2>&1
	if cmp -s mixer-before.txt "$P/mixer-after.txt"; then echo "mixer restored"; else echo "MIXER DIFFERS"; fi
	rm -f run.pid
}
trap restore EXIT
trap 'restore; exit 130' INT TERM HUP PIPE
mkdir "$P" || exit 1
if fuser /dev/snd/pcm* >/dev/null 2>&1; then echo "sound device busy"; exit 3; fi
rec() {
	arecord -q -D hw:CARD=PDM,DEV=0 -c 8 -f S32_LE -r 48000 -d "$2" "$P/pdm_$1.wav" </dev/null & p1=$!
	arecord -q -D hw:CARD=Pro,DEV=0 -c 2 -f S16_LE -r 48000 -d "$2" "$P/pro_$1.wav" </dev/null & p2=$!
	sleep 1
	{ cat /proc/asound/PDM/pcm0c/sub0/status; echo; cat /proc/asound/Pro/pcm0c/sub0/status; } > "$P/status_$1.txt" 2>&1
}
snap() {
	cat "/proc/asound/$3/pcm0c/sub0/status" "/proc/asound/$3/pcm0c/sub0/hw_params" > "$P/status_$1_$2.txt" 2>&1
}
rec_pro() {
	arecord -q -D hw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 48000 -c 2 -F 32000 -B 256000 -d "$2" </dev/null >"$P/pro_$1.raw" 2>"$P/pro_$1.err" & p2=$!
}
rec_agent() {
	arecord -q -D hw:CARD=PDM,DEV=0 -t raw -f S32_LE -r 16000 -c 4 -F 32000 -B 256000 -d "$2" </dev/null >"$P/pdm_$1.raw" 2>"$P/pdm_$1.err" & p1=$!
	rec_pro "$1" "$2"
	sleep 1
	snap "$1" pdm PDM
	snap "$1" pro Pro
}
event() {
	sleep "$3"
	case "$4" in
	step)
		amixer -c Pro sset Master playback "$5" >/dev/null || exit 1
		echo "step $1 $5"
		;;
	restart)
		tr '\0' ' ' 2>/dev/null <"/proc/$p2/cmdline" | grep -q arecord || { echo "restart $1: $p2 is not arecord"; exit 1; }
		kill "$p2"
		wait "$p2"
		rec_pro "$1_b" $(($2 - $3 - 1))
		echo "restart $1"
		sleep 1
		snap "$1" pro_b Pro
		;;
	esac
}
finish() {
	wait "$p1"; r1=$?; p1=""
	wait "$p2"; r2=$?; p2=""
	[ "$r1" -eq 0 ] && [ "$r2" -eq 0 ] || { echo "arecord failed $1 pdm=$r1 pro=$r2"; exit 1; }
	echo "ok $1"
}
while read -r name file master secs kind at action value; do
	[ -n "$name" ] || continue
	amixer -c Pro sset Master playback "$master" >/dev/null || exit 1
	if [ "$kind" = agent ]; then rec_agent "$name" "$secs"; else rec "$name" "$secs"; fi
	if [ "$file" != "-" ]; then
		aplay -q -D plughw:CARD=Pro,DEV=0 "signals/$file" </dev/null & pa=$!
		[ "$action" = "-" ] || event "$name" "$secs" "$at" "$action" "$value"
		wait "$pa"; ra=$?; pa=""
		[ "$ra" -eq 0 ] || { echo "aplay failed $name"; exit 1; }
	fi
	finish "$name"
done < "$P.txt"
restore
cd "$P" && sha256sum $(ls ./*.wav ./*.raw ./*.err ./*.txt 2>/dev/null) > SHA256SUMS
echo "files $(ls ./*.wav ./*.raw 2>/dev/null | wc -l)"
RUNNER
}

write_panel_guard() {
	cat >"$STAGE/guard.sh" <<'GUARD'
#!/bin/sh
D=/tmp/aec-night
LOCK=/tmp/wallview-panel.lock
echo $$ > "$D/guard.pid"
i=0
while [ "$i" -lt "$1" ]; do
	sleep 5
	i=$((i + 5))
	[ -d "$D" ] || exit 0
done
M0=$(cat "$D/master0.txt" 2>/dev/null)
if [ -f "$D/run.pid" ]; then
	p=$(cat "$D/run.pid")
	if tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null | grep -q run.sh; then
		kill "$p" 2>/dev/null
		j=0
		while kill -0 "$p" 2>/dev/null && [ "$j" -lt 20 ]; do sleep 1; j=$((j + 1)); done
	fi
fi
[ -z "$M0" ] || amixer -c Pro sset Master playback "$M0" >/dev/null 2>&1
rm -rf "$D"
if [ "$(cat "$LOCK/owner" 2>/dev/null)" = "$2" ]; then rm -rf "$LOCK"; fi
GUARD
}

start_guard() {
	remote "cat > $REMOTE_DIR/guard.sh" <"$STAGE/guard.sh"
	remote "cd $REMOTE_DIR && setsid sh guard.sh $GUARD_S '$LOCK_TEXT' >/dev/null 2>&1 </dev/null &"
	local i=0
	while [ "$i" -lt 10 ]; do
		GUARD_PID=$(remote "cat $REMOTE_DIR/guard.pid 2>/dev/null; true")
		[ -z "$GUARD_PID" ] || break
		sleep 1
		i=$((i + 1))
	done
	[ -n "$GUARD_PID" ] || { log "guard did not start"; exit 1; }
	log "panel guard pid $GUARD_PID, acts after $GUARD_S s"
}

preflight() {
	remote sh -s -- "$MIN_UPTIME_S" "$MIN_TMP_FREE_KB" "$MIN_MEM_AVAILABLE_KB" "$MAX_LOAD" "$REMOTE_DIR" <<'PREFLIGHT'
set -u
fail() { echo "preflight: $*" >&2; exit 3; }
[ ! -e "$5" ] || fail "$5 already exists"
command -v wallview-state >/dev/null 2>&1 || fail "wallview-state missing"
if wallview-state is-trial >/dev/null 2>&1; then fail "running slot is on trial"; fi
up=$(cut -d. -f1 /proc/uptime)
[ "$up" -ge "$1" ] || fail "uptime ${up} s"
awk -v max="$4" '{ exit ($1 > max) }' /proc/loadavg || fail "load $(cut -d' ' -f1-3 /proc/loadavg)"
mem=$(awk '/^MemAvailable:/ { print $2 }' /proc/meminfo)
[ "${mem:-0}" -ge "$3" ] || fail "MemAvailable ${mem} kB"
free=$(df -k /tmp | awk 'NR == 2 { print $4 }')
[ "${free:-0}" -ge "$2" ] || fail "/tmp free ${free} kB"
if fuser /dev/snd/pcm* >/dev/null 2>&1; then fail "sound device busy (voice mode must be Off or Button): $(fuser /dev/snd/pcm* 2>/dev/null)"; fi
for s in Pro/pcm0p Pro/pcm0c PDM/pcm0c; do
	st=$(head -1 "/proc/asound/$s/sub0/status" 2>/dev/null)
	[ "$st" = closed ] || fail "/proc/asound/$s/sub0/status is '${st}', not closed (voice mode must be Off or Button)"
done
boost=$(amixer -c Pro cget name='Mic Boost Capture Volume' 2>/dev/null | sed -n 's/.*: values=\([0-9,]*\).*/\1/p')
case "$boost" in ''|*[!0,]*) fail "Mic Boost is '${boost}', expected 0" ;; esac
master=$(amixer -c Pro sget Master 2>&1)
l=$(printf '%s\n' "$master" | sed -n 's/.*Front Left: Playback \([0-9]*\).*/\1/p' | head -1)
r=$(printf '%s\n' "$master" | sed -n 's/.*Front Right: Playback \([0-9]*\).*/\1/p' | head -1)
[ -n "$l" ] && [ "$l" = "$r" ] || fail "Master missing or left '${l}' != right '${r}'"
mkdir "$5" || fail "mkdir $5"
echo MADE
amixer -c Pro > "$5/mixer-before.txt" 2>&1 || fail "mixer snapshot"
echo "$l" > "$5/master0.txt"
echo "M0=$l"
PREFLIGHT
}

run_pass() {
	local pass=$1 rc="" fails=0 waited=0
	log "start $pass"
	remote "cd $REMOTE_DIR && rm -f $pass.rc && setsid sh -c 'sh run.sh $pass >$pass.log 2>&1 </dev/null; echo \$? >$pass.rc' >/dev/null 2>&1 </dev/null &"
	while [ -z "$rc" ]; do
		sleep 5
		waited=$((waited + 5))
		if rc=$(remote "cat $REMOTE_DIR/$pass.rc 2>/dev/null; true" 2>/dev/null); then
			fails=0
		else
			rc=""
			fails=$((fails + 1))
			[ "$fails" -lt 12 ] || { log "$pass: panel unreachable"; exit 1; }
		fi
		[ -n "$rc" ] || [ "$waited" -lt "$PASS_TIMEOUT_S" ] || { log "$pass: no result after $PASS_TIMEOUT_S s"; exit 1; }
	done
	remote "cat $REMOTE_DIR/$pass.log" 2>&1 | tee -a "$OUT/run.log" || true
	if [ "$rc" != 0 ]; then
		log "$pass failed on the panel, exit $rc"
		remote "cd $REMOTE_DIR && tar -cf - $pass $pass.log" 2>/dev/null | tar -xf - -C "$OUT/captures" || true
		exit 1
	fi
	PASS_END=$(date +%s)
	remote "cd $REMOTE_DIR && tar -cf - $pass $pass.log" | tar -xf - -C "$OUT/captures"
	(cd "$OUT/captures/$pass" && shasum -a 256 -c SHA256SUMS >/dev/null) || { log "$pass checksums differ"; exit 1; }
	SUMS_OK="$SUMS_OK $pass"
	remote "rm -rf $REMOTE_DIR/$pass"
	log "done $pass, checksums ok"
}

log "out $OUT"
python3 -I "$HELPER" generate "$STAGE/signals" "${TONAL[@]+"${TONAL[@]}"}"
VARIANTS=()
if [ -n "$RENDER_CURRENT" ]; then
	"$RENDER_CURRENT" render "$STAGE/signals/far_off.wav" "$STAGE/signals/far_cur.wav"
	"$RENDER_R2M" render "$STAGE/signals/far_off.wav" "$STAGE/signals/far_r2m.wav"
	VARIANTS=(--variants)
fi
write_panel_runner
write_panel_guard
if ! python3 -I "$HELPER" plan --stage "$STAGE" --manifest "$OUT/manifest.json" --master "$MASTER" --root "$ROOT" "${VARIANTS[@]+"${VARIANTS[@]}"}" 2>&1 | tee -a "$OUT/run.log"; then
	log "signal check failed"
	exit 1
fi
NEED_KB=$(cat "$STAGE/need_kb.txt")
SIGNALS_KB=$(du -sk "$STAGE/signals" | cut -f1)
MIN_MEM_AVAILABLE_KB=$((NEED_KB + SIGNALS_KB + MEM_MARGIN_KB))
MIN_TMP_FREE_KB=$((NEED_KB + SIGNALS_KB + TMP_MARGIN_KB > MIN_TMP_FREE_KB ? NEED_KB + SIGNALS_KB + TMP_MARGIN_KB : MIN_TMP_FREE_KB))
log "largest pass $NEED_KB kB, signals $SIGNALS_KB kB, need MemAvailable $MIN_MEM_AVAILABLE_KB kB and /tmp free $MIN_TMP_FREE_KB kB"
if [ "$SIGNALS_ONLY" = 1 ]; then
	log "signals only, panel not touched"
	exit 0
fi

trap cleanup EXIT
trap 'exit 130' INT TERM HUP PIPE

lock_status=$("$LOCK_TOOL" "$PANEL" status)
[ "$lock_status" = free ] || { log "panel lock $lock_status"; exit 75; }
if ! "$LOCK_TOOL" "$PANEL" acquire "$LOCK_TEXT" 2>&1 | tee -a "$OUT/run.log"; then
	log "lock not acquired"
	exit 75
fi
LOCKED=1

set +e
preflight_out=$(preflight 2>&1)
preflight_rc=$?
set -e
printf '%s\n' "$preflight_out" | tee -a "$OUT/run.log" >/dev/null
case "$preflight_out" in *MADE*) REMOTE_MADE=1 ;; esac
[ "$preflight_rc" -eq 0 ] || { log "preflight failed: $preflight_out"; exit 3; }
M0=$(printf '%s\n' "$preflight_out" | sed -n 's/^M0=\([0-9]*\)$/\1/p')
[ -n "$M0" ] || { log "no Master value"; exit 3; }
remote "cat $REMOTE_DIR/mixer-before.txt" >"$OUT/mixer-before.txt"
log "panel idle, Master playback $M0, Mic Boost 0"

TAR_OPTS=()
if tar --help 2>&1 | grep -q -- --no-xattrs; then TAR_OPTS=(--no-xattrs); fi
start_guard
(cd "$STAGE" && COPYFILE_DISABLE=1 tar "${TAR_OPTS[@]+"${TAR_OPTS[@]}"}" -cf - run.sh pass1.txt pass2.txt pass3.txt signals.sha256 signals) | remote "tar -xf - -C $REMOTE_DIR"
remote "cd $REMOTE_DIR && sha256sum -c signals.sha256 >/dev/null" || { log "signal upload checksums differ"; exit 1; }
log "signals uploaded"

run_pass pass1
for pass in pass2 pass3; do
	wait_s=$((REPEAT_GAP_S - ($(date +%s) - PASS_END)))
	[ "$wait_s" -le 0 ] || sleep "$wait_s"
	run_pass "$pass"
done

release_panel
write_summary 0
log "panel released, analysing on the Mac"
python3 -I "$HELPER" analyse --manifest "$OUT/manifest.json" --captures "$OUT/captures" --out "$OUT/levels.json" 2>&1 | tee -a "$OUT/run.log" || true
log "captures complete"
if [ -n "$REPLAY" ]; then
	python3 -I "$HELPER" agent-score --manifest "$OUT/manifest.json" --captures "$OUT/captures" --out "$OUT/aec.json" --replay "$REPLAY" --timeout "$REPLAY_TIMEOUT_S" --no-fail 2>&1 | tee -a "$OUT/run.log" || true
fi
