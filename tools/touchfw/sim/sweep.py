from chip import IRQ_BASE


class Trigger:
    def __init__(self, chip, ranges, irq, at=None, thread_only=True):
        self.chip, self.ranges, self.irq, self.at = chip, ranges, irq, at
        self.thread_only = thread_only
        self.hits = []
        chip.insn_listeners.append(self.on_insn)

    def on_insn(self, address):
        if not any(lo <= address < hi for lo, hi in self.ranges):
            return
        if self.thread_only and self.chip.active:
            return
        if self.at is not None and len(self.hits) == self.at:
            self.chip.pend_irq(self.irq)
        self.hits.append(address)


def sweep(make_system, ranges, irq, run_ms, observe, max_points=None, thread_only=True):
    base = make_system()
    probe = Trigger(base.chip, ranges, irq, None, thread_only)
    base.run_ms(run_ms)
    points = list(range(len(probe.hits)))
    if max_points and len(points) > max_points:
        step = len(points) / max_points
        points = sorted({int(k * step) for k in range(max_points)})
    rows = []
    for k in points:
        s = make_system()
        Trigger(s.chip, ranges, irq, k, thread_only)
        s.run_ms(run_ms)
        rows.append({"k": k, "pc": probe.hits[k], "outcome": observe(s)})
    return {"instructions": len(probe.hits), "baseline": observe(base), "points": rows, "irq": irq,
            "exception": IRQ_BASE + irq}
