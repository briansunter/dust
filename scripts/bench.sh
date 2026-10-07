#!/bin/sh
# Reproducible benchmark: release headless build + timed JSONL workloads.
# Writes unique evidence to evidence/bench-<timestamp>.md. Never deletes.
set -eu
cd "$(dirname "$0")/.."
mkdir -p evidence
TS=$(date +%Y%m%d-%H%M%S)
OUT="evidence/bench-$TS.md"
cargo-storage build --release --no-default-features
python3 scripts/bench.py "$OUT"
echo "wrote $OUT"
