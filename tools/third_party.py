"""Collects the licenses of the libraries built into the program.

Run it after changing Cargo.lock:  python tools/third_party.py
CI runs it with --check, which fails if the file is out of date.
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]
NAMES = ("LICEN", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")


def cargo(*args):
    return subprocess.run(["cargo", *args, "--locked"], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def main():
    # Only what ends up in the program, not test or build tools.
    used = set()
    for target in TARGETS:
        tree = cargo("tree", "--target", target, "-e", "normal", "--prefix", "none", "--format", "{p}")
        used |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]

    names, texts = [], {}
    for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if (p["name"], "v" + p["version"]) not in used or p["source"] is None:
            continue
        label = f"{p['name']} {p['version']}"
        names.append(f"{label} ({p['license']})")
        files = sorted(f for f in Path(p["manifest_path"]).parent.iterdir()
                       if f.is_file() and f.name.upper().startswith(NAMES))
        if not files:
            sys.exit(f"{label} has no license file. Add its license by hand.")
        for f in files:
            text = "\n".join(line.rstrip() for line in f.read_text("utf-8", "replace").strip().splitlines())
            texts.setdefault(text, []).append(label)

    rule = "=" * 80
    out = ["channel-steer is under the GNU AGPL v3.0 (see LICENSE). It's built with these",
           "libraries, which keep their own licenses.", "", *names]
    for text, users in sorted(texts.items(), key=lambda t: t[1][0]):
        out += ["", rule, "Used by: " + ", ".join(dict.fromkeys(users)), rule, "", text]
    result = "\n".join(out) + "\n"
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text("utf-8") != result:
            sys.exit("THIRD-PARTY-LICENSES.txt is out of date. Run: python tools/third_party.py")
        print("Up to date,", len(names), "libraries")
    else:
        OUT.write_text(result, "utf-8")
        print("Wrote", OUT.name, "for", len(names), "libraries")


main()
