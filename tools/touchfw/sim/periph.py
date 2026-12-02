from chip import MS, US

TIMER_BASE = 0x40000200
GPIO_BASE = 0x40001000
AFE_BASE = 0x40001010
AFE_END = 0x400010A0
AFE_CTRL = 0x40001080
AFE_STATUS = 0x40001084
AFE_LENGTH = 0x40001086
AFE_DRIVE = 0x4000103C
I2C_BASE = 0x40002000
SYS_BASE = 0x40000000

DURATIONS_PS = {339: 771 * US, 360: 1975 * US, 320: 3500 * US, 170: 1146 * US}

TRIGGERS = ("H-a", "H-b", "H-c", "H-d")
BUSY = ("restart", "ignore", "queue")


class Peripheral:
    regions = ()
    chip = None

    def reset(self):
        self.mem = {}

    def get(self, address, size):
        v = 0
        for i in range(size):
            v |= self.mem.get(address + i, 0) << (8 * i)
        return v

    def put(self, address, size, value):
        for i in range(size):
            self.mem[address + i] = (value >> (8 * i)) & 0xFF

    def read(self, address, size):
        return self.get(address, size)

    def write(self, address, size, value):
        self.put(address, size, value)


class SystemBlock(Peripheral):
    regions = ((SYS_BASE, SYS_BASE + 0x30),)


class Timer(Peripheral):
    regions = ((TIMER_BASE, TIMER_BASE + 0x10),)

    def __init__(self, unit_ps=993 * US, fixed_ps=150 * US, watchdog_k=1, reload_restarts=True, after_wake="reload"):
        if after_wake not in ("reload", "resume"):
            raise ValueError("after_wake is reload or resume")
        self.after_wake = after_wake
        self.unit_ps, self.fixed_ps = unit_ps, fixed_ps
        self.watchdog_k, self.reload_restarts = watchdog_k, reload_restarts
        self.reload_count = 0

    def reset(self):
        super().reset()
        self.status = 0
        self.wdt = 0
        self.handle = None
        self.next_t = None
        self.paused = None
        self.expiries = 0

    def period_ps(self):
        counts = self.get(TIMER_BASE + 0x0A, 2) & 0x7FFF
        return round(counts * self.unit_ps / 32) + self.fixed_ps

    def read(self, address, size):
        off = address - TIMER_BASE
        if off == 2:
            return self.status
        if off == 4:
            return self.wdt
        return self.get(address, size)

    def write(self, address, size, value):
        off = address - TIMER_BASE
        if off == 2:
            self.status &= ~value
            return
        if off == 4:
            self.wdt = 0
            return
        self.put(address, size, value)
        if off == 0x0A:
            self.reload_count += 1
            self.chip.frame_boundary()
            if self.reload_restarts or self.handle is None:
                self.paused = None
                self._arm(self.chip.now() + self.period_ps())

    def _arm(self, t):
        self.chip.cancel(self.handle)
        self.next_t = t
        self.handle = self.chip.schedule(t, self._expire)

    def _expire(self):
        self.handle = None
        self.expiries += 1
        self._arm(self.chip.event_now() + self.period_ps())
        if self.get(TIMER_BASE, 2) & 0x20:
            if self.wdt >= self.watchdog_k:
                self.chip.request_reset("watchdog")
                return
        self.wdt += 1
        self.status |= 1
        self.chip.pend_irq(1)

    def irq_level(self):
        return bool(self.status & 1)

    def sleep_changed(self, deep):
        if deep and self.handle is not None:
            self.paused = self.next_t - self.chip.t
            self.chip.cancel(self.handle)
            self.handle = None
        elif not deep and self.paused is not None and self.after_wake == "resume":
            self._arm(self.chip.t + self.paused)
            self.paused = None


class Gpio(Peripheral):
    regions = ((GPIO_BASE, GPIO_BASE + 0x0A),)

    def __init__(self, int_bit=2, int_reset_level=1, wake_bit=0):
        self.int_bit, self.int_reset_level, self.wake_bit = int_bit, int_reset_level, wake_bit
        self.int_watchers = []
        self.int_level = int_reset_level

    def reset(self):
        super().reset()
        self.driven = False
        self._set_int(self.int_reset_level)

    def write(self, address, size, value):
        self.put(address, size, value)
        if address == GPIO_BASE:
            self.driven = True
        if self.driven:
            self._set_int((self.get(GPIO_BASE, 1) >> self.int_bit) & 1)

    def _set_int(self, level):
        if level != self.int_level:
            self.int_level = level
            if self.chip is not None:
                t = self.chip.event_now()
                self.chip.notify("int", level=level)
                for fn in self.int_watchers:
                    fn(level, t)

    def bus_activity(self):
        chip = self.chip
        if chip.sleeping and chip.deep and self.get(GPIO_BASE + 6, 1) & (1 << self.wake_bit):
            chip.pend_irq(2)


class Afe(Peripheral):
    regions = ((AFE_BASE, AFE_END),)

    def __init__(self, wiring, panel, trigger="H-a", busy="restart", q_listen_ps=60 * US, durations=None,
                 frame_counter=None):
        if trigger not in TRIGGERS or busy not in BUSY:
            raise ValueError("unknown trigger or busy policy")
        self.wiring, self.panel = wiring, panel
        self.trigger, self.busy = trigger, busy
        self.durations = dict(DURATIONS_PS if durations is None else durations)
        self.durations.setdefault(0x11, q_listen_ps)
        self.frame_counter = frame_counter
        self.conversions = 0
        self.kinds = {}
        self.taps = []

    def reset(self):
        super().reset()
        self.running = None
        self.queued = None
        self.gen = 0

    def reg16(self, address):
        return self.get(address, 2)

    def snapshot(self):
        regs = {}
        for address in sorted(self.mem):
            even = address & ~1
            regs[even] = self.get(even, 2)
        regs["channels"] = tuple(self.wiring["channels"])
        return regs

    def irq_level(self):
        return bool(self.get(AFE_STATUS, 2) & 0x80 and self.get(AFE_CTRL, 2) & 0x100)

    def tx_rows(self):
        rows = []
        for r, (ptr, mask) in enumerate(self.wiring["tx"]):
            if self.mem.get(ptr - 1, 0) & mask and self.mem.get(ptr, 0) & mask:
                rows.append(r)
        return tuple(rows)

    def kind(self, start_value):
        if self.trigger == "H-b" and not start_value & 0x100:
            return "single"
        drive = (self.mem.get(AFE_DRIVE, 0) & 6) == 6
        rows = self.tx_rows()
        if not drive:
            return "listen" if not rows else "other"
        return "row" if len(rows) == 1 else "other"

    def read(self, address, size):
        return self.get(address, size)

    def write(self, address, size, value):
        if address == AFE_CTRL:
            self._control(value)
            return
        if address == AFE_STATUS:
            old = self.get(AFE_STATUS, 2)
            self.put(address, size, (value & ~0x80) | (old & 0x80 & ~value))
            return
        self.put(address, size, value)

    def _control(self, value):
        t = self.trigger
        start = cancel = False
        stored = value
        if t == "H-b":
            if value == 0 or (value & 4 and not value & 1):
                cancel = True
            elif value & 1:
                start = True
        elif t in ("H-a", "H-c"):
            enable = value & 1
            if value & 4 or (not enable and t == "H-a") or value == 0:
                cancel = True
            if value & 2 and (enable or t == "H-c"):
                start = True
            stored = value & ~6
        else:
            if value == 0 or (value & 4 and not value & 1):
                cancel = True
            if value & 1:
                start = True
            stored = value & ~5
        self.put(AFE_CTRL, 2, stored)
        busy = self.running is not None
        if cancel and not start:
            self._cancel()
            return
        if not start:
            return
        if busy and self.busy == "ignore":
            return
        if busy and self.busy == "queue":
            self.queued = value
            return
        self._start(value)

    def _cancel(self):
        if self.running is not None:
            self.chip.cancel(self.running[0])
        self.running = None
        self.queued = None

    def _start(self, value):
        self._cancel()
        if self.mem.get(0x40001038, 0) & 1:
            self.chip.finding("afe", "conversion start while 0x40001038 = 1 (analog power-down)")
            return
        code = self.reg16(AFE_LENGTH)
        duration = self.durations.get(code)
        if duration is None:
            self.chip.finding("afe_duration", f"no duration known for 0x40001086 = {code:#x}")
            duration = self.durations[339]
        t0 = self.chip.now()
        kind = self.kind(value)
        self.kinds[kind] = self.kinds.get(kind, 0) + 1
        self.gen += 1
        handle = self.chip.schedule(t0 + duration, self._complete, self.gen, value, t0, kind, self.tx_rows(),
                                    self.snapshot())
        self.running = (handle, self.gen)
        self.conversions += 1

    def _complete(self, gen, value, t0, kind, rows, afe):
        if self.running is None or self.running[1] != gen:
            return
        self.running = None
        frame_seq = self.frame_counter() if self.frame_counter else 0
        results = self.panel.convert(t0 // 1000, self.chip.event_now() // 1000, kind, rows, afe, frame_seq)
        for address, r in zip(self.wiring["channels"], results):
            self.put(address + 2, 2, int(r) & 0xFFFF)
        for tap in self.taps:
            tap(kind, rows, [int(r) & 0xFFFF for r in results])
        self.put(AFE_STATUS, 2, self.get(AFE_STATUS, 2) | 0x80)
        if value & 0x100:
            self.chip.pend_irq(3)
        if self.queued is not None:
            q = self.queued
            self.queued = None
            self._start(q)


class I2cSlave(Peripheral):
    regions = ((I2C_BASE, I2C_BASE + 0x50),)

    def __init__(self, stop_event=False, timing="stretch", byte_ps=90 * US, answer_ps=5 * US, gpio=None,
                 wake_nack=False):
        self.stop_event, self.timing, self.wake_nack = stop_event, timing, wake_nack
        self.byte_ps, self.answer_ps = byte_ps, answer_ps
        self.gpio = gpio
        self.queue = []
        self.transfer = None
        self.overruns = 0

    def reset(self):
        super().reset()
        self.event = None
        if self.transfer is not None:
            tr = self.transfer
            self.transfer = None
            tr["ok"] = False
            tr["error"] = "chip reset during transfer"
            self._finish(tr)
        pending, self.queue = self.queue, []
        for tr in pending:
            tr["ok"] = False
            tr["error"] = "chip reset"
            self._finish(tr)

    def begin(self, address, messages, on_done):
        tr = {"address": address, "messages": messages, "on_done": on_done, "reads": [], "ok": True, "error": None,
              "t_request": self.chip.event_now()}
        if self.transfer is None:
            self._start_transfer(tr)
        else:
            self.queue.append(tr)
        return tr

    def _start_transfer(self, tr):
        chip = self.chip
        tr["t0"] = chip.event_now()
        if chip.sleeping and chip.deep and self.wake_nack:
            if self.gpio is not None:
                self.gpio.bus_activity()
            tr["ok"] = False
            tr["error"] = "NACK: waking transaction"
            self._finish(tr)
            return
        if not chip.app_running:
            tr["ok"] = False
            tr["error"] = "NACK: chip in reset or boot"
            if not chip.reset_held and chip.halted_until > chip.t:
                chip.finding("boot_window_traffic", f"transaction {tr['messages'][0][0]} during the boot window")
            self._finish(tr)
            return
        own = self.get(I2C_BASE, 2)
        if not own & 0x80 or (own & 0x7F) != tr["address"]:
            tr["ok"] = False
            tr["error"] = "NACK: address"
            self._finish(tr)
            return
        events = []
        for i, (kind, data) in enumerate(tr["messages"]):
            if kind == "w":
                events.append((9, tr["address"] << 1, None))
                events += [(1, b, None) for b in data]
            else:
                events.append((9, (tr["address"] << 1) | 1, i))
                events += [(5, 0, i)] * (data - 1)
                tr["reads"].append([])
        if self.stop_event:
            events.append((0x20, 0, None))
        tr["events"] = events
        tr["read_index"] = {}
        self.transfer = tr
        self._next_event()

    def _next_event(self):
        tr = self.transfer
        if tr is None:
            return
        if not tr["events"]:
            self.transfer = None
            tr["t1"] = self.chip.event_now()
            self._finish(tr)
            self._start_queued()
            return
        status, data, read_msg = tr["events"].pop(0)
        self.event = {"status": status, "data": data, "read": read_msg, "t": self.chip.event_now(), "sent": None}
        if status == 9 and self.gpio is not None:
            self.gpio.bus_activity()
        if self.get(I2C_BASE + 2, 2) & 0x80:
            self.chip.pend_irq(4)

    def _start_queued(self):
        if self.queue and self.transfer is None:
            self._start_transfer(self.queue.pop(0))

    def abort(self, tr, reason):
        if tr is self.transfer:
            self.transfer = None
            self.event = None
            if tr.get("next") is not None:
                self.chip.cancel(tr["next"])
        elif tr in self.queue:
            self.queue.remove(tr)
        else:
            return
        tr["ok"] = False
        tr["error"] = reason
        self._finish(tr)
        self._start_queued()

    def irq_level(self):
        return bool(self.event is not None and self.get(I2C_BASE + 2, 2) & 0x80)

    def _finish(self, tr):
        tr.setdefault("t1", self.chip.event_now())
        if tr["on_done"]:
            tr["on_done"](tr)

    def read(self, address, size):
        off = address - I2C_BASE
        if off == 4:
            return self.event["status"] if self.event else 0
        if off == 6:
            return self.event["data"] if self.event else self.get(address, size)
        return self.get(address, size)

    def write(self, address, size, value):
        off = address - I2C_BASE
        self.put(address, size, value)
        if off == 2:
            if value & 0x80 and self.event is not None:
                self.chip.pend_irq(4)
        elif off == 6:
            if self.event is not None:
                self.event["sent"] = value & 0xFF
        elif off == 4:
            ev = self.event
            if ev is None:
                return
            self.event = None
            tr = self.transfer
            if tr is not None and ev["read"] is not None:
                byte = ev["sent"] if ev["sent"] is not None else self.get(I2C_BASE + 6, 1)
                tr["reads"][self._read_slot(tr, ev["read"])].append(byte)
            now = self.chip.now()
            nxt = tr["events"][0][0] if tr is not None and tr["events"] else None
            due = ev["t"] + (self.byte_ps // 9 if nxt == 0x20 else self.byte_ps)
            if self.timing == "deadline" and now > due:
                self.overruns += 1
                self.chip.finding("i2c_overrun", f"answer {(now - due) / US:.1f} us after the deadline")
            handle = self.chip.schedule(max(due, now + self.answer_ps), self._next_event)
            if tr is not None:
                tr["next"] = handle

    def _read_slot(self, tr, msg_index):
        slots = tr["read_index"]
        if msg_index not in slots:
            slots[msg_index] = len(slots)
        return slots[msg_index]
