import re
import shlex
import sys

DANGEROUS = {
    "reboot", "poweroff", "halt", "shutdown", "init", "telinit", "systemctl", "wallview-boot", "rmmod", "insmod",
    "modprobe", "ip", "ifconfig", "ifup", "ifdown", "route", "iw", "iwconfig", "wpa_cli", "wpa_supplicant", "udhcpc",
    "dhclient", "wget", "curl", "nc", "netcat", "ssh", "scp", "mount", "umount", "swapoff", "mkfs", "dd", "sudo", "su",
    "doas", "killall", "pkill", "chroot", "nsenter", "unshare", "sysctl", "hwclock", "flash_erase", "eval",
}
HARMLESS = {
    "echo", "printf", "read", "set", "shift", "return", "exit", "break", "continue", "wait", "sleep", "trap", "true",
    "false", ":", "[", "test", "cat", "grep", "tr", "awk", "sed", "cut", "ls", "sort", "date", "df", "sha256sum",
    "pidof", "ps", "mkdir", "mv", "rm", "cp", "tee", "kill", "setsid", "sh",
}
WRAPPERS = {"setsid", "limited", "untrapped", "exec"}
OPENERS = {"if", "then", "else", "elif", "do", "while", "until", "{", "}", "(", ")", ";", "&&", "||", "|", "&"}
STOPS = {"(", ")", ";", "&&", "||", "|", "&"}
CLOSERS = {"fi", "done"}
ROOTS = ("$R/", "$D/", "$D.", "$LOG", "$LOCK", "$DRV/", "$BIN", "/dev/null")


class Checker:
    def __init__(self, path):
        self.path = path
        self.text = open(path).read()
        self.lines = self.text.splitlines()
        self.functions = set(re.findall(r"^([A-Za-z_][A-Za-z0-9_]*)\(\) \{", self.text, re.M))
        self.rooted_vars = self.find_rooted_vars()
        self.subs = {}
        self.problems = []

    def find_rooted_vars(self):
        values = {}
        for m in re.finditer(r"(?:^|[\s;])([A-Za-z_][A-Za-z0-9_]*)=(\S*)", self.text):
            values.setdefault(m.group(1), []).append(m.group(2).strip('"'))
        return {k for k, vs in values.items() if vs and all(v.startswith(ROOTS) for v in vs)}

    def problem(self, n, msg):
        self.problems.append("%s:%d: %s" % (self.path, n, msg))

    def rooted(self, arg):
        if arg.startswith(ROOTS) or arg.startswith("-"):
            return True
        m = re.match(r"^\$\{?([A-Za-z_][A-Za-z0-9_]*)\}?", arg)
        return bool(m) and m.group(1) in self.rooted_vars

    def flatten(self, text, n):
        out, i = [], 0
        while i < len(text):
            if text.startswith("$((", i):
                j, depth = i + 3, 2
                while j < len(text) and depth:
                    depth += {"(": 1, ")": -1}.get(text[j], 0)
                    j += 1
                inner = text[i + 3:j - 2]
                self.flatten(inner, n)
                out.append("0")
                i = j
            elif text.startswith("$(", i):
                j, depth = i + 2, 1
                while j < len(text) and depth:
                    depth += {"(": 1, ")": -1}.get(text[j], 0)
                    j += 1
                inner = text[i + 2:j - 1]
                key = "@SUB%d@" % len(self.subs)
                self.subs[key] = inner
                self.check_text(inner, n)
                out.append(key)
                i = j
            else:
                out.append(text[i])
                i += 1
        return "".join(out)

    def tokens(self, text):
        text = re.sub(r"\d*>&\d", " ", text)
        text = re.sub(r"(?<![\w$])\d+(>>?|<)", r"\1", text)
        lex = shlex.shlex(text, posix=True, punctuation_chars=";&|()<>")
        lex.whitespace_split = True
        lex.commenters = ""
        try:
            return list(lex)
        except ValueError:
            self.problem(0, "cannot tokenize: %s" % text)
            return []

    def check_text(self, text, n, state=None):
        flat = self.flatten(text, n)
        toks = self.tokens(flat)
        state = state if state is not None else {"case": [], "expect": True}
        i = 0
        while i < len(toks):
            t = toks[i]
            mode = state["case"][-1] if state["case"] else None
            if t == "case":
                state["case"].append("header")
                i += 1
                continue
            if mode == "header":
                if t == "in":
                    state["case"][-1] = "pattern"
                i += 1
                continue
            if mode == "pattern":
                if t == "esac":
                    state["case"].pop()
                elif t == ")":
                    state["case"][-1] = "body"
                    state["expect"] = True
                i += 1
                continue
            if mode == "body" and t == ";;":
                state["case"][-1] = "pattern"
                i += 1
                continue
            if mode == "body" and t == "esac":
                state["case"].pop()
                i += 1
                continue
            if t == "for":
                while i < len(toks) and toks[i] != "do":
                    i += 1
                state["expect"] = True
                i += 1
                continue
            if t in STOPS or (state["expect"] and (t in OPENERS or t == "!")):
                state["expect"] = True
                i += 1
                continue
            if t in CLOSERS:
                i += 1
                continue
            if t in (">", ">>"):
                target = toks[i + 1] if i + 1 < len(toks) else ""
                if not self.rooted(target):
                    self.problem(n, "write outside the test root: %s %s" % (t, target))
                i += 2
                continue
            if t == "<":
                i += 2
                continue
            if state["expect"]:
                if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", t):
                    i += 1
                    continue
                args = []
                for a in toks[i + 1:]:
                    if a in STOPS or a in (">", ">>", "<", ";;"):
                        break
                    args.append(a)
                self.check_command(n, t, args)
                state["expect"] = False
            i += 1
        return state

    def check_command(self, n, cmd, args):
        if cmd.startswith("$R/") or cmd == "$BIN" or cmd == "$@":
            return
        base = cmd.rsplit("/", 1)[-1]
        if base in DANGEROUS or cmd.startswith("/"):
            self.problem(n, "system command by bare name or absolute path: %s" % cmd)
            return
        if cmd in WRAPPERS:
            inner = args[1:] if cmd == "limited" else args
            if inner:
                self.check_command(n, inner[0], inner[1:])
            return
        if cmd in self.functions:
            return
        if cmd not in HARMLESS:
            self.problem(n, "command not on the allowlist: %s" % cmd)
            return
        if cmd == "kill":
            self.check_kill(n, args)
        elif cmd in ("rm", "mv", "cp", "mkdir", "tee"):
            for a in args:
                if not self.rooted(a):
                    self.problem(n, "%s outside the test root: %s" % (cmd, a))
        elif cmd == "sed" and any(a.startswith("-i") for a in args):
            self.problem(n, "sed -i in the guard")
        elif cmd == "sh":
            if args[:1] == ["-c"] and len(args) > 1:
                self.check_text(args[1], n)
            elif not args or not args[0].startswith("$D/"):
                self.problem(n, "sh with an unexpected argument: %s" % " ".join(args))

    def check_kill(self, n, args):
        if args[:1] == ["-0"]:
            return
        if args[:1] != ["-KILL"] or len(args) != 2:
            self.problem(n, "kill in an unexpected form: kill %s" % " ".join(args))
            return
        target = args[1]
        if target in ("$lm_pid", "$rt_pid"):
            return
        m = re.match(r'^cat "?\$D/([^"]+)"?$', self.subs.get(target, ""))
        if not m:
            self.problem(n, "kill of a pid that is neither the guard's own child nor a checked pid file: %s" % target)
            return
        window = "\n".join(self.lines[max(0, n - 4):n])
        if not re.search(r'ours "\$\(cat "\$D/%s"\)"' % re.escape(m.group(1)), window):
            self.problem(n, "kill of $D/%s without an ours check just before" % m.group(1))

    def run(self):
        state = {"case": [], "expect": True}
        for n, line in enumerate(self.lines, 1):
            s = line.strip()
            if not s or s.startswith("#!"):
                continue
            if re.match(r"^[A-Za-z_][A-Za-z0-9_]*\(\) \{$", s):
                state["expect"] = True
                continue
            state["expect"] = True
            self.check_text(s, n, state)
        for var in ("D", "BIN", "LOG", "LOCK", "DRV", "MARK", "RUNDIR"):
            if var not in self.rooted_vars:
                self.problems.append("%s: path variable %s is not rooted at $R" % (self.path, var))
        if 'R=${ROOT:-}' not in self.text or ".cstfw-rec-test-root" not in self.text:
            self.problems.append("%s: no test-root check (ROOT must point to a marked test root)" % self.path)
        return self.problems


def main():
    problems = Checker(sys.argv[1]).run()
    for p in problems:
        print(p)
    print("guard command check: %d problems" % len(problems))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
