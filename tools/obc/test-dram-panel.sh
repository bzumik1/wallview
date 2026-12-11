#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
script=$repo/tools/obc/dram-666.sh
sh_bin=${TEST_SH:-sh}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
n=0

cat >"$tmp/devmem" <<'EOS'
#!/bin/sh
f=$TEST_REGS/$1
[ $# -eq 2 ] || { echo "$*" >>"$TEST_REGS/written"; exit 1; }
if [ -e "$f" ]; then
	cat "$f"
else
	echo 0x00000000
fi
EOS
chmod +x "$tmp/devmem"
r=$tmp/root
regs=$tmp/regs

rate() {
	echo "       dpll                          0       0        0        $1  0          0     50000      Y" >"$r/sys/kernel/debug/clk/clk_summary"
}

setup() {
	rm -rf "$regs" "$r"
	mkdir -p "$regs" "$r/proc" "$r/sys/kernel/debug/clk" "$r/sys/class/regulator/regulator.3"
	echo "300.10 900.00" >"$r/proc/uptime"
	echo vdd_log >"$r/sys/class/regulator/regulator.3/name"
	echo 1125000 >"$r/sys/class/regulator/regulator.3/microvolts"
	echo 0x10006AA1 >"$regs/0xff010208"
	echo 0x20000001 >"$regs/0xff01020c"
}

start_666() {
	setup
	rate 1332000000
	echo 0x57422832 >"$regs/0xff010210"
	echo 0x57444D02 >"$regs/0xff010214"
	echo 0x34343433 >"$regs/0xff010218"
	echo 0x00550000 >"$regs/0xff2b00b4"
}

start_333() {
	setup
	rate 664000000
	echo 0x00000008 >"$regs/0xff2b00b4"
}

run() {
	TEST_REGS=$regs OBC_DEVMEM=$tmp/devmem OBC_ROOT=$r "$sh_bin" "$script" "$@" >"$tmp/out" 2>&1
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
said() { grep -q -- "$1" "$tmp/out"; }

start_666
ok run read
ok said '^start: power-on class$'
ok said '^vdd_log in the TPL: before 1000000 uV, after 1125000 uV$'
ok said '^dpll 1332000000$'
ok run read 666
ok said '^PASS: a 666 MHz start$'
ok not run read 333
ok said '^BAD  a power-on start at 333 MHz$'
ok said '^BAD  dpll'

refuse_666() {
	ok run read
	ok not run read 666
	ok said "^BAD  $1"
	ok not said PASS
}

start_666; echo 0x00000008 >"$regs/0xff2b00b4"; refuse_666 "reset causes"
start_666; echo 0x57565401 >"$regs/0xff01021c"; refuse_666 "try counter"
start_666; echo 0x57444D01 >"$regs/0xff010214"; refuse_666 "result"
start_666; rm "$regs/0xff010214"; refuse_666 "result"
start_666; echo 0x34343439 >"$regs/0xff010218"; refuse_666 "gates"
start_666; rm "$regs/0xff010218"; refuse_666 "gates"
start_666; rate 664000000; refuse_666 "dpll"
start_666; : >"$r/sys/kernel/debug/clk/clk_summary"; refuse_666 "dpll"
start_666; echo 0x20000003 >"$regs/0xff01020c"; refuse_666 "geometry"
start_666; echo 0x00006AA1 >"$regs/0xff010208"; refuse_666 "geometry"
for v in 0x57422831 0x57422845 0x574228FF 0x00000032 0x57440032 0x00000000; do
	start_666
	echo "$v" >"$regs/0xff010210"
	refuse_666 "vdd_log in the TPL"
done
for v in 0x57423232 0x57424444; do
	start_666
	echo "$v" >"$regs/0xff010210"
	ok run read 666
done

start_333
ok run read 333
ok said '^start: SoC reset 8$'
ok said '^PASS: a 333 MHz start$'
echo 0x57444D02 >"$regs/0xff010214"
ok run read 333
ok said '^result: trained at 666 MHz'
ok not run read 666
rate 1332000000
ok not run read 333
start_333; echo 0x57565402 >"$regs/0xff01021c"; ok not run read 333

setup
rate 664000000
for v in "0x00000000 no 666 MHz start" "0x57444D01 the 666 MHz start stopped" "0x57444D02 trained at 666" "0x57444D03 sdram_init failed" "0x57444D04 another geometry" "0x57444D05 the data test failed" "0x57444D14 vdd_log not read" "0x57444DFF unknown"; do
	echo "${v%% *}" >"$regs/0xff010214"
	ok run read
	ok said "^result: ${v#* }"
done
for v in "0x00000000 none" "0x5742FFFF before not read, after not read" "0x574228FF before 1000000 uV, after not read" "0x57422828 before 1000000 uV, after 1000000 uV" "0xA5A5A5A5 unknown"; do
	echo "${v%% *}" >"$regs/0xff010210"
	ok run read
	ok said "^vdd_log in the TPL: ${v#* }$"
done
for v in "0x34343433 within 4 of the vendor" "0x38383037 within 4 of the vendor" "0x30303030 within 4 of the vendor" "0x34343438 NOT" "0x3434392F NOT" "0x2F343433 NOT" "0x00000001 NOT" "0x00000000 none"; do
	echo "${v%% *}" >"$regs/0xff010218"
	ok run read
	ok said "^gates: ${v#* }"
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
ok not run arm full
ok not run read 800
ok not run read 666 x
ok not run dump x
ok [ ! -e "$regs/written" ]

diff_py="python3 -I $repo/tools/obc/dram-regs-diff.py"

dll_rule() {
	for v in "0x3e4 0x00000004" "0x3e4 0x00000005" "0x3e4 0x00000006" "0x3e8 0x00000060"; do
		sed "s/^phy ${v% *} .*/phy $v/" "$3" >"$tmp/dll"
		ok $diff_py "$1" "$2" 666 "$tmp/dll" >"$tmp/out"
		ok said "^allowed  phy ${v% *}: ${v#* }, vendor "
		ok not said '^BAD'
	done
	for v in "0x3e4 0x00000000" "0x3e4 0x00000001" "0x3e4 0x00000003" "0x3e4 0x00000007" "0x3e4 0x00000060" "0x3e4 0x00000105" \
		"0x3e8 0x00000000" "0x3e8 0x00000040" "0x3e8 0x00000005" "0x3e8 0x00000061" "0x3e8 0x00000160"; do
		sed "s/^phy ${v% *} .*/phy $v/" "$3" >"$tmp/dll"
		ok not $diff_py "$1" "$2" 666 "$tmp/dll" >"$tmp/out"
		ok said "^BAD  phy ${v% *}: ${v#* }, vendor "
		ok [ "$(grep -c '^BAD' "$tmp/out")" -eq 1 ]
	done
}

echo "pctl 0x100 0x00000001 0xFFFFFFFF" >"$tmp/small-model"
printf 'pctl 0x100 0x00000001\nphy 0x3e4 0x00000005\nphy 0x3e8 0x00000060\n' >"$tmp/small-vendor"
dll_rule "$tmp/small-model" "$tmp/small-vendor" "$tmp/small-vendor"
printf 'pctl 0x100 0x00000001\nphy 0x3e4 0x00000000\nphy 0x3e8 0x00000040\n' >"$tmp/small-open"
ok $diff_py "$tmp/small-model" "$tmp/small-vendor" 333 "$tmp/small-open" >"$tmp/out"
ok said '^reported  phy 0x3e4: 0x00000000, vendor 0x00000005: DLL status, not counted at 333 MHz$'
ok said '^reported  phy 0x3e8: 0x00000040, vendor 0x00000060: DLL status, not counted at 333 MHz$'
ok not $diff_py "$tmp/small-model" "$tmp/small-vendor" 666 "$tmp/small-open" >"$tmp/out"

if [ $# -eq 1 ]; then
	sh "$repo/tools/obc/dram-regs.sh" "$1" "$tmp/model"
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
                v = {("pctl", 0xD0): 0x00020053, ("pctl", 0xD4): 0x00020000, ("pctl", 0xF4): 0x12F, ("phy", 0x3E4): 0x5, ("phy", 0x3E8): 0x60}.get(k, v)
            f.write(f"{k[0]} 0x{k[1]:x} 0x{v:08X}\n")
EOP
	ok $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" >"$tmp/out"
	ok not $diff_py "$tmp/model/model-333.txt" "$tmp/dump-666" >"$tmp/out"
	ok $diff_py "$tmp/model/model-333.txt" "$tmp/dump-666" 333 "$tmp/dump-333" >"$tmp/out"
	sed 's/^pctl 0xd0 .*/pctl 0xd0 0x000200A6/; s/^pctl 0xd4 .*/pctl 0xd4 0x00440000/' "$tmp/dump-666" >"$tmp/open-666"
	ok $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/open-666" >"$tmp/out"
	for v in "0xd0 0x00020053" "0xd4 0x00020000"; do
		sed "s/^pctl ${v% *} .*/pctl $v/" "$tmp/open-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"
	done
	for key in "pctl 0x100" "pctl 0x194" "msch 0x110" "phy 0x1c0" "phy 0x3ec" "phy 0x24"; do
		sed "s/^$key .*/$key 0x000000A5/" "$tmp/open-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"
	done
	dll_rule "$tmp/model/model-666.txt" "$tmp/dump-666" "$tmp/open-666"
	for key in "phy 0x3e4" "phy 0x3e8"; do
		sed "s/^$key .*/$key 0x000000A5/" "$tmp/dump-333" >"$tmp/reported"
		ok $diff_py "$tmp/model/model-333.txt" "$tmp/dump-666" 333 "$tmp/reported" >"$tmp/out"
		ok said "^reported  $key: 0x000000A5, vendor 0x000000[06][05]: DLL status, not counted at 333 MHz$"
	done
	sed 's/^msch 0x1000 .*/msch 0x1000 0x000000FF/' "$tmp/open-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/dump-666" 666 "$tmp/bad" >"$tmp/out"
	ok said '^BAD  msch 0x1000: '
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
	sed 's/^grf 0x534 .*/grf 0x534 0x00003FFF/' "$tmp/extra-666" >"$tmp/vendor-extra"
	ok $diff_py "$tmp/model/model-666.txt" "$tmp/vendor-extra" extra "$tmp/extra-666" >"$tmp/out"
	ok said "^allowed  grf 0x534: 0x0000 in bits 0x3FFF, vendor 0x3FFF: "
	ok said '^extra read-out: 11 registers, 0 bad$'
	for v in 0x3FFF 0x0001 0x2000 0x4000 0x8000; do
		sed "s/^grf 0x534 .*/grf 0x534 0x0000${v#0x}/" "$tmp/extra-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/vendor-extra" extra "$tmp/bad" >"$tmp/out"
		ok said '^BAD  grf 0x534: '
	done
	for key in "cru 0x2c" "cru 0x30" "ddrgrf 0x0"; do
		awk -v k="$key" '$1 " " $2 == k { $3 = "0x00005A5A" } 1' "$tmp/extra-666" >"$tmp/bad"
		ok not $diff_py "$tmp/model/model-666.txt" "$tmp/vendor-extra" extra "$tmp/bad" >"$tmp/out"
	done
	sed '/^grf 0x534 /d' "$tmp/extra-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/bad" extra "$tmp/bad" >"$tmp/out"
	sed 1d "$tmp/extra-666" >"$tmp/bad"
	ok not $diff_py "$tmp/model/model-666.txt" "$tmp/extra-666" extra "$tmp/bad" >"$tmp/out"
fi
echo "$n checks passed"
