# Dust: research and implementation plan

Research date: 2026-10-04 (Hawaii).

## Decision

Build a Rust desktop editor with eframe/egui, a renderer-independent document engine, a JSON CLI and a local stdio MCP server. A single command model drives human and agent mutations. The native UI is optional at compile time, so batch/server use does not need a display.

Framework review: [egui](https://github.com/emilk/egui) offers custom painting, native macOS/Windows/Linux integration, accessibility via AccessKit and repaint-on-demand. [Iced](https://iced.rs/) is a viable cross-platform Rust alternative with a reactive architecture; egui's custom canvas and direct tool interactions fit this editor better. [Slint](https://slint.dev/) is a declarative alternative, especially for embedded interfaces. This is an engineering choice for this product, not a universal framework ranking. Pin a compatible egui 0.33 series in Cargo.lock and upgrade deliberately.

[Aseprite's CLI](https://www.aseprite.org/docs/cli/) establishes useful export conventions: per-frame durations, tags, layers, sheets and JSON metadata. Implement original code and a documented versioned `.dust` format; do not claim `.aseprite` compatibility. [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) uses newline-delimited JSON-RPC with stdout reserved for protocol messages. [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) support JSON schemas, structured results and image content.

## Delivery sequence

1. Deterministic RGBA document engine: bounded allocations, copy-on-write cels, layers, frames, tags, palette, drawing, selections, transforms, revision-checked atomic batches and undo/redo.
2. Durable project IO and asset pipeline: conflict-checked atomic saves, PNG import, sheet slicing, PNG frame/sheet + JSON export, GIF animation and palette files.
3. Agent surface: discoverable command schema, compact summary, regional pixel reads, ASCII stamp, batch, history, preview, file IO; real MCP stdio and JSONL execution.
4. Native studio: zoom/pan canvas, pencil/eraser/fill/line/rectangle/ellipse/selection/eyedropper, palette, layers, animation timeline/onion skin/playback, project dialogs, export, command console and shared live MCP state.
5. Verification: engine invariant/rollback/pixel tests, process-level CLI/MCP workflow, native pointer/keyboard interaction and screenshot review, performance probe, and local native validation. CI setup is excluded at the user's request.

## Acceptance and limits

A complete workflow must create a multi-layer animated sprite in one agent batch, inspect and preview it, save/reopen it, edit it by hand, undo/redo, and export a sheet+metadata and GIF with correct pixels and timing. Failed operations and stale revisions must leave the project unchanged. Implemented vs actually verified (FINAL `2ad37dc9…e53e123a`, manifest-4): engine/IO/protocol/GUI source complete; verified — compiled 86/62, strict 79/79 + 27/27 zero-skips, demo 16/16, artist 24/24, real-PID crash SIGKILL×2 + FINAL CLI recovery, `consume_key` shortcuts + Cmd+O/Cmd+Shift+S (focused-native pending), filterless GPL dialog + bounds test (native select pending), prior-OS startup + close-fix source (new-binary native close pending). Cross-platform source support is distinct from executed Windows/Linux validation (status: FINAL macOS headless verified per `docs/ACCEPTANCE.md`; FINAL Linux headless verified locally — 86/62, strict 79+27, canonical crash (`evidence/local-linux-final/acceptance.md`), GUI render blocked on guest NoSpace; prior manifest-2 `ba099…` macOS full + Linux 78/60 + strict 79+27 synthetic-input; Windows prior GNU crosslink only, production rebuild pending, native runtime never verified; Mac capture `cgWindowNotFound` gave no final GUI inputs — see `docs/ACCEPTANCE.md` for the matrix and remaining gates; completion is not declared). CI setup is excluded at the user's request. Mobile, browser delivery, tilemap world editing, Aseprite binary compatibility, blend modes beyond normal alpha, and commercial Aseprite feature parity are separate future projects.
