from dataclasses import dataclass

MAIN_PATH_REST = 552 - 8 - 24
SCAN_PATH_REST = 280 - 8 - 24
IRQ4_DISPATCH = 20 + 8
VENEER = 8
LEAF_PUSH = 20

SLOT_DIV = "cb_div"
SLOT_MOD = "cb_mod"
SLOT_EDGE = "cb_edge"
SLOT_ROW = "cb_row"
SLOT_AFE = "cb_afe_loader"
DETECT_HOOK = "detect_hook"

ASSUMED_MAIN = ("[I] no deeper than the rest of the touch-firmware.md 12.5 main path "
                "(552 - main 8 - frame loop 24 = 520, veneer included)")
ASSUMED_SCAN = ("PENDING MEASUREMENT, gate for step 1: placeholder 248 (280 - main 8 - frame loop 24), "
                "not supported by touch-firmware.md 12.5, which gives frames only for main_scan; "
                "the emulator measurement replaces it")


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
    RomEntry("slots_init", 0x8E2C, 0xDFE8, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("state_reset", 0x8E92, 0xDFE0, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("timer_load", 0xB4B4, 0xDFD8, VENEER + LEAF_PUSH,
             "[I] leaf: touch-firmware.md 7 and 12.2 list only register accesses and no call, so at most a "
             "push {r4-r7, lr} of 20 bytes, plus the veneer 8"),
    RomEntry("i2c_init", 0x8D80, 0xDFD0, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("clock_afe_init", 0x8F8E, 0xDFC8, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("nvic_init", 0x8FBC, 0xDFC0, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("frame_start", 0x8E12, 0xDFB8, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("prescan_setup", 0xB6E6, 0xDFB0, SCAN_PATH_REST, ASSUMED_SCAN, scan=True),
    RomEntry("recal", 0xB3D0, 0xDFA8, SCAN_PATH_REST, ASSUMED_SCAN, (SLOT_AFE,), scan=True),
    RomEntry("secondary_scan", 0xCA68, 0xDFA0, SCAN_PATH_REST, ASSUMED_SCAN, (SLOT_DIV,), scan=True),
    RomEntry("noise_listen", 0xCB88, 0xDF98, SCAN_PATH_REST, ASSUMED_SCAN, scan=True),
    RomEntry("main_scan", 0xC2C8, 0xDF90, VENEER + 24 + 88 + 112,
             "[C] 12.5 frames: veneer 8 + main_scan 24 + scan_passes 88 + noise_classify 112",
             (SLOT_ROW, SLOT_DIV), scan=True),
    RomEntry("ref_minus_raw", 0xD0BA, 0xDF88, MAIN_PATH_REST, ASSUMED_MAIN, (SLOT_DIV,)),
    RomEntry("baseline_drift", 0xCEE8, 0xDF80, MAIN_PATH_REST, ASSUMED_MAIN, (SLOT_MOD,)),
    RomEntry("key_handler", 0x9116, 0xDF68, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("detect", 0xB022, 0xDF60, VENEER + 16 + 104 + 352,
             "[C] 12.5 frames: veneer 8 + detect 16 + detect_core 104 + centroid 352",
             (SLOT_DIV, SLOT_MOD, SLOT_EDGE, DETECT_HOOK)),
    RomEntry("frame_period", 0xD49E, 0xDF58, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("gesture", 0x9378, 0xDF48, MAIN_PATH_REST, ASSUMED_MAIN, (SLOT_DIV,)),
    RomEntry("report_build", 0x894C, 0xDF40, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("publish_hook", 0x887A, 0xDF38, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("mode6_stream", 0x8452, 0xDF28, SCAN_PATH_REST, ASSUMED_SCAN, (SLOT_AFE,), scan=True),
    RomEntry("irq3_line_done", 0xCFE4, 0xDF20, 76,
             "[I] 12.5 IRQ3 frame use of 76 bytes above the exception frame (vendor wrapper, veneer and 0xcfe4)"),
    RomEntry("d1xx_dispatch", 0x8A28, None, IRQ4_DISPATCH, "[C] 12.5: d1xx_dispatch 20 + switch8 8"),
    RomEntry("deep_sleep", 0x8F4A, None, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("delay", 0xD516, None, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("trk_cost", 0x9CB4, None, MAIN_PATH_REST, ASSUMED_MAIN, (SLOT_DIV,)),
    RomEntry("trk_assign", 0x9AD0, None, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("trk_update", 0x98AC, None, MAIN_PATH_REST, ASSUMED_MAIN),
    RomEntry("smooth", 0x95A4, None, MAIN_PATH_REST, ASSUMED_MAIN, (SLOT_DIV,)),
)

BY_SYMBOL = {e.symbol: e for e in ENTRIES}
ROM_START = 0x8000
ROM_END = 0xE000
UNUSED_VENEERS = (0xDF18, 0xDF50, 0xDF70)


def symbols():
    return {e.symbol: e.target for e in ENTRIES}
