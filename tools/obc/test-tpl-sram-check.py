import importlib.util
import os
import struct
import subprocess
import sys
import tempfile

CHECK = os.path.join(os.path.dirname(os.path.abspath(__file__)), "tpl-sram-check.py")
MKIMAGE_STEP = 2048
BSS_SIZE = 80

spec = importlib.util.spec_from_file_location("tpl_sram_check", CHECK)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

passed = 0
failed = 0


def expect(name, good):
    global passed, failed
    passed += bool(good)
    failed += not good
    if not good:
        print(f"FAIL {name}")


def build(tpl, offset=4, rc4_off=1, magic=check.IDB_MAGIC, cut=0):
    size = -(-len(tpl) // MKIMAGE_STEP) * MKIMAGE_STEP
    header = bytearray(check.SECTOR)
    struct.pack_into("<I", header, 0, magic)
    struct.pack_into("<I", header, 8, rc4_off)
    struct.pack_into("<H", header, 12, offset)
    struct.pack_into("<HH", header, 506, size // check.SECTOR, size // check.SECTOR + 4)
    image = check.rc4(bytes(header)).ljust(offset * check.SECTOR, b"\0")
    image += check.TPL_TAG + tpl[4:].ljust(size - 4, b"\0") + b"\xa5" * MKIMAGE_STEP
    return image[:len(image) - cut]


def errors(tpl, image=None, bss_start=None, bss_size=BSS_SIZE):
    payload, broken = check.loaded_tpl(image or build(tpl))
    if broken:
        return [broken]
    start = -(-len(tpl) // 8) * 8 if bss_start is None else bss_start
    return check.image_errors(payload, tpl, start, start + bss_size)


def only(found, text):
    return len(found) == 1 and text in found[0]


def synthetic():
    tpl = b"\x01\x00\x00\x14" + b"\x5a" * (10087 - 4)
    expect("the TPL of 10087 bytes passes", errors(tpl) == [])
    expect("the payload is init_size long", len(check.loaded_tpl(build(tpl))[0]) == 10240)
    expect("a .bss that ends with init_size passes", errors(tpl, bss_size=10240 - 10088) == [])
    expect("one byte more fails", only(errors(tpl, bss_size=10241 - 10088), "beyond the 10240 bytes of init_size"))

    small = tpl[:8160]
    expect("a TPL of 8160 bytes gets init_size 8192", len(check.loaded_tpl(build(small))[0]) == 8192)
    expect("a TPL of 8160 bytes fails", only(errors(small), ".bss ends 8240 bytes into the image, beyond the 8192 bytes of init_size"))
    expect("a TPL of 8112 bytes passes", errors(tpl[:8112]) == [])
    expect("a TPL of 8113 bytes fails", only(errors(tpl[:8113]), "beyond the 8192 bytes of init_size"))

    dirty = bytearray(build(tpl))
    dirty[4 * check.SECTOR + 10088 + BSS_SIZE - 1] = 1
    expect("a set byte in .bss fails", only(errors(tpl, bytes(dirty)), "zero padding"))
    other = bytearray(build(tpl))
    other[4 * check.SECTOR + 100] ^= 1
    expect("another TPL in the image fails", only(errors(tpl, bytes(other)), "this tree's TPL"))
    expect("a .bss inside the TPL fails", "does not follow" in " ".join(errors(tpl, bss_start=10080)))
    large = tpl.ljust(10300, b"\x5a")
    expect("an image over the BootROM limit fails", only(errors(large), "BootROM's limit"))

    expect("a wrong magic fails", only(errors(tpl, build(tpl, magic=0)), "no ID block header0"))
    expect("a scrambled TPL fails", only(errors(tpl, build(tpl, rc4_off=0)), "disable_rc4"))
    expect("a cut image fails", only(errors(tpl, build(tpl, cut=MKIMAGE_STEP + 1)), "does not hold init_size"))
    expect("an empty image fails", only(errors(tpl, b"\0"), "no ID block header0"))


def run_check(tree, image):
    done = subprocess.run([sys.executable, "-I", CHECK, tree, image], capture_output=True, text=True)
    return done.returncode, done.stdout + done.stderr


def built(tree, idbloader):
    code, text = run_check(tree, idbloader)
    expect(f"the built image passes: {text}", code == 0 and "init_size 10240 bytes" in text)
    with tempfile.TemporaryDirectory() as tmp:
        for size in (10087, 8160):
            with open(f"{tree}/tpl/u-boot-tpl.bin", "rb") as f:
                tpl = f.read()[:size]
            with open(f"{tmp}/tpl.bin", "wb") as f:
                f.write(tpl)
            subprocess.run([f"{tree}/tools/mkimage", "-n", "px30", "-T", "rksd",
                            "-d", f"{tmp}/tpl.bin:{tree}/spl/u-boot-spl.bin", f"{tmp}/{size}.img"],
                           check=True, capture_output=True)
            with open(f"{tmp}/{size}.img", "rb") as f:
                payload, broken = check.loaded_tpl(f.read())
            want = -(-size // MKIMAGE_STEP) * MKIMAGE_STEP
            expect(f"mkimage gives {size} bytes init_size {want}", not broken and len(payload) == want)
            expect(f"mkimage pads {size} bytes with zeros", not broken and not payload[size:].strip(b"\0"))
        code, text = run_check(tree, f"{tmp}/8160.img")
        expect(f"mkimage's image of a smaller TPL fails: {text}", code == 1 and "beyond the 8192 bytes of init_size" in text)


if len(sys.argv) not in (1, 3):
    sys.exit(f"usage: {sys.argv[0]} [UBOOT_TREE IDBLOADER]")
synthetic()
if len(sys.argv) == 3:
    built(sys.argv[1], sys.argv[2])
print(f"tpl-sram-check: {passed} checks passed, {failed} failed")
sys.exit(1 if failed else 0)
