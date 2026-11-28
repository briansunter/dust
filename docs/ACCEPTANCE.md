# Dust validation

## Studio redesign · November 27, 2026

The signed macOS release opened Afterglow from the File menu in a blank studio. The live document reported a 96 × 64 sprite, four layers and six frames. Toggling the lighthouse eye changed its visibility through MCP. Selecting a swatch and painting changed the target pixel to the exact selected RGBA value. Adding a frame and using the header Undo restored the six-frame timeline. The Select tool opened the Selection inspector and Export settings opened the Project inspector. The native save dialog exported a six-frame GIF at 160 ms per frame. The edited project saved and the window closed cleanly. The native GPL picker also imported a two-color palette, verified against both expected RGBA values.

The macOS GUI-enabled suite passed 113 tests. The headless suite passed 85. Regression coverage includes opening the example over an edited document, immediate access to its new layer stack, fitting the workspace at 960 × 650 and 1440 × 900, and preserving manual zoom after a resize.

## Earlier November 27 validation

| Target | Result |
| --- | --- |
| macOS arm64 | The packaged release passed 79 protocol checks, 27 export checks and 55 whole-asset checks. The executable SHA-256 was `c628fcf6abf07d7f30d2c0fd32b0b58dcb27d92f7692f14053265f33f97ab307`. Bundle signature and property-list validation passed. |
| macOS studio | Opened the animated lantern, cut and pasted via keyboard, duplicated and saved a frame, toggled playback and onion skin, painted a stroke, and imported a GPL file through the native picker. The live MCP session returned the painted RGBA pixels. A separate process reopened the saved five-frame project and verified its palette and painted pixel. Cancelled an unsaved close, undid to the saved version, and closed with exit code 0. |
| Linux arm64 | Ran both Rust test configurations on Debian. Opened the X11 studio with Xvfb and software OpenGL. An MCP fill reached the displayed canvas with the exact expected RGB value. |
| Windows x86-64 | Cross-linked the GUI executable with MinGW. Native runtime validation remains open. |

Both macOS and Linux passed 111 GUI-enabled tests and 85 headless tests, including independent-process sheet recovery. The feature configurations share engine, I/O, and protocol tests. Formatting, both macOS Clippy configurations with warnings denied, and four packaging refusal tests passed.

## Historical build acceptance

Build: `evidence/final-gpl/Dust.app` (`2ad37dc9…e53e123a`),
manifest `.delegation/final-source-manifest-4.json`. No completion declared.

## Agentic whole-asset workflow (new source, headless-verified)

New binary: `evidence/agent-workflow-sheet-fixed/bin/dust-agentic-headless`
SHA256 `3f5df13c58de7bf83cddd5fa4ded2945f665b07aec2849d3cf03f128317d8081`
(manifest `.delegation/agent-workflow-source-manifest-6.json`).
Raw logs in `evidence/agent-workflow-sheet-fixed/`; verification in
`evidence/agent-workflow-final-review/verification.md`.

| Requirement | Status | Evidence |
|---|---|---|
| One-call compose + bulk patch + selectors/symbols/dry-run | Verified (headless) | Cargo 79 (1+14+26+33+5); blackbox 55/55; legacy conformance 79/79 skips 0; exports 27/27 — distinct suites, fresh dirs |
| Filtered rectangular sheet fix (row pitch used width) | Verified (headless) | 12x8/3-frame → 27x19, frame 2 at (1,10); fresh MCP reopen + rect regression in `evidence/agent-workflow-final-review/workspace-fresh/` |
| Bridge MCP art (persistent stdio JSONRPC, not native catalog) | Verified with honest transport | 24x24 16-frame courier `evidence/agent-workflow-art-mcp/live/` (compose rev0->1, stale reject, 5-op patch rev1->2, undo rev3/redo rev4, 5 exports); native catalog unavailable (`search` 0 items), bridge used; all 16 sheet cells + frame PNG exact, GIF timing/transparency exact (colors quantize, max diff 135), tags/durations exact |
| GUI/release rebuild for new features | Not done | No GUI link, no `Dust.app` rebuild, no CI (excluded); prior GUI/platform proof below is older source and is not extended to new features |

## Prior build acceptance (older source, not extended to new features)

| Requirement | Status | Evidence |
|---|---|---|
| Agent batch sprite + preview + exact pixels | Verified | Strict 79/79 zero-skips, `evidence/final-durable-acceptance/conformance-live/` |
| Human edit same doc, undo/redo history | Verified (engine) + native pending | 12 `ctx.run` shortcut tests; pointer proof on prior build `evidence/opencode-pointer-final/acceptance.md`; focused-native shortcuts pending |
| Stale/invalid/locked/malformed fail cleanly | Verified | Strict 79/79 revision/conflict/bounds asserts |
| Save/reopen + conflict detection | Verified (headless) | Atomic + lock + journal; crash test below; save-failure panel unit-only |
| PNG/sheet/GIF dims/pixels/order/timing | Verified | Exports 27/27, demo 16/16 (`demo-live/`), artist 24/24 (`artist-live/`) |
| MCP discovery + real client reqs/errors/images | Verified | Strict harnesses via packaged binary, SHA-pinned |
| Native canvas/palette/layers/timeline/dialogs/keyboard | Partial | Proven on prior build; FINAL: filterless GPL dialog + bounds test, `consume_key` + Cmd+O/Cmd+Shift+S; pending: GPL select, 960×650 resize, `.app` double-click, new-binary close + focused shortcuts (capture `cgWindowNotFound`, no final GUI inputs delivered) |
| Crash between sheet renames | Verified (headless) | SIGKILL×2, withheld-lock release/journal, fresh restore old/new, FINAL CLI `run ok:true`; `evidence/final-durable-acceptance/raw-crash.log` + `crash-fixtures/` (before-kill bytes asserted in-test) |
| OS startup | Verified (prior build) | `get_app_state` session-start / bare argv = LaunchServices equivalent; double-click unverified |
| macOS FINAL headless | Verified | 86/62, fmt/check/clippy clean, 79/79 + 27/27, demo/artist/crash/perf |
| Linux | FINAL headless verified, GUI blocked | Manifest-4 local `nix-test`: 86/62 + 79/27 zero-skips + canonical crash, binary `d118d8c4…` preserved; GUI render/paint blocked (guest NoSpace); prior manifest-2 Xvfb synthetic proof preserved |
| Windows | Build-only (prior), runtime never | Prior GNU GUI/headless crosslink; production rebuild pending; no native executor; no CI |
| Performance (measured, not budgeted) | Measured | Median 0.31 ms, p95 0.34 ms; 50-batch vs 50×1 0.27/2.22 ms (8.4× one comparison); save 30.2 / open 8.6 / PNG 4.8 / sheet 25.2 / GIF 37.7 ms; `evidence/final-performance/measurements.json` |
| CI | Excluded by request | No CI; not a gap |

Out of scope (never promised): `.aseprite` compat, tilemaps, indexed-pixel
storage, blend modes beyond normal alpha, packed atlases, mobile/browser,
Aseprite feature parity.
