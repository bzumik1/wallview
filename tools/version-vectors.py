import itertools
import sys

from awesomeversion import AwesomeVersion, AwesomeVersionStrategy

BASES = ["2026.11.9", "2026.12.0", "2026.12.1", "2026.12.10", "2027.1.0", "2027.10.2"]
SUFFIXES = ["", "b0", "b1", "b10", ".dev0", ".dev1", ".dev10"]


def relation(first, second):
    a, b = AwesomeVersion(first), AwesomeVersion(second)
    holds = [name for name, result in (("lt", a < b), ("eq", a == b), ("gt", a > b)) if result]
    return holds[0] if len(holds) == 1 else None


def main():
    versions = [base + suffix for base in BASES for suffix in SUFFIXES]
    for version in versions:
        if AwesomeVersion(version).strategy != AwesomeVersionStrategy.CALVER:
            sys.exit(f"awesomeversion does not take {version} for CalVer")
    skipped = []
    for first, second in itertools.product(versions, repeat=2):
        result = relation(first, second)
        if result is None:
            skipped.append(f"{first} {second}")
        else:
            print(first, second, result)
    print(f"{len(skipped)} pairs without a single ordering left out: {', '.join(skipped)}", file=sys.stderr)


main()
