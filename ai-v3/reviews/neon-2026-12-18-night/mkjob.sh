#!/bin/bash
# mkjob.sh <pid>: make ai-v3/ds-night-<pid>/ with a full copy of the buildable workspace and BRIEF.md
set -e
pid=$1; root="/c/Users/hirom/Documents/tetris ai/ai-v3"; d="$root/ds-night-$pid"; n="$root/reviews/neon-2026-12-18-night"
mkdir -p "$d"; cd "$root"
cp Cargo.toml "$d/Cargo.toml"
cp Cargo.lock "$d/" 2>/dev/null || true
for x in core bench train; do mkdir -p "$d/$x"; (cd $x && tar --exclude=target --exclude='__pycache__' -cf - .) | (cd "$d/$x" && tar xf -); done
for x in ds-pcfind ds-stall-algo; do mkdir -p "$d/$x"; (cd $x && tar --exclude=target --exclude=run.log -cf - .) | (cd "$d/$x" && tar xf -); done
mkdir -p "$d/models/az" "$d/runs/az" "$d/runs/long1" "$d/runs/tune5"
mkdir -p "$d/models"; cp models/oracle_pred_r1.txt models/abort_a1.txt "$d/models/"; cp models/az/layout.json "$d/models/az/" 2>/dev/null || true
cp runs/az/* "$d/runs/az/" 2>/dev/null || true
cp runs/long1/env.sh "$d/runs/long1/"; cp runs/tune5/theta_snap_0850.json "$d/runs/tune5/"
cp AZ-DESIGN.md WAIT-THEORY.md "$d/" 2>/dev/null || true
mkdir -p "$d/ccbridge"; cp -r ccbridge/* "$d/ccbridge/"; sed -i "s|path = \"../../simulator/cold-clear-wasm\"|path = \"C:/Users/hirom/Documents/tetris ai/simulator/cold-clear-wasm\"|" "$d/ccbridge/Cargo.toml"
{ cat <<'PRE'
# Job brief (overnight run 2026-12-18; the lead designer is Neon, this brief is Neon's, verbatim below)

Ground rules for this job:
- This folder is a self-contained copy of the ai-v3 Rust workspace (crates core = v3core, bench, ds-pcfind, ds-stall-algo;
  ccbridge points at the real simulator/cold-clear-wasm crate, read-only: never edit it) plus train/ (Python), runs/, models/az/. Edit freely INSIDE this folder only.
  Never touch anything outside it, never use git, never use the GPU (CPU torch only for tests), no network.
- Build/test with: `cargo build --release` / `cargo test --release -p <crate>` (PATH may need $HOME/.cargo/bin);
  Python is `py -3.11`.
- When done, write results.md: every file you changed or created (paths relative to this folder), what you did per
  brief section, every test command and its pass/fail counts, measurements, and anything you could not do or decided
  differently (with the reason). Be honest about failures.
- Where the brief says "copy into the job folder", those files are already here (the whole workspace is copied).

PRE
cat "$n/brief_$pid.md"; } > "$d/BRIEF.md"
echo "$d"
