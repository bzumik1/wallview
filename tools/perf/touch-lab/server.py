#!/usr/bin/env python3
import json
import os
import random
import shlex
import subprocess
import sys
import threading
import time
from http.server import HTTPServer, SimpleHTTPRequestHandler

HERE = os.path.dirname(os.path.abspath(__file__))
PANEL = sys.argv[1] if len(sys.argv) > 1 else ""
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 8765
OUT = sys.argv[3] if len(sys.argv) > 3 else os.path.join(HERE, "results")
PRESETS = os.environ.get("LAB_PRESETS", "raw stock new new-p0 new-p0-lat8").split()
SSH = ["ssh", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
       "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=8", PANEL]

session = {"id": time.strftime("%Y%m%d-%H%M%S"), "order": []}
REPO = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
SWEEP = os.path.join(REPO, "local", "touchfw-sweep")
sweep = {"busy": False, "result": ""}


def sweep_next():
    try:
        with open(os.path.join(SWEEP, "next.json")) as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def sweep_capture(name, seconds):
    capture = "sweep-%s-finger-%s" % (name, time.strftime("%H%M%S"))
    env = dict(os.environ, WALLVIEW_AGENT="claude.ai touch thread")
    subprocess.run([os.path.join(REPO, "tools", "perf", "panel-touchprobe.sh"), PANEL, str(seconds), capture, "counter200"],
                   capture_output=True, text=True, env=env)
    out = subprocess.run([os.path.join(REPO, "tools", "touchfw", "sweep-summary.py"),
                          os.path.join(REPO, "local", "touchprobe", capture + ".txt"), name + " finger"],
                         capture_output=True, text=True)
    line = (out.stdout or out.stderr).strip()
    with open(os.path.join(SWEEP, "results.txt"), "a") as f:
        f.write(line + "\n")
    nxt = sweep_next()
    nxt["done"] = True
    with open(os.path.join(SWEEP, "next.json"), "w") as f:
        json.dump(nxt, f)
    sweep["result"] = line
    sweep["busy"] = False


def panel(*args):
    if not PANEL:
        return "no panel"
    command = "/tmp/lab/lab-panel.sh " + " ".join(shlex.quote(a) for a in args)
    result = subprocess.run(SSH + [command], capture_output=True, text=True, timeout=30)
    return (result.stdout + result.stderr).strip()


def new_order():
    order = PRESETS[:]
    random.shuffle(order)
    session["order"] = order
    with open(os.path.join(OUT, session["id"] + "-order.json"), "w") as f:
        json.dump({"order": order}, f)


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=HERE, **kwargs)

    def log_message(self, fmt, *args):
        sys.stderr.write(time.strftime("%H:%M:%S ") + fmt % args + "\n")

    def reply(self, data):
        body = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        data = json.loads(self.rfile.read(length) or b"{}")
        if self.path == "/api/start":
            new_order()
            self.reply({"rounds": len(session["order"]), "session": session["id"]})
        elif self.path == "/api/round":
            index = int(data["round"])
            name = session["order"][index]
            status = panel("preset", name)
            panel("mark", f"round {index} start {name}")
            self.reply({"round": index, "label": chr(65 + index), "status": "ok" if status.startswith("preset") else status})
        elif self.path == "/api/task":
            panel("mark", f"round {data['round']} task {data['task']} {data['phase']}")
            self.reply({"ok": True})
        elif self.path == "/api/result":
            index = int(data["round"])
            data["preset"] = session["order"][index]
            panel("mark", f"round {index} end")
            with open(os.path.join(OUT, f"{session['id']}-round{index}.json"), "w") as f:
                json.dump(data, f)
            self.reply({"ok": True})
        elif self.path == "/api/debug":
            with open(os.path.join(OUT, "debug-%s-%s.json" % (data.get("task"), time.strftime("%H%M%S"))), "w") as f:
                json.dump(data, f)
            self.reply({"ok": True})
        elif self.path == "/api/sweep/state":
            nxt = sweep_next()
            self.reply({"ready": bool(nxt.get("name")) and not nxt.get("done") and not sweep["busy"], "busy": sweep["busy"],
                        "label": nxt.get("label", ""), "mode": nxt.get("mode", ""), "done": bool(nxt.get("done"))})
        elif self.path == "/api/sweep/start":
            nxt = sweep_next()
            if sweep["busy"] or not nxt.get("name") or nxt.get("done"):
                self.reply({"ok": False})
            else:
                sweep["busy"] = True
                threading.Thread(target=sweep_capture, args=(nxt["name"], int(nxt.get("seconds", 60))), daemon=True).start()
                self.reply({"ok": True})
        elif self.path == "/api/finish":
            self.reply({"status": panel("finish")})
        else:
            self.send_error(404)


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    print(f"touch lab on port {PORT}, panel {PANEL or 'none'}, results in {OUT}", flush=True)
    HTTPServer(("0.0.0.0", PORT), Handler).serve_forever()
