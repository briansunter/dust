#!/usr/bin/env python3
"""Reproducible Dust benchmark: drives the headless release binary over JSONL.

Workloads: large-canvas batch edit, 24-frame timeline build, regional pixel
read, preview compositing, save/load round-trip, PNG/sheet/GIF export.
Writes a markdown evidence file given as argv[1]. Fails loudly on any
protocol error so slow-or-broken runs cannot masquerade as results.
"""
import json
import platform
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def spawn(ws: Path):
    return subprocess.Popen(
        [
            "cargo-storage",
            "run",
            "-q",
            "--release",
            "--no-default-features",
            "--",
            "--workspace",
            str(ws),
            "run",
        ],
        cwd=ROOT,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        bufsize=1,
    )


def main(out_path: str):
    ws = Path(tempfile.mkdtemp(prefix="dust-bench-"))
    proc = spawn(ws)

    def call(tool, arguments):
        t0 = time.perf_counter()
        proc.stdin.write(json.dumps({"tool": tool, "arguments": arguments}) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        dt = time.perf_counter() - t0
        reply = json.loads(line)
        if not reply.get("ok"):
            raise RuntimeError(f"{tool} failed: {reply}")
        return reply["result"], dt * 1000.0

    rows = []
    # 1. Large canvas batch: 256x256 + full-canvas stamp + 64 strokes, one batch.
    _, dt = call("document_new", {"name": "bench", "width": 256, "height": 256})
    rows.append(("document_new 256x256", dt))
    stamp_rows = ["#." * 128] * 256
    strokes = [
        {
            "op": "stroke",
            "frame": 0,
            "layer": 0,
            "points": [[i, 0], [i, 255]],
            "color": [i % 256, 100, 200, 255],
        }
        for i in range(0, 256, 4)
    ]
    _, dt = call(
        "edit",
        {
            "expected_revision": 1,
            "commands": [
                {
                    "op": "stamp",
                    "frame": 0,
                    "layer": 0,
                    "x": 0,
                    "y": 0,
                    "rows": stamp_rows,
                    "colors": {"#": [10, 20, 30, 255], ".": [200, 200, 200, 255]},
                },
                *strokes,
            ],
        },
    )
    rows.append(("batch: 256x256 stamp + 64 strokes (1 undo step)", dt))
    # 2. Timeline: duplicate out to 24 frames.
    _, dt = call(
        "edit",
        {
            "expected_revision": 2,
            "commands": [
                {"op": "add_frame", "copy": 0, "duration_ms": 100} for _ in range(23)
            ],
        },
    )
    rows.append(("add 23 duplicate frames (CoW cels)", dt))
    # 3. Regional read + full composite preview.
    _, dt = call(
        "pixels",
        {"frame": 12, "rect": {"x": 0, "y": 0, "width": 64, "height": 64}},
    )
    rows.append(("pixels 64x64 region", dt))
    _, dt = call("preview", {"frame": 12, "scale": 1})
    rows.append(("preview composite 256x256 scale 1", dt))
    # 4. Save + reopen (fresh session) + exports.
    _, dt = call("document_save", {"path": "bench.dust"})
    rows.append(("save 256x256x24 project", dt))
    size_kb = (ws / "bench.dust").stat().st_size / 1024.0
    _, dt = call("document_open", {"path": "bench.dust"})
    rows.append(("open 256x256x24 project", dt))
    _, dt = call("export", {"path": "bench.png", "format": "png", "frame": 0})
    rows.append(("export PNG frame", dt))
    _, dt = call(
        "export", {"path": "bench-sheet.png", "format": "sheet", "columns": 6}
    )
    rows.append(("export sheet 24 frames + JSON", dt))
    _, dt = call("export", {"path": "bench.gif", "format": "gif"})
    rows.append(("export GIF 24 frames", dt))
    proc.stdin.close()
    proc.wait(timeout=120)

    gif_kb = (ws / "bench.gif").stat().st_size / 1024.0
    total = sum(v for _, v in rows)
    doc = {
        "machine": platform.platform(),
        "cpu": platform.processor() or "unknown",
        "python": platform.python_version(),
        "project_bytes_kb": round(size_kb, 1),
        "gif_bytes_kb": round(gif_kb, 1),
    }
    lines = [
        "# Dust benchmark",
        "",
        f"Machine: {doc['machine']} ({doc['cpu']}), python {doc['python']}",
        f"Binary: release headless (`--no-default-features`), workspace {ws}",
        f"Project file: {doc['project_bytes_kb']} KiB, GIF: {doc['gif_bytes_kb']} KiB",
        "",
        "| workload | ms |",
        "| --- | ---: |",
    ]
    for name, ms in rows:
        lines.append(f"| {name} | {ms:.1f} |")
    lines += [f"| **total measured** | **{total:.1f}** |", ""]
    Path(out_path).write_text("\n".join(lines))
    print("\n".join(lines))


if __name__ == "__main__":
    main(sys.argv[1])
