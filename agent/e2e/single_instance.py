import base64
import os
import signal
import socket
import subprocess
import sys
import time

AGENT = sys.argv[1]
LOG = os.path.join(sys.argv[2], "agent.log")
SOCKET = "/run/wallview/agent/agent.sock"
TIMEOUT = 30


def start_agent():
    with open(LOG, "a") as log:
        return subprocess.Popen([AGENT], stdout=log, stderr=subprocess.STDOUT)


def serving():
    try:
        socket.create_connection(("127.0.0.1", 6053), timeout=1).close()
    except OSError:
        return False
    return os.path.exists(SOCKET)


def wait_until_serving():
    deadline = time.time() + TIMEOUT
    while time.time() < deadline:
        if serving():
            return True
        time.sleep(0.2)
    return False


def socket_identity():
    try:
        status = os.stat(SOCKET)
    except FileNotFoundError:
        return None
    return status.st_ino, status.st_mtime_ns


def wait_for_new_socket(old):
    deadline = time.time() + TIMEOUT
    while time.time() < deadline:
        identity = socket_identity()
        if identity not in (None, old) and serving():
            return True
        time.sleep(0.2)
    return False


def run(*arguments):
    return subprocess.run([AGENT, *arguments], capture_output=True, text=True, timeout=TIMEOUT)


def main():
    results = []

    def check(name, ok):
        results.append((name, ok))

    with open("/data/wallview/api.key", "xb") as file:
        os.fchmod(file.fileno(), 0o600)
        file.write(base64.b64encode(os.urandom(32)))
    first = start_agent()
    check("the first agent serves", wait_until_serving())
    identity = socket_identity()

    help_run = run("--help")
    check("--help prints the usage and exits 0", help_run.returncode == 0 and help_run.stdout.startswith("usage: wallview-agent") and help_run.stderr == "")
    version_run = run("--version")
    check("--version prints the version and exits 0", version_run.returncode == 0 and version_run.stdout.startswith("wallview-agent ") and version_run.stderr == "")
    unknown_run = run("--no-such-option")
    check("an unknown argument prints the usage to stderr and exits non-zero", unknown_run.returncode != 0 and unknown_run.stdout == "" and "--no-such-option" in unknown_run.stderr and "usage: wallview-agent" in unknown_run.stderr)
    versions_run = run("compare-versions", "2026.12.2", "2026.12.1")
    check("compare-versions works next to the running agent", versions_run.returncode == 0 and versions_run.stdout.strip() == "gt")
    redact_run = subprocess.run([AGENT, "redact"], input="hello\n", capture_output=True, text=True, timeout=TIMEOUT)
    check("redact works next to the running agent", redact_run.returncode == 0 and redact_run.stdout.strip() == "hello")
    check("none of them touched the running agent", first.poll() is None and socket_identity() == identity and serving())

    second = run()
    check("a second agent refuses with a message and a non-zero exit", second.returncode != 0 and "already running" in second.stdout + second.stderr)
    check("the refused agent left the socket and the running agent alone", first.poll() is None and socket_identity() == identity and serving())

    first.send_signal(signal.SIGKILL)
    first.wait(TIMEOUT)
    third = start_agent()
    check("an agent starts at once after the first one was killed and makes its own socket", wait_for_new_socket(identity) and third.poll() is None)
    refused_again = run()
    check("the restarted agent holds the lock", refused_again.returncode != 0 and third.poll() is None and serving())

    third.send_signal(signal.SIGTERM)
    third.wait(TIMEOUT)
    fourth = start_agent()
    check("an agent starts after a normal stop", wait_until_serving() and fourth.poll() is None)
    fourth.send_signal(signal.SIGKILL)
    fourth.wait(TIMEOUT)

    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()
