import hashlib
import os
import re
import sys

IMAGE_PIN = "6c9de3f4712a0edd65ab5d1b894d15310a3a14cf6110c7a74fdc0fb7a22564ec"
TPL_PIN = "d7117295cb5ad392362fb74e7a96aa412949f3070ed108562320a160d2b1e1a8"
GCC_PIN = "(Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0"
SIZE_SYMBOL = "_binman_u_boot_any_prop_size"
SIZE_PIN = 0x774D0
HERE = os.path.dirname(os.path.abspath(__file__))


def sha(data):
    return hashlib.sha256(data).hexdigest()


def script_pins(name, variable, hook):
    text = open(os.path.join(HERE, name)).read()
    return re.search(rf"^{variable}=\$\{{{hook}:-([0-9a-f ]+)\}}$", text, re.M).group(1).split()


def main():
    if len(sys.argv) != 6:
        sys.exit(f"usage: {sys.argv[0]} IDBLOADER TPL_BIN SPL_BIN SPL_NM 'GCC_VERSION_LINE'")
    image, tpl, spl = (open(p, "rb").read() for p in sys.argv[1:4])
    symbols = {p[2]: int(p[0], 16) for p in (l.split() for l in open(sys.argv[4])) if len(p) == 3}

    errors = []
    if IMAGE_PIN not in script_pins("obc-stage.sh", "IDB_PINS", "OBC_IDB_PIN"):
        sys.exit("idb-pin-check: obc-stage.sh does not pin this image")
    if [IMAGE_PIN] != script_pins("obc-stage.sh", "FALLBACK_IDB", "OBC_FALLBACK_IDB"):
        sys.exit("idb-pin-check: obc-stage.sh does not ask for the fallback with this image")
    if sha(tpl) != TPL_PIN:
        errors.append(f"the TPL is {sha(tpl)}, not the pin")
    code = spl[:symbols["__binman_sym_start"] - symbols["_start"]]
    at = image.find(code)
    if at < 0 or image.find(code, at + 1) >= 0:
        sys.exit("idb-pin-check: the SPL is not in the image exactly once")
    field = at + symbols[SIZE_SYMBOL] - symbols["_start"]
    here = int.from_bytes(image[field:field + 8], "little")
    pinned = image[:field] + SIZE_PIN.to_bytes(8, "little") + image[field + 8:]
    if sha(pinned) != IMAGE_PIN:
        errors.append(f"with the pinned size the image is {sha(pinned)}, not the pin")

    if not errors:
        print(f"PIN OK: this build is the pinned {IMAGE_PIN} except {SIZE_SYMBOL} at 0x{field:x}: 0x{here:x} here, 0x{SIZE_PIN:x} in the pin")
        return
    for error in errors:
        print(f"PIN DIFFERS: {error}")
    if sys.argv[5].endswith(GCC_PIN):
        sys.exit(1)
    print(f"::warning::another compiler ({sys.argv[5]}), the image cannot be compared: do not write an image from this run")


main()
