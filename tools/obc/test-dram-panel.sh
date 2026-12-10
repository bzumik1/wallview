#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
script=$repo/tools/obc/dram-trial.sh
sh_bin=${TEST_SH:-sh}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
n=0

cat >"$tmp/devmem" <<'EOS'
#!/bin/sh
f=$TEST_REGS/$1
if [ $# -eq 3 ]; then
	echo "$1 $3" >>"$TEST_REGS/log"
	[ -e "$f.stuck" ] || printf '0x%08X\n' "$3" >"$f"
elif [ -e "$f" ]; then
	cat "$f"
else
	echo 0x00000000
fi
EOS
cat >"$tmp/pidof" <<'EOS'
#!/bin/sh
cat "$TEST_REGS/guard"
EOS
cat >"$tmp/state" <<'EOS'
#!/bin/sh
cat "$TEST_REGS/state"
EOS
chmod +x "$tmp/devmem" "$tmp/pidof" "$tmp/state"

cat >"$tmp/dd" <<'EOS'
#!/bin/sh
skip=0
for a in "$@"; do
	case "$a" in
	if=*) f=${a#if=} ;;
	skip=64) skip=idb ;;
	skip=5882879) skip=marker ;;
	count=204 | count=1 | bs=512 | iflag=direct) ;;
	*) exit 2 ;;
	esac
done
cat "$f.$skip"
EOS
chmod +x "$tmp/dd"
PATH=$tmp:$PATH
command -v sha256sum >/dev/null || {
	printf '#!/bin/sh\nshasum -a 256 "$@"\n' >"$tmp/sha256sum"
	chmod +x "$tmp/sha256sum"
}
pin=$(printf 'image' | sha256sum | cut -d' ' -f1)

setup() {
	printf 'image' >"$tmp/disk.idb"
	printf 'TRIL\000\000' >"$tmp/disk.marker"
	rm -rf "$tmp/regs" "$tmp/root"
	mkdir -p "$tmp/regs" "$tmp/root/proc" "$tmp/root/sys/kernel/debug/clk" "$tmp/root/sys/kernel/debug/regmap/0-0020" \
		"$tmp/root/sys/class/regulator/regulator.3" "$tmp/root/sys/class/devfreq/ff400000.gpu" "$tmp/root/sys/class/thermal/thermal_zone0"
	r=$tmp/root
	echo "300.10 900.00" >"$r/proc/uptime"
	echo "       dpll                          0       0        0        664000000  0          0     50000      Y" >"$r/sys/kernel/debug/clk/clk_summary"
	printf 'ba: 00\nbb: 32\nbc: 00\n' >"$r/sys/kernel/debug/regmap/0-0020/registers"
	echo vdd_log >"$r/sys/class/regulator/regulator.3/name"
	echo 1125000 >"$r/sys/class/regulator/regulator.3/microvolts"
	gpu=$r/sys/class/devfreq/ff400000.gpu
	echo simple_ondemand >"$gpu/governor"
	echo "userspace simple_ondemand" >"$gpu/available_governors"
	for f in available_frequencies min_freq max_freq cur_freq; do
		echo 480000000 >"$gpu/$f"
	done
	chmod a-w "$gpu/governor"
	[ ! -w "$gpu/governor" ] || {
		echo "run this test as a normal user: root can write the fake governor" >&2
		exit 1
	}
	echo 48000 >"$r/sys/class/thermal/thermal_zone0/temp"
	printf 'booted=A\ntries=0\nslot_a_status=good\nslot_b_status=bad\n' >"$tmp/regs/state"
	sleep 60 &
	guard=$!
	echo "$guard" >"$tmp/regs/guard"
}

performance() {
	setup
	chmod u+w "$gpu/governor"
	echo "userspace performance simple_ondemand" >"$gpu/available_governors"
	echo "200000000 300000000 480000000" >"$gpu/available_frequencies"
	echo 200000000 >"$gpu/min_freq"
}

run() {
	TEST_REGS=$tmp/regs OBC_DEVMEM=$tmp/devmem OBC_PIDOF=$tmp/pidof OBC_STATE=$tmp/state OBC_ROOT=$tmp/root OBC_DD=$tmp/dd OBC_DISK=$tmp/disk OBC_IDB_PIN=$pin OBC_LIMIT=${TEST_LIMIT:-1} \
		"$sh_bin" "$script" "$@" >"$tmp/out" 2>&1
}

ok() {
	n=$((n + 1))
	"$@" || {
		echo "FAIL $n: $*" >&2
		cat "$tmp/out" >&2
		exit 1
	}
}

not() { ! "$@"; }
alive() { kill -0 "$guard" 2>/dev/null; }
reap() {
	kill -KILL "$guard" 2>/dev/null || true
	wait "$guard" 2>/dev/null || true
}
reg() { [ "$(cat "$tmp/regs/$1" 2>/dev/null || echo 0x00000000)" = "$2" ]; }
said() { grep -q "$1" "$tmp/out"; }
governor_restored() { [ "$(cat "$r/sys/class/devfreq/ff400000.gpu/governor")" = simple_ondemand ]; }
governor_unwritten() { [ ! -w "$gpu/governor" ] && ! grep -qi "governor: .*denied\|create .*governor" "$tmp/out"; }
wrote() { grep -qx "$1" "$tmp/regs/log" 2>/dev/null; }

for mode in "setup train 0x57563654" "setup full 0x57563636" "performance train 0x57563654" "performance full 0x57563636"; do
	${mode%% *}
	fake=${mode%% *}
	mode=${mode#* }
	echo 0x57444D06 >"$tmp/regs/0xff010214"
	echo 0x34343433 >"$tmp/regs/0xff010218"

	ok not run arm ${mode% *}
	ok wrote "0xff010210 ${mode#* }"
	ok reg 0xff010210 0x00000000
	ok reg 0xff010214 0x00000000
	ok reg 0xff010218 0x00000000
	ok said "STOP: no reset within"
	ok governor_restored
	[ "$fake" = performance ] || ok governor_unwritten
	wait "$guard" 2>/dev/null || true
	ok not alive
done

refuse() {
	ok not run arm train
	ok said "STOP: $1"
	ok alive
	ok not wrote "0xff010210 0x57563654"
	ok not said "armed"
	[ ! -e "$r/sys/class/devfreq/ff400000.gpu" ] || ok governor_restored
	reap
}

setup; echo 0x57565401 >"$tmp/regs/0xff01021c"; refuse "the start is not confirmed"
setup; echo 0x57563654 >"$tmp/regs/0xff010210"; refuse "0xff010210 is not 0"
setup; sed -i.bak 's/ 664000000 / 1332000000 /' "$tmp/root/sys/kernel/debug/clk/clk_summary"; refuse "dpll is not 664"
setup; echo other >"$tmp/disk.idb"; refuse "copy 1 is not the image"
setup; printf 'WTRY' >"$tmp/disk.marker"; refuse "the marker is not TRIL"
setup; printf '\000\000\000\000' >"$tmp/disk.marker"; refuse "the marker is not TRIL"
setup; echo "119.99 1" >"$tmp/root/proc/uptime"; refuse "uptime 119"
setup; printf 'booted=B\ntries=0\nslot_a_status=good\nslot_b_status=bad\n' >"$tmp/regs/state"; refuse "slot b is not good"
setup; printf 'booted=A\ntries=1\nslot_a_status=good\n' >"$tmp/regs/state"; refuse "tries is not 0"
setup; : >"$tmp/regs/state"; refuse "no booted slot"
setup; echo "$guard 4242" >"$tmp/regs/guard"; refuse "not exactly one wallview-guard"
setup; : >"$tmp/regs/guard"; refuse "not exactly one wallview-guard"
performance; echo 300000000 >"$gpu/cur_freq"; refuse "the GPU is not at its highest rate"
performance; chmod a-w "$gpu/governor"; refuse "the GPU governor is not performance"
setup; echo "200000000 300000000 480000000" >"$gpu/available_frequencies"; refuse "no performance governor and 3 GPU rates"
setup; echo "300000000 480000000" >"$gpu/available_frequencies"; refuse "no performance governor and 2 GPU rates"
setup; : >"$gpu/available_frequencies"; refuse "no performance governor and 0 GPU rates"
for k in min_freq max_freq cur_freq; do
	setup; echo 300000000 >"$gpu/$k"; refuse "no performance governor and the GPU's $k is not its only rate"
	setup; rm "$gpu/$k"; refuse "no performance governor and the GPU's $k is not its only rate"
done
setup; rm "$gpu/available_governors"; refuse "cannot read the GPU governors"
setup; : >"$gpu/available_governors"; refuse "cannot read the GPU governors"
setup; rm -r "$tmp/root/sys/class/devfreq/ff400000.gpu"; refuse "no GPU devfreq"
setup; echo 1087500 >"$tmp/root/sys/class/regulator/regulator.3/microvolts"; refuse "vdd_log is 1087500"
performance; echo 1087500 >"$tmp/root/sys/class/regulator/regulator.3/microvolts"; refuse "vdd_log is 1087500"
setup; echo other >"$tmp/root/sys/class/regulator/regulator.3/name"; refuse "no vdd_log"
setup; echo "bb: 2f" >"$tmp/root/sys/kernel/debug/regmap/0-0020/registers"; refuse "RK809 0xbb is 0x2f"
performance; echo "bb: 2f" >"$tmp/root/sys/kernel/debug/regmap/0-0020/registers"; refuse "RK809 0xbb is 0x2f"
setup; echo "bc: 32" >"$tmp/root/sys/kernel/debug/regmap/0-0020/registers"; refuse "cannot read RK809"
setup; echo 70000 >"$tmp/root/sys/class/thermal/thermal_zone0/temp"; refuse "the SoC is at 70000"
setup; rm "$tmp/root/sys/class/thermal/thermal_zone0/temp"; refuse "no temperature"
setup; echo 0x57444D06 >"$tmp/regs/0xff010214"; : >"$tmp/regs/0xff010214.stuck"; refuse "0xff010214 did not clear"

setup
: >"$tmp/regs/0xff010210.stuck"
ok not run arm train
ok said "did not read back"
ok governor_restored
ok alive
reap

for sig in HUP INT TERM; do
	performance
	TEST_REGS=$tmp/regs OBC_DEVMEM=$tmp/devmem OBC_PIDOF=$tmp/pidof OBC_STATE=$tmp/state OBC_ROOT=$tmp/root OBC_DD=$tmp/dd OBC_DISK=$tmp/disk OBC_IDB_PIN=$pin OBC_LIMIT=30 \
		perl -e '$SIG{$_} = "DEFAULT" for qw(HUP INT TERM); exec @ARGV' "$sh_bin" "$script" arm full >"$tmp/out" 2>&1 &
	job=$!
	for _ in 1 2 3 4 5 6 7 8 9 10; do
		! said "armed full" || break
		sleep 1
	done
	ok reg 0xff010210 0x57563636
	kill -"$sig" "$job"
	ok not wait "$job"
	ok reg 0xff010210 0x00000000
	ok said "STOP: the trial ended before a reset"
	ok governor_restored
	reap
done

setup
echo 0x57563654 >"$tmp/regs/0xff010210"
ok run disarm
ok reg 0xff010210 0x00000000
for v in "0x00000000 no trial ran" "0x57444D02 full: trained" "0x57444D05 the data test failed" "0x57444D06 train: trained" "0x57444D07 train: the start stopped" "0x57444DFF unknown"; do
	echo "${v%% *}" >"$tmp/regs/0xff010214"
	ok run read
	ok said "result: ${v#* }"
done
for v in "0x34343433 within 4 of the vendor" "0x38383037 within 4 of the vendor" "0x30303030 within 4 of the vendor" "0x34343438 NOT" "0x3434392F NOT" "0x2F343433 NOT" "0x00000001 NOT" "0x00000000 none"; do
	echo "${v%% *}" >"$tmp/regs/0xff010218"
	ok run read
	ok said "^gates: ${v#* }"
done
for c in "arm train" disarm read dump extra; do
	ok not env OBC_IDB_PIN="$pin" OBC_DEVMEM="$tmp/devmem" TEST_REGS="$tmp/regs" "$sh_bin" "$script" $c >"$tmp/out" 2>&1
	ok said "STOP: OBC_IDB_PIN is set with the eMMC"
done
ok run dump
ok [ "$(wc -l <"$tmp/out")" -eq 355 ]
ok [ "$(sort -u "$tmp/out" | wc -l)" -eq 355 ]
ok said '^pctl 0x490 0x'
ok said '^phy 0x3fc 0x'
ok run extra
ok [ "$(wc -l <"$tmp/out")" -eq 11 ]
ok [ "$(sort -u "$tmp/out" | wc -l)" -eq 11 ]
ok said '^cru 0x20 0x'
ok said '^grf 0x534 0x'
ok not run
ok not run arm
ok not run arm both
ok not run dump x
reap

if [ $# -eq 1 ]; then
	sh "$repo/tools/obc/dram-regs.sh" "$1" "$tmp/model"
	diff_py="python3 -I $repo/tools/obc/dram-regs-diff.py"
	run dump
	python3 -I - "$tmp/out" "$tmp/model/model-666.txt" "$tmp/model/model-333.txt" "$tmp" <<'EOP'
import sys
keys = [tuple(l.split()[:2]) for l in open(sys.argv[1])]
keys = [(b, int(o, 16)) for b, o in keys]
for rate, path in (("666", sys.argv[2]), ("333", sys.argv[3])):
    model = {}
    for line in open(path):
        b, o, v, _ = line.split()
        model[b, int(o, 16)] = int(v, 16)
    with open(f"{sys.argv[4]}/dump-{rate}", "w") as f:
        for k in keys:
            v = model.get(k, 0)
            if rate == "666":
                v = {("pctl", 0xD0): 0x00020053, ("pctl", 0xF4): 0x12F}.get(k, v)
            f.write(f"{k[0]} 0x{k[1]:x} 0x{v:08X}\n")
EOP
	ok $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" >"$tmp/out"
	ok not $diff_py "$tmp/model/model-333.txt" "$tmp/dump-666" >"$tmp/out"
	ok $diff_py "$tmp/model/model-333.txt" "$tmp/dump-666" 333 "$tmp/dump-333" >"$tmp/out"
	sed 's/^pctl 0xd0 .*/pctl 0xd0 0x000200A6/' "$tmp/dump-666" >"$tmp/open-666"
	ok $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/open-666" >"$tmp/out"
	sed 's/^pctl 0xd0 .*/pctl 0xd0 0x00020053/' "$tmp/open-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"
	for key in "pctl 0x100" "pctl 0x194" "msch 0x110" "phy 0x1c0" "phy 0x3ec" "phy 0x24"; do
		sed "s/^$key .*/$key 0x000000A5/" "$tmp/open-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"
	done
	sed '/^phy 0x24 /d' "$tmp/open-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"

	for rate in 333 666; do
		python3 -I - "$tmp/model/model-$rate.txt" >"$tmp/extra-$rate" <<'EOP'
import sys
keys = [("cru", o) for o in (0x20, 0x24, 0x28, 0x2C, 0x30, 0xA0, 0x108)] + [("ddrgrf", o) for o in (0, 4, 0x20)] + [("grf", 0x534)]
model = {(b, int(o, 16)): int(v, 16) for b, o, v, _ in (l.split() for l in open(sys.argv[1]))}
for k in keys:
    print(f"{k[0]} 0x{k[1]:x} 0x{model.get(k, 0) & 0xFFFF:08X}")
EOP
		ok $diff_py "$tmp/model/model-$rate.txt" "$tmp/extra-$rate" extra "$tmp/extra-$rate" >"$tmp/out"
	done
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/extra-666" extra "$tmp/extra-333" >"$tmp/out"
	for key in "cru 0x20" "ddrgrf 0x4" "grf 0x534" "ddrgrf 0x20"; do
		awk -v k="$key" '$1 " " $2 == k { $3 = "0x0000A5A5" } 1' "$tmp/extra-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/extra-666" extra "$tmp/bad" >"$tmp/out"
	done
	sed 1d "$tmp/extra-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/extra-666" extra "$tmp/bad" >"$tmp/out"
fi
echo "$n checks passed"
