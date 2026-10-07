# Dust — agent-first pixel-art editor

Dust is a Rust pixel-art editor for AI agents and human artists: sprites,
layers, animation frames, palettes, and game-ready exports. Agents use a
local stdio MCP server or a JSONL CLI against the same editing engine the
native studio uses, so human and agent edits share exact pixel semantics.

## Quick start

```sh
mkdir -p ./art
cargo run -- --workspace ./art studio   # native studio (default features)
```

Headless (no display needed):

```sh
mkdir -p ./art
cargo run -q --no-default-features -- --workspace ./art run < script.jsonl
cargo run -q --no-default-features -- --workspace ./art mcp
cargo run -q --no-default-features -- --workspace ./art schema
cargo run -q --no-default-features -- --workspace ./art demo
```

`--workspace` is the only directory agent file operations may touch.
Native file dialogs (studio open/save/export) represent the human's own
file selection and are not restricted to the workspace.

## Agent workflow

1. `document_new` (or `document_open`), then `document_info` for the
   compact state and current `revision`.
2. `edit` with `expected_revision` from step 1. Coordinates are integer
   pixels from the top-left, colors are `[r,g,b,a]`, frame/layer indices
   are zero-based. Prefer one batch of strokes/shapes/stamps per round
   trip — a batch is atomic and becomes a single undo step.
3. `pixels` for exact regional RGBA reads (max 65536 pixels per call) or
   `preview` for a scaled PNG image.
4. `undo`/`redo`, `document_save`, `export` (`png`, `sheet`, `gif`,
   `palette`), `import_png` (optionally sliced into `[w,h]` cells).

`examples/lantern.jsonl` builds a 4-frame sprite end to end:

```sh
cargo run -q --no-default-features -- --workspace ./art run < examples/lantern.jsonl
```

### Whole-asset agentic workflow (new, headless-verified)

Status: implemented in source (`src/asset.rs`, `src/protocol.rs`, `src/io.rs`);
verified on headless binary
`evidence/agent-workflow-sheet-fixed/bin/dust-agentic-headless`
SHA `3f5df13c58de7bf83cddd5fa4ded2945f665b07aec2849d3cf03f128317d8081`:
cargo headless 79 (1+14+26+33+5), workflow blackbox 55/55, legacy
conformance 79/79, exports 27/27 — distinct suites, fresh dirs, raw logs in
`evidence/agent-workflow-sheet-fixed/`. Prior GUI/platform proof is older
source and is not extended to these features. No release/GUI rebuild, no CI.
Direct native OpenCode catalog was unavailable during verification; art proof
(`evidence/agent-workflow-art-mcp/live/`, 24x24 16-frame courier, bridge
session with stale-reject, bulk patch, undo/redo, 5 exports) used a persistent
stdio JSONRPC bridge (one owned `mcp` process), reported honestly.
Full contract: `docs/AGENT-WORKFLOW.md`; verification:
`evidence/agent-workflow-final-review/verification.md`.

- One-call compose: `document_info` → `asset_compose` with `expected_revision`
  + `"replace": true` (no `mode` flag). One success = one undo step
  (`revision+1`); any failure = zero mutation. See
  `examples/walk-cycle.jsonl` (3-layer/8-frame valid run).
- Bulk patch: `asset_patch {expected_revision, ops: 1..256}` — ops resolve
  against the candidate at each op (later ops see earlier clones/renames/tags);
  one commit or zero. `raw.commands` inner ≤4096.
- Symbols/skip: `indexed` chars `0-9a-zA-Z` = palette 0..61, `.`/`_` = transparent
  WRITE (clears, so patches can erase). `symbol` per-cel `legend` maps any char
  to any palette index (high indexes 62..255 reachable here); `' '` SKIPS
  (preserves); every other char must be in legend; `.` has no special meaning.
- Selectors: layer `3` or `{"name"}`; single frame `3` / `{"tag",offset|position}`;
  frame set `3` / list / `{"range":[a,b]}` / `{"tag"}` / `{"all":true}`.
  Unknown names list candidates; duplicate names require an index.
- Conflicts/dry-run: stale `expected_revision` rejects without mutation
  (re-`document_info`, no server retry loop). `dry_run:true` validates +
  renders scratch, commits nothing, returns `plan`/`stats`/`diff`/`candidate_hash`.
- Bounded previews: `preview{contact_sheet:true, columns≤16, scale 1..8,
  side≤2048, PNG≤2MiB}`; overbudget omits image with `preview_omitted` reason
  while the mutation still succeeds. MCP returns native `image` content
  (no base64 in `structuredContent`); CLI `run` embeds `preview.data` base64.
- CLI/schema/exports: `dust schema` prints `tools/list` (15 tools: legacy 12 +
  `asset_compose`/`asset_patch`/`asset_schema`); `dust schema asset` prints asset
  schemas; `asset_schema{kind}` same over MCP. `asset_compose`/`asset_patch`
  never write files; explicit `export` does (`png`/`sheet`/`gif`/`palette`,
  `tag`/`frame_range`/`frames`, `layers`, `scale` 1..32,
  `fail_if_exists`/`overwrite:false` guard).

## MCP client setup

Any MCP client that can spawn a local stdio server works. The server
speaks JSON-RPC 2025-11-25 on stdout (diagnostics go to stderr) with
`initialize`, `tools/list`, and `tools/call`.

Claude Code example (`.mcp.json` in your project):

```json
{
  "mcpServers": {
    "dust": {
      "command": "/path/to/dust",
      "args": ["--workspace", "/path/to/art", "mcp"]
    }
  }
}
```

Shared live session with the studio (human + agent on one document): the
client configuration itself must start Dust with `studio --mcp` — a second
client cannot attach to an already-running studio window.

```json
{
  "mcpServers": {
    "dust-studio": {
      "command": "/path/to/dust",
      "args": ["--workspace", "/path/to/art", "studio", "--mcp"]
    }
  }
}
```

Each MCP client owns its stdio session: the configured command starts a
fresh Dust process (headless `mcp`, or `studio --mcp` with a visible
window), and that process's in-memory document is the session the client
edits. The human works in the window that the client's command opened;
pointing another client at the same workspace directory starts a separate
session, it does not join the first window.

## Semantics worth knowing

- Batches are atomic: a failed command rejects the whole batch and the
  document, revision, and history are unchanged. `edit` requires an
  explicit `expected_revision` (read it from `document_info` first); a
  missing, null, or stale revision is rejected without mutation. The
  studio's toolbar, canvas, and console commands carry the revision the
  window acted on, so a concurrent agent edit fails the click instead of
  applying stale frame/layer indices.
- Locked layers reject edits; global operations (`replace_color`,
  `resize`) require all layers unlocked.
- Undo/redo history shares one ~64 MiB budget counted in unique cel bytes
  (duplicated unchanged frames cost almost nothing). Each operation keeps
  only the history its inverse needs — one-step undo after an edit or redo,
  one-step redo after an undo — and prunes the opposite side oldest-first.
  The bounded exception is a single newest snapshot larger than the whole
  budget, which is still kept for one-step history.
- Tags name **positional** timeline ranges. Deleting a frame shifts/clips
  ranges; **moving a frame reorders content only and leaves every tag
  range unchanged**. The studio timeline has ◀ Move / Move ▶ buttons with
  this behavior.
- The studio clipboard captures **immutable pixels**: copying never
  aliases live cels, and paste works across frames and layers through the
  `paste` engine command (also available to agents) with clipping.
- Saves are atomic (temp file + rename) with cooperative locking; saving
  the currently opened file detects concurrent writers and refuses to
  overwrite instead of losing changes.
- GIF exports quantize timing to centiseconds (±10 ms) and palettes to
  GIF limits; GPL palettes omit alpha by format design. Sheet PNG+JSON are
  committed as a cooperating pair under an exclusive lock with a journal:
  both payloads are prepared first, and a failure or crash between the two
  renames is recovered by the next export to the same pair (completed
  pairs are kept, otherwise the old matched pair is restored). A crash
  strictly between the renames leaves PNG-new/JSON-old on disk until that
  recovery runs. A corrupt journal blocks the pair with an error naming the
  journal and the recovery route (verify the matched pair, delete the
  journal, retry — or export under a fresh name) instead of guessing.
  Sheet JSON records
  frame rectangles in row-major order with durations and forward tags.
- Agent file confinement is best-effort path validation, not OS
  sandboxing: `..`, absolute paths, and symlinks that currently resolve
  outside the workspace are rejected, and lock/journal sidecars refuse
  symlinks outright — but an adversarial writer replacing directories
  between the check and the write (TOCTOU) can still redirect access.
- Limits: 4096 px per side, 128 layers, 1024 frames, 16.7M cel pixels per
  document, 4096 commands and 65536 pixels per request.

## Native studio validation (executed)

Native proof via open-computer-use MCP (global pointer mode) on `evidence/opencode-native-final/Dust.app` — see `evidence/opencode-pointer-final/acceptance.md` and `evidence/opencode-pointer-final/live/` (exports, save file). Current final build `evidence/final-gpl/Dust.app` (`2ad37dc9…e53e123a`, manifest `.delegation/final-source-manifest-4.json`): compiled 86 default (lib 25 / engine 26 / io 30 / protocol 5) + 62 headless (1/26/30/5), fmt + check + clippy `-D warnings` clean both features; strict conformance 79/79 + exports 27/27 zero-skips SHA-pinned; demo 16/16 decoded (`evidence/final-durable-acceptance/demo-live/`); artist 24/24 decoded via FINAL MCP (`evidence/final-durable-acceptance/artist-live/`); real-PID crash SIGKILL×2 with withheld-lock release/journal + fresh production restore old/new + actual FINAL CLI `run ok:true` (`evidence/final-durable-acceptance/raw-crash.log`, post-recovery fixtures preserved; before-kill bytes asserted in-test, not raw snapshots). Shortcuts use per-event `consume_key` dispatch (12 `ctx.run` tests; Cmd+O / Cmd+Shift+S implemented; focused-native test pending). GPL Import dialog is filterless with `parse_gpl` 1..256 validation + bounds test (native select pending). Natively proven (prior pills, unchanged semantics): 8x8 drag selection, pencil/line/rect/ellipse/fill/erase/pick exact pixels, immutable cross-layer/frame clipboard, Add/Duplicate/Delete/Undo/Redo/Merge, playback/move, lock, Cmd+S panel + existing-path save + conflict refusal, TRUE GUI Open of 12x12/3-layer/3-frame fixture with exact pixels (no API call), GPL/PNG/sheet+JSON/GIF exports via OS panels, dirty-close prompt. FIXED: window close formerly aborted exit -6 (`_NSTouchBarFinderObservation` NSRangeException, winit 0.30.13 teardown) via narrow vendored backport of upstream winit PR #4728 — Cancel/Discard/save-close/console all exit 0 on the fixed source (`evidence/close-fixed/acceptance.md`); new-binary native close re-proof pending. Normal app OS startup proven on prior `ba099…` via MCP `get_app_state` session-start / bare argv (OS LaunchServices equivalent, not literal Finder double-click); `.app` double-click open still unverified. Pending (not claimed): native GPL-import file select, 960×650 resize, `.app` double-click open, new-binary native close + focused shortcuts. Linux executed on prior manifest-2/`ba099…` production plus FINAL manifest-4 headless (86/62, 79+27, canonical crash — see Platforms); FINAL Linux GUI render blocked (guest NoSpace) and Windows native runtime unverified. CI excluded.

1. `dust --workspace ./art studio` opens the dark workspace; paint with
   pencil/eraser/fill/line/rectangle/ellipse, brush sizes, symmetry.
2. Select a region, Copy/Cut/Paste across frames and layers; transparent
   pixels must overwrite exactly.
3. Add/duplicate/delete/reorder frames with ◀ Move / Move ▶, change
   durations, toggle onion skin, play with Space; tags survive reorder
   positionally and update on delete.
4. Palette: click to pick, + Swatch, Set, Delete, Replace in art,
   From canvas, Import/Export GPL.
5. Layers: add/rename/reorder/visibility/opacity/lock/delete/merge down.
6. Unsaved-change dot, Save/Save-as/Open prompts, PNG import, sheet/GIF/
   PNG/GPL export, `{ } Commands` console batch, `?` help, keyboard map.

## Platforms and startup

Source targets macOS, Windows, and Linux. CI setup is excluded at the user's request.
Current FINAL `2ad37dc9…e53e123a` (manifest-4): macOS strict 79/79 + 27/27 zero-skips, demo 16/16, artist 24/24 — see `evidence/final-durable-acceptance/acceptance.md`. Linux FINAL verified on local `nix-test` VM (manifest-4 source 231/231 local+guest): 86 GUI / 62 headless, fmt/check/clippy clean both features, strict 79/79 + 27/27 zero-skips on debug binary `d118d8c4…` (preserved at `evidence/local-linux-final/bin/dust-linux-aarch64`), real-PID crash SIGKILL×2 + canonical-CLI recovery — see `evidence/local-linux-final/acceptance.md`. Linux GUI render/paint remains blocked (stopped-guest disk full, Mesa fetch NoSpace); Mac capture `cgWindowNotFound` delivered no final GUI inputs. Prior production `ba099f0b…5ae93` (manifest-2): macOS full native + strict 79/79 + 27/27; Linux (`nix-test` VM: 78 GUI / 60 headless, strict 79/79 + 27/27 on binary `bee061d6…`, Xvfb render with xdotool 960×650 paint/undo as synthetic-input proof) — see `evidence/platform-final-rerun/acceptance.md`. Windows: prior manifest-2 GUI + headless `.exe` GNU crosslink proved (build proof only); current production rebuild pending remote; Windows native runtime always unverified. Pending gates: FINAL Linux GUI render/paint, Windows native runtime + production rebuild, Mac native GPL-import select / 960×650 resize / `.app` double-click open / new-binary close + focused shortcuts.

- macOS: `sh scripts/package-macos-app.sh` builds release and assembles
  `dist/Dust.app` (binary + Info.plist, ad-hoc signed when `codesign` is
  available). Launch with `open dist/Dust.app`; an unsigned bundle may
  need right-click → Open on first launch. The executable also runs
  directly: `./dist/Dust.app/Contents/MacOS/dust --workspace ./art studio`.
- Linux: install X11/Wayland, OpenGL, GTK, and pkg-config development packages, then `cargo run -- --workspace ./art
  studio`.
- Windows: `cargo run -- --workspace .\art studio`.
