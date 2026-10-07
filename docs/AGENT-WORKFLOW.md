# Dust agent workflow — implemented (whole-asset compose + bulk patch)

Status: implemented in source (`src/asset.rs`, `src/protocol.rs`, `src/io.rs`,
`src/engine.rs`, `src/main.rs`); verified on headless binary
`evidence/agent-workflow-sheet-fixed/bin/dust-agentic-headless`
SHA256 `3f5df13c58de7bf83cddd5fa4ded2945f665b07aec2849d3cf03f128317d8081`
(manifest `.delegation/agent-workflow-source-manifest-6.json`).
Headless proof (distinct suites, fresh dirs, raw logs in
`evidence/agent-workflow-sheet-fixed/`): cargo headless 79 (1+14+26+33+5),
workflow blackbox 55/55, legacy conformance 79/79 skips 0, exports 27/27.
Bridge MCP art (`evidence/agent-workflow-art-mcp/live/`, 24x24 16-frame courier)
was created via persistent stdio JSONRPC bridge on prior binary
`366c908b…1bab0e0` (direct native OpenCode catalog unavailable — `search`
returned 0 items), then reopened and rectangular-regressed on the new binary
(`evidence/agent-workflow-final-review/workspace-fresh/`, 27x19 y=10 fix
proven, jail held). Prior GUI/platform proof is older source and is not
extended to these features. No release/GUI rebuild, no CI, no perf claims.
This doc is the exact
implemented contract; where it differs from the earlier draft, this file wins.

## 1. Tools (MCP `tools/call` ≡ CLI `run` JSONL)

Legacy 12 preserved verbatim: `document_new/info/open/save`, `edit` (23 ops),
`pixels`, `preview`, `import_png`, `export`, `undo`, `redo`, `command_schema`.
New additive tools: `asset_compose`, `asset_patch`, `asset_schema` (total 15).
`command_schema` still returns only the `Command` schema. `dust schema`
(default) prints `tools/list`; `dust schema asset` prints asset schemas.

## 2. `asset_compose` — one-call whole asset

Requires `expected_revision` (must equal current) **and** explicit
`"replace": true`. There is no `mode` flag (the draft's `mode`/`replace`
pair was contradictory). One success = one undo step (`revision+1`); any
failure = zero mutation (doc/revision/history/path unchanged).

Required: `name` (1..256 bytes), `width/height` (1..4096),
`palette` (1..256 RGBA), `layers` (1..128, unique names), `frames` (1..1024,
each `duration_ms` 10..60000). Optional `tags` (default `[]`), `dry_run`,
`preview`. `deny_unknown_fields` everywhere. Preflight checks dimensions,
`w*h*layers*frames ≤ MAX_PIXELS (16_777_216)`, and compact-char volume before
any allocation.

Frames: `{"duration_ms", "cels"?: {layerName: Cel}, "copy_from"?: earlierIndex}`.
`copy_from` clones all cels by `Arc` (cheap), then `cels` overrides apply
sparsely. Missing layer entry = transparent. Unknown layer name errors with
candidates.

Cel (exactly one kind): `{"indexed": [...], "x"?, "y"?}`,
`{"symbol": {"rows", "legend"}, "x"?, "y"?}`, `{"fill": palIdx}`,
`{"empty": true}`, `{"copy_from": earlierFrameIdx}`.

- `indexed` rows: chars `0-9`=0..9, `a-z`=10..35, `A-Z`=36..61.
  `.`/`_` = transparent **WRITE** (clears, so patches can erase).
  Index must be `< palette.len()`. Rows clip at canvas like `Stamp`.
- `symbol` rows: per-cel `legend` maps ANY single char to ANY palette index
  (`0..palette.len()-1`, so indexes 62..255 are reachable here).
  `' '` (space) always **SKIPS** (preserves). Every other char must be in the
  legend; unmapped char errors with `row/col`. `.` has no special meaning here.
- Consequence: `indexed` addresses only palette 0..61 directly; a 256-color
  palette is still legal and high indexes use `symbol`.

## 3. `asset_patch` — ordered atomic bulk edit

`{"expected_revision", "ops": 1..256, "dry_run"?, "preview"?}`.
Ops resolve against the **current candidate at each op**: later ops see
earlier clones/renames/tags. Scratch until whole success, then one commit
(`revision+1`) or zero on any failure (`op {i} ({name}): …` with field path).
Locked layers and frame/logical limits enforced throughout.

Selectors:

- Layer: `3` or `{"name": "cape"}`. Unknown name lists candidates; duplicate
  names require an index (never guessed).
- Single frame: `3`, `{"tag": "walk", "offset": 2}`, or
  `{"tag": "walk", "position": "first"|"last"}` (`offset`/`position` exclusive;
  bare `{"tag"}` = first).
- Frame set: `3`, `[0, {"tag":"walk","offset":1}]`, `{"range": [a,b]}`
  (inclusive), `{"tag": "walk"}` (whole tag), `{"all": true}`. In set context
  bare `{"tag"}` means the whole range (unambiguous by position).

Ops (`op` tag, `deny_unknown_fields`):

- `set_durations{frames, duration_ms}`.
- `clone_frames{from, repeat?=1, reverse?=false, durations? (=cloned count),
  tag? (new tag over appended range)}`. Appends only, `Arc`-shared cels.
- `stamp_cel{frame, layer, x?=0, y?=0, indexed?|symbol?}` — sparse write,
  preserves unspecified pixels (`' '` skips; `.` clears).
- `set_cel{frame, layer, cel}` — full replace (transparent base, then compact
  `indexed/symbol/fill/empty/copy_from`).
- `transform_cel{frames, layer, kind: flip_x|flip_y|rotate90, rect? (=canvas)}`.
  `rotate90` still requires square.
- `move_cel{from_frame, from_layer, to_frame, to_layer, x?=0, y?=0, cut?=false}` —
  whole-cel copy with offset/clip; `cut` clears source.
- `set_layer{layer, name?/visible?/locked?/opacity?}`, `add_layer{name}`,
  `set_tags{tags}` (full replace), `set_palette{palette}`,
  `rename{name}`, `resize{width,height,scale?=false}`.
- `remap{mappings: [{from?|from_index?, to?|to_index?}], frames?, layers?}` —
  real RGBA pixel rewrite (engine stores RGBA; indexes resolve via candidate
  palette now). Mappings apply **simultaneously** (A↔B swap safe). Duplicate
  source with contradictory dest rejects. Scoped (`frames`/`layers`) rewrites
  pixels only; global rewrites pixels + palette.
- `extract_palette{frames?, layers?, from_composite?=false}` — first-seen
  unique RGBA order; raw cels by default, composites when true. `>256` rejects
  (never silent quantize). GPL alpha note: `parse_gpl` yields opaque RGB;
  `palette_gpl` omits alpha by format design.
- `import_gpl{path}` — workspace-confined GPL read (same jail as all file IO).
- `raw{commands: Command[]}` — low-level escape for full `edit` parity
  (reorder/delete/canvas ops with indices resolved at that op).

## 4. `dry_run`, stats, preview transport

`dry_run:true` runs identical resolution/validation/candidate build and
renders preview scratch, but commits nothing (revision/history/path/dirty and
pixel hash unchanged). Returns compact `plan` (counts, `predicted_revision =
rev+1`, no pixel arrays), `stats` (raw-cel `cels_written`/`pixels_set`
vs composite hash — never huge arrays or misleading counts), `diff`, and
`candidate_hash`.

Preview (`preview{contact_sheet:true, columns?=n, scale? (1..8), padding?=0,
tag?|range?|frames?}`): malformed options reject **before** commit; valid but
overbudget (`cols≤16`, longest side `≤2048`, sheet `≤MAX_PIXELS`, encoded PNG
`≤2MiB`) omits the image with `preview_omitted`/`preview.omitted` reason while
the mutation still succeeds. Rendered scratch before commit so a preview fault
cannot masquerade as mutation failure. MCP returns native `image` content +
compact metadata (`structuredContent` has **no** base64); CLI `run` embeds
`preview.data` base64 (no implicit file writes). `preview` tool gained the same
contact-sheet mode compatibly (`preview{contact_sheet:true,…}`); single-frame
`preview{frame,scale}` unchanged.

## 5. Exports (filtered, safe)

`asset_compose`/`asset_patch` never write files. Explicit `export` is the IO job:

- `png`: `frame` (int or `{"tag",offset|position}`) or `tag` (first of tag),
  `layers?` (indices/names), `scale?` 1..32 (default 1, nearest-neighbor).
- `sheet`/`gif`: exactly one of `tag` (whole tag), `frame_range [a,b]`
  inclusive, `frames` (ordered list of indices/tag-selectors), else all frames;
  plus `layers?`, `scale?` 1..32, existing `columns/padding` (sheet).
- Tag metadata for subsets is reindexed/clipped: each original tag maps to the
  exported positions whose source lies inside it; empty tags omitted.
  Durations/order/transparency exact.
- `fail_if_exists:true` / `overwrite:false` opt-in guard (default legacy
  overwrite). Preflight order: workspace jail → sheet alias guards
  (`.json`/case/space policy) → selector/option validation → existence guard →
  journaled pair write. No filesystem-wide transaction is claimed; batch export
  tool intentionally absent (single `export` per call; failures return one
  actionable error, nothing half-written for the pair).

## 6. Limits

Request line ≤8MiB; compose ≤1024 frames/cels; patch ≤256 ops (`raw` inner
≤4096 commands); indexed/symbol chars ≤`MAX_PIXELS`; palette 1..256; durations
10..60000ms; layers 1..128; frames 1..1024; contact sheet cols ≤16/scale 1..8/
side ≤2048/PNG ≤2MiB; pixel reads 65536/call; history 64MiB shared-`Arc`.

## 7. Agent quickstart

`document_info → asset_compose (walk-cycle.jsonl line 1) → asset_patch
(line 2) → export sheet/gif/png (lines 3-5) → document_save`. Use
`asset_schema` for the exact JSON Schemas; `examples/walk-cycle.jsonl` is a
complete valid 3-layer/8-frame run (indexed + symbol + empty/fill/copy).
`dry_run` + contact sheet first for blind edits; re-`document_info` after
stale-revision conflicts (no server retry loop).

Limits truthfully: no tweening/AI infill/dither, no packed/trim/extrude
layouts, no `.aseprite` compat, no blend modes beyond normal alpha, no
server-side filesystem transactions.
