#!/usr/bin/env python3
"""Writes the licence notices of the crates inside lazyprint_state_ffi.dll for one target, read from core/Cargo.lock
through cargo metadata and from the licence files in each crate's source.
  rust_notices.py <core dir> <target triple> <out file>
Proc-macro crates and everything only they use run at build time and are not in the library, so they are left out."""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = "lazyprint-state-ffi"
LICENCE_FILE = re.compile(r"(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)", re.I)
FALLBACK = Path(__file__).resolve().parent / "licences"

HEADER = """Third-party code in lazyprint_state_ffi.dll

The state machine of Lazy Print is written in Rust. These are the crates linked into its library, each with the licence
files found in its source. UniFFI (MPL-2.0) is used unmodified; its source is at https://github.com/mozilla/uniffi-rs.
This file is made by scripts/rust_notices.py from core/Cargo.lock.
"""


def shipped(metadata):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    start = next(i for i, p in packages.items() if p["name"] == ROOT)
    seen, todo = set(), [start]
    while todo:
        id = todo.pop()
        if id in seen:
            continue
        seen.add(id)
        for dep in nodes[id]["deps"]:
            if not any(k["kind"] is None for k in dep["dep_kinds"]):
                continue
            if any("proc-macro" in t["kind"] for t in packages[dep["pkg"]]["targets"]):
                continue
            todo.append(dep["pkg"])
    return sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))


def licence_files(package):
    folders = [Path(package["manifest_path"]).parent, FALLBACK / f"{package['name']}-{package['version']}"]
    for folder in folders:
        if not folder.is_dir():
            continue
        files = [f for f in sorted(folder.iterdir()) if f.is_file() and LICENCE_FILE.match(f.name)]
        if files:
            return [f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip() for f in files]
    return []


def main(argv):
    core, triple, out = argv
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", triple,
         "--manifest-path", str(Path(core) / "Cargo.toml")],
        check=True, capture_output=True, text=True, encoding="utf-8").stdout)
    by_text, missing = {}, []
    for package in shipped(metadata):
        texts = licence_files(package)
        if not texts:
            missing.append(f"{package['name']}-{package['version']}")
        for text in texts:
            by_text.setdefault(text, []).append(f"{package['name']} {package['version']} ({package['license'] or 'no licence field'})")
    if missing:
        print("no licence text for: " + ", ".join(missing) + f"; add the files to {FALLBACK}/<name>-<version>/", file=sys.stderr)
        return 1
    parts = [HEADER]
    for text, crates in sorted(by_text.items(), key=lambda kv: kv[1]):
        parts.append("\n" + "-" * 78 + "\n" + "\n".join(dict.fromkeys(crates)) + "\n\n" + text + "\n")
    Path(out).write_text("".join(parts), encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
