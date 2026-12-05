import sys, statistics
def read(path):
    rows = []
    try:
        for line in open(path):
            parts = line.split()
            if len(parts) >= 3 and parts[0].isdigit():
                rows.append((int(parts[0]), parts[1], parts[2], parts[3:]))
    except FileNotFoundError:
        pass
    return rows
d = sys.argv[1]
ui, br = read(f"{d}/ui.log"), read(f"{d}/browser.log")
ms = lambda ns: ns / 1e6
for who, rows in (("ui", ui), ("browser", br)):
    for t, w, e, rest in rows:
        if e == "globals":
            print(f"{who} globals: {rest[0] if rest else ''}")
bp = sorted(int(r[0]) for _, _, e, r in br if e == "presented")
bf = [t for t, _, e, _ in br if e == "frame"]
show, hide, occl, touch_hide = [], [], [], []
commit = None; shown_at = None; last_touch_up = None
for t, _, e, rest in ui:
    if e == "committed":
        commit = t; shown_at = None
    elif e == "presented" and commit is not None and shown_at is None:
        shown_at = int(rest[0]); show.append(ms(shown_at - commit))
    elif e == "touch-up":
        last_touch_up = t
    elif e == "unmapped":
        nxt = next((p for p in bp if p > t), None)
        if nxt: hide.append(ms(nxt - t))
        if last_touch_up and commit and last_touch_up > commit and nxt:
            touch_hide.append(ms(nxt - last_touch_up))
        if shown_at:
            occl.append(sum(1 for f in bf if shown_at + 20_000_000 < f < t))
        commit = None; last_touch_up = None
def summary(name, v):
    if v:
        print(f"{name}: n={len(v)} median={statistics.median(v):.1f} ms max={max(v):.1f} ms min={min(v):.1f} ms")
    else:
        print(f"{name}: none")
summary("show: commit to UI presented", show)
summary("hide: unmap to browser presented", hide)
summary("touch-up to browser presented", touch_hide)
print(f"browser frame callbacks while UI shown (per cycle): {occl}")
bt = [(t, e) for t, _, e, _ in br if e.startswith("touch")]
ut = [(t, e) for t, _, e, _ in ui if e.startswith("touch")]
print(f"touch events: ui={len(ut)} browser={len(bt)}")
print(f"browser presented={len(bp)} frames={len(bf)} discarded={sum(1 for _,_,e,_ in br if e=='discarded')}; ui discarded={sum(1 for _,_,e,_ in ui if e=='discarded')}")
