#!/usr/bin/env python3
"""Paired full-input search benchmark. Stop before repetitions if a pilot fails.

Run with uv run scripts/m39-search-comparison.py --help.
No input mutation, scope restriction, or confidence bypass is performed.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--main", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--spec", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=20)
    args = parser.parse_args()
    if not os.environ.get("GAME_DIR"):
        parser.error("GAME_DIR must identify the installed game")
    args.out.mkdir(parents=True, exist_ok=False)
    binaries = {"main": args.main.resolve(), "candidate": args.candidate.resolve()}
    manifest = {
        "kind": "fixed-time search, not fixed-work speed",
        "seconds": args.seconds,
        "seed": 42,
        "spec": str(args.spec.resolve()),
        "spec_sha256": sha256(args.spec),
        "binaries": {label: {"path": str(path), "sha256": sha256(path)}
                     for label, path in binaries.items()},
        "game_dir": os.environ["GAME_DIR"],
        "environment": {key: value for key, value in os.environ.items()
                        if key.startswith(("GDMM", "RAYON", "RUST")) or key in ("HOME", "TMPDIR")},
        "runs": [],
    }

    def run(label, name):
        command = ["/usr/bin/time", "-p", str(binaries[label]), "improve",
                   str(args.spec.resolve()), "--single-objective", "--seconds", str(args.seconds),
                   "--execution-profile", "practical", "--front", str((args.out / (name + ".json")).resolve())]
        load = subprocess.check_output(["ps", "-axo", "pid,pcpu,comm"], text=True)
        (args.out / (name + "-load.txt")).write_text(load)
        start = time.perf_counter()
        with (args.out / (name + ".log")).open("w") as log:
            result = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=False)
        manifest["runs"].append({"label": label, "name": name, "command": command,
                                 "wall_seconds": time.perf_counter() - start,
                                 "exit_code": result.returncode})
        (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        return result.returncode == 0

    # Both pilots are retained to establish matched success or failure.
    pilots = [run(label, "pilot-" + label) for label in binaries]
    if not all(pilots):
        raise SystemExit("Pilot failed: no completed-search performance claim or timed repetitions.")
    # Three ABBA blocks provide six matched pairs, balancing order drift.
    for block in range(3):
        for position, label in enumerate(("main", "candidate", "candidate", "main")):
            if not run(label, f"block-{block + 1}-{position + 1}-{label}"):
                raise SystemExit("Timed run failed: report partial evidence, not a speedup.")


if __name__ == "__main__":
    main()
