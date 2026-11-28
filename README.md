# Dust

Dust is a native pixel-art editor for drawing layered sprites and animating them frame by frame. The studio, JSONL command line, and local MCP server share one editing engine. A human can paint a frame while an agent inspects the same pixels or prepares the next edit.

![Dust studio editing the Afterglow lighthouse, with the palette, layers, and six-frame timeline visible.](docs/studio.png)

## Try the studio

Choose **File → Open example · Afterglow** in the studio to explore a six-frame lighthouse animation. Toggle its layers, scrub the tide, or paint a variation and save your own copy.

To create a four-frame lantern project on disk and open it from the repository root, run the following commands.

```sh
mkdir -p art
cargo run --locked -- --workspace art demo
cargo run --locked -- --workspace art studio art/lantern.dust
```

Run `cargo run --locked -- studio` to start with a blank 32 × 32 canvas. On macOS, `sh scripts/package-macos-app.sh` builds an ad-hoc signed bundle when signing is available. Open it with `open dist/Dust.app`. The packaging script accepts a fresh output path when a previous bundle already exists.

### Drawing and animation

| Task | Controls |
| --- | --- |
| Paint or erase | **B** pencil, **E** eraser, **G** fill, **I** eyedropper. Set size and mirror direction above the canvas. Choose the foreground color in **Paint**. |
| Draw a shape | **L** line, **R** rectangle, **O** ellipse. Toggle **Filled shapes** for rectangles and ellipses. |
| Select and transform | Drag with **M**, then copy, cut, paste, flip, or rotate. A quarter turn requires a square selection. **Escape** deselects. |
| Navigate the canvas | Scroll to zoom around the pointer, middle-drag to pan, or choose **Fit** to keep the whole sprite visible as the window resizes. |
| Animate | Add or duplicate a frame, edit its duration, and select its thumbnail. Arrow keys change frames. **Space** toggles playback. **Onion skin** shows the previous frame through transparent pixels. |
| Edit layers and colors | Use the inspector to reorder, merge, lock, hide, or change layer opacity. Pick a swatch to edit or replace it. Import and export GIMP palettes with the GPL controls. |
| Save and export | Use **File** for projects and PNG import. **Export** offers frame PNG, sheet PNG with JSON metadata, animated GIF, and GPL palette. Choose **Export → Export settings** to adjust sheet columns and padding. |

Use Cmd on macOS or Ctrl on Windows and Linux for **Z** undo, **Shift+Z** redo, **C/X/V** clipboard, **O** open, **S** save, and **Shift+S** save as. Clipboard pixels retain transparency and can be pasted onto a different frame or layer. The header shows **Edited** beside the project name while changes are unsaved.

## Script a sprite

The headless build works without a display. From a fresh process, run the included walk cycle to compose an eight-frame animation, extend it to sixteen frames, and export the project, sheet, GIF, and PNG.

```sh
mkdir -p art
cargo run --locked --no-default-features -- --workspace art run < examples/walk-cycle.jsonl
```

Each request and reply occupies one line. Read `ok` in each reply to detect an error. The process keeps its current document between requests. For example, this batch paints a pixel in a fresh session and reads it back.

```jsonl
{"tool":"document_new","arguments":{"name":"Spark","width":8,"height":8}}
{"tool":"edit","arguments":{"expected_revision":1,"commands":[{"op":"stroke","frame":0,"layer":0,"points":[[3,4]],"color":[255,183,64,255]}]}}
{"tool":"pixels","arguments":{"frame":0,"rect":{"x":3,"y":4,"width":1,"height":1}}}
```

Coordinates start at the top left. Frame and layer indices start at zero. Colors use `[r,g,b,a]`. Read `document_info` for the current revision before submitting a batch. A stale revision or invalid command rejects the entire batch. Each successful batch creates one undo step.

Use `asset_compose` to construct a whole animation and `asset_patch` to update one. Both support a dry run and a contact-sheet preview. Use `dust schema` for the tool catalog, `dust schema command` for edit commands, and `dust schema asset` for compose and patch schemas. The agent guide covers selectors, indexed and symbol rows, layer filters, and export options. [Agent workflow](docs/AGENT-WORKFLOW.md)

## Connect an MCP client

Build the executable with `cargo build --release --locked`, then configure your client with the executable path and an existing artwork directory.

```json
{
  "mcpServers": {
    "dust": {
      "command": "/absolute/path/to/dust",
      "args": ["--workspace", "/absolute/path/to/art", "studio", "--mcp"]
    }
  }
}
```

This opens a studio window that shares its document with the client. For a display-free session, replace `"studio", "--mcp"` with `"mcp"`. Each process owns its document and undo history. Use a project file to exchange artwork between processes.

## Files and limits

- A `.dust` project retains layers, frames, durations, tags, palette, and exact RGBA pixels. Saving an open file checks for changes made by another writer. Use **Save as** to keep both versions after a conflict.
- A sheet export writes a PNG and same-stem JSON containing frame rectangles, durations, and positional tag ranges. Moving frames preserves tag positions. Deleting a frame shifts or clips the affected tags.
- Dust serializes cooperating sheet writers and journals the previous and new pair. An interruption between file replacements can temporarily leave a mixed pair. Exporting to the same pair again triggers recovery. Recovery errors preserve the journal for retry. For a corrupt journal, use a fresh export name until you have checked both originals.
- PNG preserves full RGBA. GIF uses a limited palette and centisecond timing. GPL stores RGB swatches. Agent exports support `overwrite:false` or `fail_if_exists:true`.
- Agent paths resolve inside the specified workspace. Absolute paths, parent traversal, and symlinks resolving outside it are rejected. This is path validation in a shared filesystem. Use OS isolation when other processes can change directories during an operation. Native file dialogs use the artist’s selected path.
- A document supports up to 4,096 pixels per side, 128 layers, 1,024 frames, and 16,777,216 total cel pixels. One edit accepts up to 4,096 commands. Regional reads return up to 65,536 pixels. Undo and redo share a 64 MiB history budget with room for at least the most recent inverse operation.

## Development

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo test --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
sh scripts/test-package-guards.sh
```

Set `DUST_CANONICAL_CLI` to the absolute path of a built executable to include recovery through a separate CLI process in the crash test.
