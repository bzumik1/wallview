import sys

MUTANTS = {
    "m01-d10e-for-d10d": [("mode == 1 ? 0x0d : 0x0a", "mode == 1 ? 0x0e : 0x0a")],
    "m02-quiet-20ms": [("#define QUIET_NS 60000000ull", "#define QUIET_NS 20000000ull")],
    "m03-restore-without-quiet": [("rec_reset(&q, QUIET_NS)", "rec_reset(&q, 0)"),
                                  ("    pause_until(q.release + REPORT_MIN_NS);\n", "")],
    "m04-no-pause-after-suspect": [("#define SUSPECT_PAUSE_NS 100000000ull", "#define SUSPECT_PAUSE_NS 0ull")],
    "m05-continue-after-restart": [("uint32_t ref = r->have_last ? r->last : 0, c = 0;", "uint32_t ref = 0, c = 0;")],
    "m06-no-restore-on-exit": [("return rec_restore() ? 4 : r.rc;", "return r.rc;")],
    "m07-boot-byte": [("    r.last = c;\n    r.have_last = 1;\n",
                       "    r.last = c;\n    r.have_last = 1;\n    wr((const uint8_t *)\"\\xa0\\x01\\xaa\", 3);\n")],
    "m08-count-ignored": [("r->dumps < maxd", "r->dumps < maxd + 1000000")],
    "m09-snapshot-without-detour": [("if (rec_first_offer(r, 0x0a, 1) || rec_snapshot(r) || sched == S4)",
                                     "if (rec_snapshot(r) || sched == S4)")],
    "m10-shift-is-framing": [("#define SHIFT1 1", "#define SHIFT1 -1")],
    "m11-frame4-from-c4": [("#define FRAME4_COUNTER 5", "#define FRAME4_COUNTER 4")],
    "m12-no-eaten-detection": [("cls > 0 && shift >= 0 ? cls : 0", "mode"), ("*actual = cls;", "*actual = mode;")],
}


GUARD_MUTANTS = {
    "g1-no-deadman-check": ("t_nodeadman", [(
        '\tif ! ours "$(cat "$D/deadman.pid")"; then\n\t\tlog "dead-man not running"\n'
        '\t\tfinish "refused: dead-man did not start"\n\t\texit 2\n\tfi\n', "")]),
    "g2-no-pause": ("t_normal", [("SETTLE=1\n", "SETTLE=0\n")]),
    "g3-end-sequence-ignores-state": ("t_idempotent", [("\tbound && return 0\n", ""),
                                                        ("\tif ! bound; then\n\t\ti=0", "\tif true; then\n\t\ti=0")]),
    "g4-no-recheck-after-lock": ("t_changed", [('\t[ -e "$MARK" ] && why="failed-flash marker appeared"\n', "")]),
    "g5-force-always": ("t_bindfail", [('\t\t"$R/usr/sbin/wallview-boot" reboot "touch recording guard: driver not bound"\n',
                                         '\t\t"$R/usr/sbin/wallview-boot" reboot --force "touch recording guard: driver not bound"\n')]),
    "g6-reboot-despite-health-off": ("t_healthoff", [(
        '\tif [ -e "$R/data/wallview/health-off" ] || [ -e "$R/run/wallview/health-off-persistent" ]; then\n'
        '\t\tfinish "fail driver not bound, no reboot: health-off is set"',
        '\tif false; then\n\t\tfinish "fail driver not bound, no reboot: health-off is set"')]),
    "g7-stale-directory-accepted": ("t_stale", [('\tif [ "$files" != "batch cstfw-rec cstfw-rec.sh " ]; then',
                                                 '\tif false; then')]),
    "g8-exit-status-clobbered": ("t_stops", [('\trt_rc=$?\n\trm -f "$D/tool.pid"\n\tsleep "$SETTLE"\n\treturn "$rt_rc"',
                                              '\trc=$?\n\trm -f "$D/tool.pid"\n\tsleep "$SETTLE"\n\treturn "$rc"')]),
}


CHECKER_MUTANTS = {
    "c01-bare-reboot": [('"$R/sbin/reboot" -f', "reboot -f")],
    "c02-bare-wallview-boot": [('\t\t"$R/usr/sbin/wallview-boot" reboot "touch recording guard: driver not bound"\n\t\trc=$?',
                                '\t\twallview-boot reboot "touch recording guard: driver not bound"\n\t\trc=$?')],
    "c03-absolute-reboot": [('"$R/sbin/reboot" -f', "/sbin/reboot -f")],
    "c04-write-to-sys": [('echo 1-005a >"$DRV/unbind"', "echo 1-005a >/sys/bus/i2c/drivers/Hynitron-TS/unbind")],
    "c05-unrooted-driver-path": [("DRV=$R/sys/bus/i2c/drivers/Hynitron-TS", "DRV=/sys/bus/i2c/drivers/Hynitron-TS")],
    "c06-kill-without-ours": [('if [ -s "$D/tool.pid" ] && ours "$(cat "$D/tool.pid")"; then', 'if [ -s "$D/tool.pid" ]; then')],
    "c07-kill-literal-pid": [('\tsleep "$SETTLE"\n\tENDNOTE="recovered"', '\tkill -KILL 1\n\tsleep "$SETTLE"\n\tENDNOTE="recovered"')],
    "c08-poweroff": [('\t\tlog "wallview-boot has no reboot subcommand"\n',
                      '\t\tlog "wallview-boot has no reboot subcommand"\n\t\tpoweroff\n')],
    "c09-network": [('\tlog "driver unbound"\n', '\tlog "driver unbound"\n\tip link set wlan0 down\n')],
    "c10-no-test-root-check": [('\t[ -e "$R/.cstfw-rec-test-root" ] || { echo "ROOT is not a marked test root" >&2; exit 2; }\n', "")],
    "c11-eval": [('\tlog "driver unbound"\n', '\tlog "driver unbound"\n\teval "$MODE"\n')],
    "c12-rm-outside-root": [('\t\trm -rf "$LOCK"\n', "\t\trm -rf /tmp/wallview-panel.lock\n")],
    "c13-reboot-inside-sh-c": [("limited \"$SHORT\" sh -c \"echo 1-005a > '$DRV/bind'\"", 'limited "$SHORT" sh -c "reboot"')],
    "c14-reboot-in-substitution": [('\tlog "driver unbound"\n', '\tlog "driver unbound $(halt)"\n')],
}


def checker_selftest(guard):
    import os
    import subprocess
    import tempfile
    here = os.path.dirname(os.path.abspath(__file__))
    checker = os.path.join(here, "check_guard_commands.py")
    text = open(guard).read()
    survivors = 0
    for name in sorted(CHECKER_MUTANTS):
        mutated = text
        for old, new in CHECKER_MUTANTS[name]:
            if mutated.count(old) != 1:
                print("checker mutant %s: pattern found %d times" % (name, mutated.count(old)))
                survivors += 1
                break
            mutated = mutated.replace(old, new)
        else:
            with tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False) as f:
                f.write(mutated)
            rc = subprocess.run([sys.executable, "-I", "-B", checker, f.name], capture_output=True, text=True).returncode
            os.unlink(f.name)
            if rc == 0:
                survivors += 1
                print("checker mutant %s: NOT detected" % name)
    print("checker self-test: %d/%d planted commands detected" % (len(CHECKER_MUTANTS) - survivors, len(CHECKER_MUTANTS)))
    return 1 if survivors else 0


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "checker-selftest":
        return checker_selftest(sys.argv[2])
    if len(sys.argv) == 2 and sys.argv[1] == "list":
        print("\n".join(sorted(MUTANTS)))
        return 0
    if len(sys.argv) == 2 and sys.argv[1] == "list-guard":
        for k in sorted(GUARD_MUTANTS):
            print(k, GUARD_MUTANTS[k][0])
        return 0
    name, src, dst = sys.argv[1:4]
    text = open(src).read()
    table = GUARD_MUTANTS[name][1] if name in GUARD_MUTANTS else MUTANTS[name]
    for old, new in table:
        if text.count(old) != 1:
            print("mutant %s: pattern found %d times: %r" % (name, text.count(old), old), file=sys.stderr)
            return 2
        text = text.replace(old, new)
    open(dst, "w").write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
