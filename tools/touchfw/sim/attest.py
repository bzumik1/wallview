import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SOURCES = ("tools/touchfw/sim", "tools/touchfw/re", "tools/touchfw/app/link.py")
ATTESTATIONS = "tools/touchfw/sim/attestation"


def source_files(repo=REPO):
    out = []
    for top in SOURCES:
        root = repo / top
        for path in [root] if root.is_file() else sorted(root.rglob("*")):
            rel = path.relative_to(repo).as_posix()
            if (not path.is_file() or rel.startswith(ATTESTATIONS + "/") or "__pycache__" in path.parts
                    or path.name.startswith(".") or path.suffix == ".pyc"):
                continue
            out.append(rel)
    return out


def source_hash(repo=REPO):
    h = hashlib.sha256()
    for rel in source_files(repo):
        h.update(f"{rel}\0{hashlib.sha256((repo / rel).read_bytes()).hexdigest()}\n".encode())
    return h.hexdigest()


def check(tier="quick", repo=REPO):
    path = repo / ATTESTATIONS / f"{tier}.json"
    if not path.is_file():
        print(f"no {tier}-tier attestation ({path.relative_to(repo)}); run cstsim.py verify-all --tier {tier} locally")
        return 1
    att = json.loads(path.read_text())
    tree = source_hash(repo)
    problems = []
    if att.get("source_sha256") != tree:
        problems.append(f"source hash {tree[:16]} does not match the attested {str(att.get('source_sha256'))[:16]}")
    failed = [t["name"] for t in att.get("tests", []) if not t.get("pass")]
    if failed:
        problems.append(f"failed in the attestation: {', '.join(failed)}")
    if att.get("tier") != tier:
        problems.append(f"tier {att.get('tier')} instead of {tier}")
    for p in problems:
        print(p)
    print(f"{tier}-tier attestation of {att.get('date')}: {'matches the tree' if not problems else 'NOT valid'}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(check(sys.argv[2] if len(sys.argv) > 2 and sys.argv[1] == "check" else "quick"))
