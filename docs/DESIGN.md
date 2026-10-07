# Dust — design specification summary

## Product

Dust is a Rust pixel-art editor for AI agents and human artists. It supports the core game-art workflow: create sprites, organize layers, animate frames, manage palettes, and export game-ready sprite sheets. Humans use a native studio; agents use structured commands against the same editing engine.

The defining requirement is that an agent can create, inspect, revise, and export art without mouse automation. Human edits and agent edits must have identical pixel semantics and be safely reversible.

## Target platforms and GUI

Initial targets are macOS, Windows, and Linux desktop, plus a headless CLI/MCP executable. Use **egui/eframe** for the native interface and a framework-independent Rust core. Compile the GUI as an optional feature so automation does not need a graphics environment.

Egui's custom canvas painting, portable native integration, and repaint-on-demand behavior suit an interactive art tool. Iced and Slint were considered as alternatives. Browser and mobile applications are outside the initial delivery.

## Human studio

Use a compact dark workspace with muted green accents, a central pixel canvas, tools on the left, palette and layers on the right, and an animation timeline below. Keep project name, save state, errors, and current operation visible.

- **Canvas:** nearest-neighbor rendering, zoom, pan, transparency checkerboard, optional pixel grid, selection outline, and coordinate feedback.
- **Drawing:** pencil, eraser, flood fill, eyedropper, connected strokes, lines, rectangles, ellipses, brush sizes, and horizontal/vertical symmetry.
- **Editing:** rectangular selections, copy/move, clear, flip, square-region quarter turns, canvas resize, and nearest-neighbor scaling.
- **Layers:** rename, reorder, visibility, opacity, locking, deletion, and normal-alpha merge down.
- **Animation:** blank/duplicate/delete/reorder frames, frame durations, playback, previous-frame onion skin, and named frame-range tags.
- **Color:** RGBA selection, palette swatches, palette replacement, global color replacement, and palette export.
- **Project workflow:** new/open/save/save-as, PNG import, asset export, undo/redo, keyboard shortcuts, and unsaved-change prompts.
- **Agent handoff:** a JSON command console and optional live MCP connection to the document open in the studio.

## Agent interface

Expose a local **stdio MCP server** and a **JSONL CLI**. Starting the studio with MCP enabled lets the client and human edit one shared in-memory session.

The agent workflow is:

1. Create or open a project.
2. Read compact document information and its current revision.
3. Submit a batch of drawing or structural commands with `expected_revision`.
4. Inspect exact regional RGBA pixels or a scaled PNG preview.
5. Revise, undo/redo, save, and export.

Tool families cover document creation/info/open/save, atomic edits, regional pixel reads, image previews, PNG/sheet import, asset export, history, and command-schema discovery. Schemas specify zero-based frame/layer indices, top-left integer coordinates, and `[r,g,b,a]` colors.

For efficiency, agents can draw shapes or stamp character grids with a character-to-color map instead of issuing one call per pixel. Multiple operations execute in one round trip and form one undo step. Summaries omit full pixel buffers; precise reads are regional and bounded.

## Core architecture and document model

| Component | Responsibility |
| --- | --- |
| `engine` | Document invariants, raster operations, compositing, transactions, revisions, history |
| `io` | Versioned project persistence, PNG import, sprite-sheet slicing, PNG/GIF/JSON/GPL exports |
| `protocol` | Session ownership, MCP/JSONL dispatch, tool schemas, workspace path validation |
| `gui` | Native interaction, canvas display, inspectors, timeline, dialogs, command console |
| `main` | Studio, MCP, JSONL, schema, and demo entry points |

A document contains a version, name, canvas dimensions, ordered layers, frames, RGBA palette, and animation tags. Each frame holds a duration and one pixel cel per layer. Cels use shared copy-on-write buffers so duplicating an unchanged animation frame avoids copying its pixels immediately.

The initial color model is RGBA with normal alpha compositing. Palettes are editing aids; pixels are not stored as palette indices. Tags name inclusive frame ranges; initial playback/export direction is forward.

## Transaction and persistence rules

- Validate an entire edit batch on a candidate document before committing it. A failed operation leaves the original document unchanged.
- Reject stale expected revisions. Increment the session revision for successful edits and history changes.
- Make each agent batch and completed human gesture a single undo step. Bound history retention.
- Respect locked layers and reject invalid dimensions, frame/layer references, durations, and oversized inputs.
- Save projects through temporary files and atomic replacement. Lock cooperating saves and detect changes to the opened file before overwriting it.
- Restrict agent file operations to the explicitly configured workspace, including symlink resolution. Native file dialogs represent the human's file selection.
- Reserve stdout for protocol responses; send diagnostics to stderr.

## Asset pipeline

The `.dust` project format preserves editable layers, frames, timing, palette, and tags. It is an original versioned JSON format, not an Aseprite binary file.

Export targets:

- **PNG:** one composited frame with transparency.
- **Sprite sheet:** a regular grid with configurable columns and padding, plus JSON frame rectangles, source sizes, durations, and animation tags.
- **GIF:** looping animated preview using frame timing, subject to GIF palette, transparency, and timing limitations.
- **GPL:** RGB palette exchange; alpha is omitted by that format.

Import PNG as a single frame or slice a uniformly sized sprite sheet into frames in row-major order. Packed atlas generation and `.aseprite` import/export are outside the initial scope.

## Performance design

Keep drawing deterministic and integer-based. Use direct pixel buffers, copy-on-write cels, batched commands, bounded allocations, cached canvas textures, and nearest-neighbor scaling. Repaint on interaction, animation, or live document changes.

Initial limits are 4,096 pixels per canvas side, 128 layers, 1,024 frames, and 16,777,216 total cel pixels per document. Limit request size, command count, and pixel-read size separately. These are admission limits, not measured performance guarantees. Benchmarks must cover editing, compositing, large timelines, serialization, and export before making speed claims.

## Acceptance criteria

A verified delivery must demonstrate:

1. An agent creates a multi-layer animated sprite in a compact batch, previews it, and reads back exact pixels.
2. A human edits that same document in the native studio; undo/redo preserves the intended history.
3. Stale revisions, invalid commands, locked-layer edits, and malformed inputs fail without partial mutation.
4. Saving and reopening preserves every editable document field and pixel; conflicting disk changes are detected.
5. PNG, sheet metadata, and GIF exports have verified dimensions, pixels, ordering, and timing within format limits.
6. MCP discovery and real client requests work through the executable, including errors and image responses.
7. Native canvas, palette, layers, timeline, dialogs, and keyboard workflows pass interaction and visual review.
8. Platform builds and runtime checks are recorded separately for macOS, Windows, and Linux. CI setup is excluded at the user's request.

## Delivery status

Research, the implementation plan, and Rust source for the core, IO,
CLI/MCP, and native studio have been written. Current FINAL build
`evidence/final-gpl/Dust.app` (`2ad37dc9…e53e123a`, manifest-4): 86
default / 62 headless compiled tests (lib 25 incl. close-gate, engine 26,
io 30, protocol 5), fmt + check + clippy `-D warnings` clean both
features, strict conformance 79/79 + exports 27/27 zero-skips SHA-pinned,
demo 16/16 decoded, artist 24/24 decoded via FINAL MCP, real-PID
between-renames SIGKILL×2 with withheld-lock release/journal plus fresh
production restore old/new and actual FINAL CLI `run ok:true`
(`evidence/final-durable-acceptance/`), per-event `consume_key` shortcut
dispatch with 12 `ctx.run` tests (Cmd+O / Cmd+Shift+S implemented;
focused-native pending), filterless GPL Import dialog with 1..256 parse
validation + bounds test (native select pending). Prior production
`ba099f0b…5ae93` (manifest-2): 78/78 GUI + 60/60 headless, strict 79/79 +
27/27, artist 22/22, plus global-pointer native MCP proof in
`evidence/opencode-pointer-final/acceptance.md` (8x8 drag, tool endpoints
exact pixels, immutable clipboard, structural ops, TRUE GUI Open exact,
keyboard/OS-panel save with conflict refusal, GPL/PNG/sheet/GIF exports,
dirty-close prompt). FIXED: window close formerly aborted exit -6
(`_NSTouchBarFinderObservation` NSRangeException in winit 0.30.13 teardown;
prompt/save/discard UX correct) via narrow vendored backport of upstream
winit PR #4728 — Cancel/Discard/save-close/console exit 0 on the fixed
source; new-binary native close re-proof pending. Normal app OS startup
proven on prior `ba099…` via MCP `get_app_state` session-start / bare argv
(OS LaunchServices equivalent, not literal Finder double-click). Prior
Linux executed on `nix-test` VM (78/60, all gates clean, strict 79+27 on
`bee061d6…`, Xvfb render + xdotool 960×650 paint/undo as synthetic-input
proof); FINAL manifest-4 Linux headless now verified locally (86/62, all
gates clean, strict 79+27 zero-skips on `d118d8c4…` preserved at
`evidence/local-linux-final/bin/dust-linux-aarch64`, real-PID crash
SIGKILL×2 + canonical-CLI recovery — see
`evidence/local-linux-final/acceptance.md`). FINAL Linux GUI
render/paint remains blocked (stopped-guest root full, Mesa fetch
NoSpace); Mac capture `cgWindowNotFound` delivered no final GUI inputs.
Prior Windows GUI + headless `.exe` GNU
crosslink proved (build proof only); current production rebuild pending
remote; Windows native runtime always unverified. Measured performance on
FINAL (local Mac headless JSONL, `evidence/final-performance/`
`measurements.json`): workload median 0.31 ms, p95 0.34 ms; 50-batched vs
50×1 one comparison 0.27/2.22 ms (8.4× observed, scope-limited, not a
guarantee); save 30.2 ms / open 8.6 ms / PNG 4.8 ms / sheet 25.2 ms / GIF
37.7 ms. Pending and not claimed: FINAL Linux GUI render/paint (guest NoSpace), Windows native runtime + rebuild, Mac native GPL-import select / 960×650 resize / `.app` double-click open / new-binary close + focused shortcuts (capture `cgWindowNotFound` gave no final GUI inputs; CI setup is excluded). A parent-run
native first pass (packaged release .app via CUA) verified MCP/human shared
edits, exact pixel reads, undo/redo, and playback, and reproduced a
structural-control crash (stale snapshot indexing after layer add) plus
visual defects. Fixed in followup: snapshot resync after every structural
mutation with headless GUI regression tests, explicit dark theme,
ASCII-only labels, release-endpoint recording for quick drags, and compact
base64 project storage (legacy nested files still load) so no savable
project exceeds the load cap. The
specification describes the intended delivery and does not certify
Aseprite parity.

## Research references

- [egui and eframe](https://github.com/emilk/egui): native GUI integration and custom drawing.
- [Iced](https://iced.rs/) and [Slint](https://slint.dev/): alternative Rust GUI approaches.
- [Aseprite CLI documentation](https://www.aseprite.org/docs/cli/): reference workflows for sheets and metadata.
- [MCP stdio transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools): protocol and schema contracts.
