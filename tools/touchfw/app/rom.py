from dataclasses import dataclass

IRQ4_DISPATCH = 20 + 8
VENEER = 8
LEAF_PUSH = 20

SLOT_DIV = "cb_div"
SLOT_MOD = "cb_mod"
SLOT_EDGE = "cb_edge"
SLOT_ROW = "cb_row"
SLOT_AFE = "cb_afe_loader"
DETECT_HOOK = "noise_stat_cm"

UNREACHED_SCAN = ("[C] 184 bytes measured on our image with cfg[0x21] = 1 (our callbacks, step-1 accept.py); "
                  "the bound stays at the deepest vendor-measured scan entry (mode6_stream 376), on the safe side")


def reference_table(name, own, worst, veneer=None, slot=None):
    via = f"plus the veneer {VENEER} ({veneer:#x})" if veneer is not None else "called directly, no veneer"
    on_top = (f"; the callback slot {slot} (touch-firmware.md 12.2) is counted on top" if slot
              else "; touch-firmware.md 12.2 lists no callback slot for it")
    return (f"[C] touch-firmware-reference.md ROM function table: {name} own frame {own}, worst path {worst}, "
            f"callbacks not included; {via}{on_top}")


def table_entry(name, address, veneer, own, worst, callbacks=(), slot=None, note=""):
    stack = worst + (VENEER if veneer is not None else 0)
    basis = reference_table(f"{name} {address:#x}", own, worst, veneer, slot) + note
    return RomEntry(name, address, veneer, stack, basis, callbacks)


def measured(own):
    return (f"[C] emulator on the vendor image, 2026-12-06: {own} bytes below the ROM entry, vendor callbacks "
            f"included, plus the veneer {VENEER}; nested IRQs excluded, counted per level")


@dataclass(frozen=True)
class RomEntry:
    name: str
    address: int
    veneer: int | None
    stack: int
    basis: str
    callbacks: tuple = ()
    scan: bool = False

    @property
    def target(self):
        return self.veneer if self.veneer is not None else self.address

    @property
    def symbol(self):
        return "rom_" + self.name


ENTRIES = (
    table_entry("slots_init", 0x8E2C, 0xDFE8, 16, 16),
    table_entry("state_reset", 0x8E92, 0xDFE0, 16, 16),
    RomEntry("timer_load", 0xB4B4, 0xDFD8, VENEER + LEAF_PUSH,
             "[C] touch-firmware-reference.md ROM function table: timer_load 0xb4b4 own frame 0, worst path 0; "
             "the bound keeps the earlier leaf allowance (push {r4-r7, lr} 20 plus the veneer 8), above the "
             "table's 0 plus the veneer 8"),
    table_entry("i2c_init", 0x8D80, 0xDFD0, 16, 16),
    table_entry("clock_afe_init", 0x8F8E, 0xDFC8, 0, 0),
    table_entry("nvic_init", 0x8FBC, 0xDFC0, 8, 8),
    table_entry("frame_start", 0x8E12, 0xDFB8, 8, 8),
    RomEntry("prescan_setup", 0xB6E6, 0xDFB0, VENEER + 24, measured(24), scan=True),
    RomEntry("recal", 0xB3D0, 0xDFA8, VENEER + 144, measured(144), (SLOT_AFE,), scan=True),
    RomEntry("secondary_scan", 0xCA68, 0xDFA0, VENEER + 368, UNREACHED_SCAN, (SLOT_DIV,), scan=True),
    RomEntry("noise_listen", 0xCB88, 0xDF98, VENEER + 80, measured(80), scan=True),
    RomEntry("main_scan", 0xC2C8, 0xDF90, VENEER + 224,
             measured(224) + "; equal to the 12.5 frames veneer 8 + main_scan 24 + scan_passes 88 + "
             "noise_classify 112",
             (SLOT_ROW, SLOT_DIV), scan=True),
    table_entry("ref_minus_raw", 0xD0BA, 0xDF88, 136, 136, (SLOT_DIV,), "+0x04"),
    table_entry("baseline_drift", 0xCEE8, 0xDF80, 56, 56, (SLOT_MOD,), "+0x08"),
    table_entry("key_handler", 0x9116, 0xDF68, 16, 36),
    RomEntry("detect", 0xB022, 0xDF60, VENEER + 504,
             measured(504) + "; above the 12.5 frames veneer 8 + detect 16 + detect_core 104 + centroid 352",
             (SLOT_DIV, SLOT_MOD, SLOT_EDGE, DETECT_HOOK)),
    table_entry("frame_period", 0xD49E, 0xDF58, 20, 20),
    RomEntry("gesture", 0x9378, 0xDF48, VENEER + 84,
             "[C] touch-firmware-reference.md ROM function table: gesture 0x9378 own frame 32, worst path 84, "
             "callbacks not included, plus the veneer 8 (0xdf48); the divide callback slot +0x04 (touch-firmware.md "
             "12.2) is counted on top; reached only from gesture_post while gesture_state != 0, never in the vendor "
             "configuration",
             (SLOT_DIV,)),
    table_entry("report_build", 0x894C, 0xDF40, 36, 52),
    table_entry("publish_hook", 0x887A, 0xDF38, 12, 88),
    RomEntry("mode6_stream", 0x8452, 0xDF28, VENEER + 368, measured(368), (SLOT_AFE,), scan=True),
    RomEntry("irq3_line_done", 0xCFE4, 0xDF20, 76,
             "[I] 12.5 IRQ3 frame use of 76 bytes above the exception frame (vendor wrapper, veneer and 0xcfe4)"),
    RomEntry("d1xx_dispatch", 0x8A28, None, IRQ4_DISPATCH, "[C] 12.5: d1xx_dispatch 20 + switch8 8"),
    table_entry("deep_sleep", 0x8F4A, None, 8, 8),
    RomEntry("delay", 0xD516, None, 0,
             "[C] touch-firmware-reference.md ROM function table: delay 0xd516 own frame 0, worst path 0 (a busy "
             "loop that calls nothing); called directly, no veneer"),
    table_entry("trk_cost", 0x9CB4, None, 72, 72, (SLOT_DIV,), "+0x04"),
    table_entry("trk_assign", 0x9AD0, None, 84, 84, (SLOT_DIV,), "+0x04",
                "; 12.1 does not list 0x9ad0 among the divide callers, counted anyway on the safe side"),
    table_entry("trk_update", 0x98AC, None, 24, 72, (SLOT_DIV,), "+0x04",
                "; the worst path is the call of smooth 0x95a4 (48), which calls the divide callback"),
    table_entry("smooth", 0x95A4, None, 48, 48, (SLOT_DIV,), "+0x04"),
)

BY_SYMBOL = {e.symbol: e for e in ENTRIES}
ROM_START = 0x8000
ROM_END = 0xE000
UNUSED_VENEERS = (0xDF18, 0xDF50, 0xDF70)


def symbols():
    return {e.symbol: e.target for e in ENTRIES}
