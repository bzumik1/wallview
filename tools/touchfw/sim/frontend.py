import math

ROWS = 13
COLS = 8
LINE_REG = 0x4000108C
GAIN_REG = 0x4000106E
MASK64 = (1 << 64) - 1


def mix(*values):
    h = 0x9E3779B97F4A7C15
    for v in values:
        h = (h ^ (v & MASK64)) * 0xBF58476D1CE4E5B9 & MASK64
        h ^= h >> 31
        h = h * 0x94D049BB133111EB & MASK64
        h ^= h >> 29
    return h


def gauss(seed, *key):
    a = (mix(seed, *key) >> 11) / float(1 << 53)
    b = (mix(seed ^ 0x5DEECE66D, *key) >> 11) / float(1 << 53)
    return math.sqrt(-2.0 * math.log(max(a, 1e-300))) * math.cos(2.0 * math.pi * b)


class PanelModel:
    def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
        raise NotImplementedError


class ConstantPanel(PanelModel):
    def __init__(self, value=360):
        self.value = value

    def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
        return [self.value] * COLS


class Finger:
    def __init__(self, t0_ms, t1_ms, row, col, amplitude, sigma=0.7, row_end=None, col_end=None):
        self.t0_ns, self.t1_ns = int(t0_ms * 1e6), int(t1_ms * 1e6)
        self.row, self.col, self.amplitude, self.sigma = row, col, amplitude, sigma
        self.row_end = row if row_end is None else row_end
        self.col_end = col if col_end is None else col_end

    def position(self, t_ns):
        span = max(1, self.t1_ns - self.t0_ns)
        f = (t_ns - self.t0_ns) / span
        return self.row + f * (self.row_end - self.row), self.col + f * (self.col_end - self.col)

    def signal(self, t_ns, row, col):
        if not self.t0_ns <= t_ns <= self.t1_ns:
            return 0.0
        r0, c0 = self.position(t_ns)
        d2 = (row - r0) ** 2 + (col - c0) ** 2
        return self.amplitude * math.exp(-d2 / (2 * self.sigma ** 2))


class AffinePanel(PanelModel):
    def __init__(self, seed=1, k0=640, k0_spread=20, line_weight=8, comp_weight=1, listen_per_gain=0.8,
                 noise=1.0, listen_noise=0.7, fingers=(), time_bin_ns=50_000):
        self.seed = seed
        self.k0 = [[k0 + round(k0_spread * (2 * (mix(seed, 7, r, c) / MASK64) - 1)) for c in range(COLS)]
                   for r in range(ROWS)]
        self.line_weight, self.comp_weight = line_weight, comp_weight
        self.listen_per_gain = listen_per_gain
        self.noise, self.listen_noise = noise, listen_noise
        self.fingers = list(fingers)
        self.time_bin_ns = time_bin_ns

    def signal(self, t_ns, row, col):
        return sum(f.signal(t_ns, row, col) for f in self.fingers)

    def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
        t_mid = (t0_ns + t1_ns) // 2
        tbin = t_mid // self.time_bin_ns
        channels = afe["channels"]
        out = []
        if kind == "row":
            r = tx_rows[0]
            line = afe.get(LINE_REG, 0)
            for c in range(COLS):
                comp = (afe.get(channels[c], 0) >> 2) & 0x3F
                raw = (self.k0[r][c] - self.line_weight * line + self.comp_weight * comp
                       - self.signal(t_mid, r, c) + self.noise * gauss(self.seed, 1, tbin, r, c))
                out.append(max(0, min(0xFFFF, 2 * round(raw))))
            return out
        gain = (afe.get(GAIN_REG, 0) >> 8) & 0xFF
        for c in range(COLS):
            raw = self.listen_per_gain * gain + self.listen_noise * gauss(self.seed, 2, tbin, c)
            out.append(max(0, min(0xFFFF, 2 * round(raw))))
        return out
