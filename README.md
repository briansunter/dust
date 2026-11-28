# Dust

Dust is a native pixel-art editor for drawing layered sprites, animating them frame by frame, and exporting them for a game. Its built-in MCP server lets an agent work alongside you on the canvas. You can also script the same edits from a terminal.

**[Download Dust 0.1.0 for Mac · Apple Silicon](https://github.com/briansunter/dust/releases/download/v0.1.0/Dust-0.1.0-macOS-arm64.zip)** · [Release notes and checksum](https://github.com/briansunter/dust/releases/tag/v0.1.0)

![Afterglow open in Dust, with the lighthouse on the canvas, four editable layers on the right, and six frames in the timeline.](docs/studio.png)

## Open your first sprite

1. On an Apple Silicon Mac running macOS 13 or later, unzip the download, move **Dust.app** to Applications, and open it. The release is ad-hoc signed and unnotarized.
2. Choose **File → Open example · Afterglow**. Click the eye next to **Lighthouse** to see how the scene is layered. Press **Space** to play the tide animation.
3. Pick a layer and a swatch, press **B**, and draw. Use **File → Save as** to keep an editable `.dust` project. Use **Export** for a frame PNG, an animated GIF, or a sprite sheet with JSON frame rectangles and timings.

For a blank 32 × 32 canvas, launch Dust without opening a project. To run the studio from a source checkout on macOS, Linux, or Windows, use `cargo run --locked --release -- studio`.

## Edit a frame

Press **M** and drag over the pixels you want to copy. In the lantern below, the selection is 15 × 22 pixels on the second frame. Copy it, switch frames or layers, and paste with transparency intact.

![A rectangular selection surrounds the lantern on frame two. The inspector shows the copied region and the flip, rotate, and nudge controls.](docs/screenshots/lantern-selection.png)

<details>
<summary>Drawing tools and keyboard shortcuts</summary>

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

</details>

## Edit with commands

Open **Commands** to apply a JSON array of edits as one undo step. Here, a single `replace_color` command changed the lantern’s golden glow to green across the animation. You can get this four-frame sprite by running `dust --workspace art demo` in a terminal after creating the `art` directory.

![The Dust command console shows the RGBA values used to replace gold with green. The updated lantern and frame thumbnails are visible beside it.](docs/screenshots/lantern-command.png)

### Run a project from the terminal

The Mac download includes the CLI at `/Applications/Dust.app/Contents/MacOS/dust`. From a source checkout, the following example runs with Cargo and needs no display.

```sh
mkdir -p art
cargo run --locked --no-default-features -- --workspace art run < examples/walk-cycle.jsonl
```

The script creates a sixteen-frame project and writes `hero.dust`, `hero-sheet.png`, `hero-sheet.json`, `hero.gif`, and `hero.png` into `art/`. Open the project in Dust to edit the result.

In JSONL mode, send one request per line and check `ok` in each reply. This example paints one pixel, then reads it back in a fresh session.

```jsonl
{"tool":"document_new","arguments":{"name":"Spark","width":8,"height":8}}
{"tool":"edit","arguments":{"expected_revision":1,"commands":[{"op":"stroke","frame":0,"layer":0,"points":[[3,4]],"color":[255,183,64,255]}]}}
{"tool":"pixels","arguments":{"frame":0,"rect":{"x":3,"y":4,"width":1,"height":1}}}
```

Coordinates start at the top left. Frame and layer indices start at zero. Colors use `[r,g,b,a]`. Read the current revision with `document_info` before submitting edits. A stale revision or an invalid command rejects the whole batch.

### Connect an MCP client

Set `command` to your Dust executable and `--workspace` to an existing artwork directory. This configuration uses the Mac download and opens a studio window on the same document the client edits.

```json
{
  "mcpServers": {
    "dust": {
      "command": "/Applications/Dust.app/Contents/MacOS/dust",
      "args": ["--workspace", "/absolute/path/to/art", "studio", "--mcp"]
    }
  }
}
```

For a headless session, replace `"studio", "--mcp"` with `"mcp"`. Each process owns its document and undo history. Use a project file to exchange work between processes.

Use `dust schema` for the tool catalog, `dust schema command` for individual edits, and `dust schema asset` for whole-animation commands. The agent guide covers dry runs, contact-sheet previews, palette indices, layer filters, and frame selectors. [Agent workflow guide](docs/AGENT-WORKFLOW.md)

## Project files and limits

<details>
<summary>File formats, overwrite behavior, and document limits</summary>

- A `.dust` project retains layers, frames, durations, tags, palette, and exact RGBA pixels. Saving an open file checks for changes made by another writer. Use **Save as** to keep both versions after a conflict.
- A sheet export writes a PNG and same-stem JSON containing frame rectangles, durations, and positional tag ranges. Moving frames preserves tag positions. Deleting a frame shifts or clips the affected tags.
- Dust serializes cooperating sheet writers and journals the previous and new pair. An interruption between file replacements can temporarily leave a mixed pair. Exporting to the same pair again triggers recovery. Recovery errors preserve the journal for retry. For a corrupt journal, use a fresh export name until you have checked both originals.
- PNG preserves full RGBA. GIF uses a limited palette and centisecond timing. GPL stores RGB swatches. Agent exports support `overwrite:false` or `fail_if_exists:true`.
- Agent paths resolve inside the specified workspace. Absolute paths, parent traversal, and symlinks resolving outside it are rejected. This is path validation in a shared filesystem. Use OS isolation when other processes can change directories during an operation. Native file dialogs use the artist’s selected path.
- A document supports up to 4,096 pixels per side, 128 layers, 1,024 frames, and 16,777,216 total cel pixels. One edit accepts up to 4,096 commands. Regional reads return up to 65,536 pixels. Undo and redo share a 64 MiB history budget with room for at least the most recent inverse operation.

</details>

## Development

Use Rust 1.88 or later. To build a local macOS bundle, run `sh scripts/package-macos-app.sh`. The default output is `dist/Dust.app`. Pass a fresh output path if a bundle already exists.

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo test --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
sh scripts/test-package-guards.sh
```

Set `DUST_CANONICAL_CLI` to the absolute path of a built executable to include recovery through a separate CLI process in the crash test.
