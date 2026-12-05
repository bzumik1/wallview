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
    "m13-mode-retry-without-pause": [('        printf("K %llu d1%02x ERR\\n", (unsigned long long)t, code);\n'
                                      '        if (rec_suspect(r, "nack"))\n            return -1;\n',
                                      '        printf("K %llu d1%02x ERR\\n", (unsigned long long)t, code);\n')],
    "m14-restore-accepts-any-counter": [("|| !good || c[i] >= 200 || (!i && c[i] > RESTORE_FIRST_MAX) ||\n",
                                         "|| !good ||\n")],
    "m15-restore-accepts-stopped-counter": [(" ||\n            (i && c[i] < c[i - 1] + 5))", ")")],
    "m16-signals-not-ignored": [("    memset(&r, 0, sizeof(r));\n    ignore_signals();", "    memset(&r, 0, sizeof(r));")],
    "m17-restore-status-ignored": [("    return rec_restore() ? 4 : r.rc;", "    rec_restore();\n    return r.rc;")],
    "m18-no-restore-after-notapp": [("        return rec_restore() ? 4 : 3;", "        return 3;")],
    "m20-k1-start-retry-without-silence": [("            quiet_for(SUSPECT_PAUSE_NS);\n    if (!ok) {", "            sleep_ms(2);\n    if (!ok) {"),
                                            ("    if (quiet_after_error)\n        quiet_for(SUSPECT_PAUSE_NS);\n", "")],
    "m21-k2-restore-reads-on-schedule": [("    if (quiet_after_error)\n        quiet_for(SUSPECT_PAUSE_NS);\n", ""),
                                          ("    for (int i = 0; ok && i < 3; i++) {", "    for (int i = 0; i < 3; i++) {")],
    "m22-k3-mode-command-without-int-check": [("        pause_until(quiet_until);\n        if (r->dump && !wait_level(0, now_ns() + STUCK_NS)) {\n            r->rc = 6;",
                                               "        pause_until(quiet_until);\n        if (0) {\n            r->rc = 6;")],
    "m23-k4-restarted-counter-accepted": [("|| !ok || c <= ref) {", "|| !ok || c < ref) {")],
    "m24-k4-suspect-read-into-offer": [("    if (r->dump && !wait_level(0, now_ns() + STUCK_NS)) {\n        r->rc = 8;",
                                        "    if (0) {\n        r->rc = 8;")],
    "m25-restore-without-release-pulse": [("    else if (!seen)\n        ok = 0;", "")],
    "m26-restore-accepts-high-start": [(" || (!i && c[i] > RESTORE_FIRST_MAX)", "")],
    "m27-t2-no-retry-on-reset-line": [("    for (int i = 0; i < 3; i++) {\n        if (ioctl(reset_fd, GPIOHANDLE_SET_LINE_VALUES_IOCTL, &v) == 0)",
                                       "    for (int i = 0; i < 1; i++) {\n        if (ioctl(reset_fd, GPIOHANDLE_SET_LINE_VALUES_IOCTL, &v) == 0)")],
    "m28-no-silence-after-counter-restart": [("    if (!*ok || (have_prev_counter && *c < prev_counter))", "    if (!*ok)")],
    "m19-reset-pulse-0ms": [("    sleep_ms(10);\n    if (line_set(1))\n        return -1;\n    *at = now_ns();",
                             "    if (line_set(1))\n        return -1;\n    *at = now_ns();")],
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
    "g9-restore-failures-ignored": ("t_restorefail", [(
        '\t\t\t\t[ "$r" -lt 3 ] || { stop="restore failed three times"; break 2; }\n', "")]),
    "g10-no-tool-pid": ("t_livetool", [('\techo "$rt_pid" >"$D/tool.pid"\n', "")]),
    "g11-release-any-owner": ("t_lockowner", [(
        '\tif [ "$(cat "$LOCK/owner" 2>/dev/null)" = "$(cat "$D/owner" 2>/dev/null)" ] ||\n'
        '\t\t{ [ ! -e "$D/owner" ] && [ -n "${TOKEN:-}" ] && [ "$(cat "$LOCK/run" 2>/dev/null)" = "$TOKEN" ]; }; then', "\tif true; then")]),
    "g20-removed-open-run-keeps-lock": ("t_removed_open", [(
        ' ||\n\t\t{ [ ! -e "$D/owner" ] && [ -n "${TOKEN:-}" ] && [ "$(cat "$LOCK/run" 2>/dev/null)" = "$TOKEN" ]; }', "")]),
    "g12-ok-without-device": ("t_nodev", [('\tif [ "$dev" = yes ]; then', "\tif true; then")]),
    "g13-abort-ignored": ("t_abort", [('\t\t[ -e "$D/abort" ] && { stop="abort requested"; break; }\n', "")]),
    "g14-odd-rc-counted-good": ("t_badrc", [("\t\t\t\t*)\n\t\t\t\t\todd=", "\t\t\t\t6 | 7)\n\t\t\t\t\todd=")]),
    "g15-s35-inherits-ignored-term": ("t_s35", [('untrapped "$R/etc/init.d/S35wallview-touch" start',
                                                  '"$R/etc/init.d/S35wallview-touch" start')]),
    "g16-recover-ignores-lock": ("t_recover_later", [(
        '\telif [ "$(cat "$LOCK/owner" 2>/dev/null)" != "$(cat "$D/owner")" ]; then\n'
        '\t\techo "refused: lock held by $(cat "$LOCK/owner" 2>/dev/null)" >&2\n'
        '\t\tlog "recover refused: lock held by another owner"\n\t\texit 75\n', "")]),
    "g17-lock-owner-not-unique": ("t_recover_later", [('\tOWNER="$3 · $ID"\n', "\tOWNER=$3\n")]),
    "g19-deadman-ignores-run-token": ("t_removed_run", [('!= "$ID" ] && [ "$(cat "$LOCK/run" 2>/dev/null)" = "$TOKEN" ]', '!= "$ID" ]')]),
    "g18-deadman-inherits-ignored-term": ("t_livetool", [('\t\ttrap - HUP INT TERM PIPE\n\t\texec setsid sh "$D/cstfw-rec.sh" deadman',
                                                          '\t\texec setsid sh "$D/cstfw-rec.sh" deadman')]),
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
    "c15-exec-other-command": [('\t\texec "$@"\n', '\t\texec reboot -f\n')],
    "c17-exec-dead-man-replaced": [('\t\texec setsid sh "$D/cstfw-rec.sh" deadman "$ID" "$TOKEN"\n', '\t\texec setsid poweroff\n')],
    "c16-reboot-through-untrapped": [('\tlog "driver unbound"\n', '\tlog "driver unbound"\n\tuntrapped reboot -f\n')],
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
