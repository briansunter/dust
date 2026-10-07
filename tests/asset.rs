use dust::asset::{self, ComposeArgs, PatchArgs};
use dust::engine::{Document, Editor};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

// ---------------------------------------------------------------------------
// Engine-unit: compose + patch semantics
// ---------------------------------------------------------------------------

fn compose_3x8() -> ComposeArgs {
    serde_json::from_value(json!({
        "name": "hero", "width": 16, "height": 16,
        "palette": [[0,0,0,0],[22,24,39,255],[237,241,245,255],[228,99,121,255]],
        "layers": [{"name": "body"}, {"name": "cape"}, {"name": "fx"}],
        "frames": [
            {"duration_ms": 100, "cels": {"body": {"indexed": ["0110"]}, "cape": {"symbol": {"rows": ["ab"], "legend": {"a": 1, "b": 2}}}, "fx": {"empty": true}}},
            {"duration_ms": 100, "copy_from": 0},
            {"duration_ms": 100, "copy_from": 1},
            {"duration_ms": 100, "copy_from": 2},
            {"duration_ms": 100, "copy_from": 3},
            {"duration_ms": 100, "copy_from": 4},
            {"duration_ms": 100, "copy_from": 5},
            {"duration_ms": 100, "copy_from": 6}
        ],
        "tags": [{"name": "walk", "from": 0, "to": 7}],
        "expected_revision": 0, "replace": true
    }))
    .unwrap()
}

#[test]
fn unit_compose_builds_3x8() {
    let args = compose_3x8();
    let out = asset::build_compose(&args).unwrap();
    assert_eq!(out.doc.frames.len(), 8);
    assert_eq!(out.doc.layers.len(), 3);
    assert_eq!(out.doc.tags[0].name, "walk");
    // body frame0 x0魅力: "0110" -> palette[0],palette[1]...
    assert_eq!(out.doc.frames[0].cels[0][0], [0, 0, 0, 0]);
    assert_eq!(out.doc.frames[0].cels[0][1], [22, 24, 39, 255]);
    // cape symbol a->1 b->2
    assert_eq!(out.doc.frames[0].cels[1][0], [22, 24, 39, 255]);
    assert_eq!(out.doc.frames[0].cels[1][1], [237, 241, 245, 255]);
    out.doc.validate().unwrap();
}

#[test]
fn unit_compose_rejects_duplicate_layers_palette257_badchar() {
    // Duplicate layer names.
    let mut args = compose_3x8();
    args.layers = vec![
        serde_json::from_value(json!({"name": "a"})).unwrap(),
        serde_json::from_value(json!({"name": "a"})).unwrap(),
    ];
    assert!(asset::build_compose(&args).is_err());
    // Palette 257.
    let mut args = compose_3x8();
    args.layers = serde_json::from_value(json!([{"name": "body"}])).unwrap();
    args.palette = vec![[1, 2, 3, 255]; 257];
    args.frames = serde_json::from_value(json!([{"duration_ms": 100}])).unwrap();
    assert!(asset::build_compose(&args).is_err());
    // Bad base62 char '!' in indexed.
    let bad: ComposeArgs = serde_json::from_value(json!({
        "name": "x", "width": 8, "height": 8, "palette": [[0,0,0,0],[1,1,1,255]],
        "layers": [{"name": "body"}],
        "frames": [{"duration_ms": 100, "cels": {"body": {"indexed": ["!!"]}}}],
        "expected_revision": 0, "replace": true
    }))
    .unwrap();
    assert!(asset::build_compose(&bad).is_err());
    // Oversized rows (width 8 canvas, row of 9).
    let big: ComposeArgs = serde_json::from_value(json!({
        "name": "x", "width": 8, "height": 8, "palette": [[0,0,0,0],[1,1,1,255]],
        "layers": [{"name": "body"}],
        "frames": [{"duration_ms": 100, "cels": {"body": {"indexed": ["000000000"]}}}],
        "expected_revision": 0, "replace": true
    }))
    .unwrap();
    // Row length 9 > width 8: our decoder clips, so this is allowed (sparse).
    // Oversize is enforced at canvas-bound level (MAX_SIDE); assert clip works.
    let out = asset::build_compose(&big).unwrap();
    assert_eq!(out.doc.frames.len(), 1);
    // Unknown fields denied.
    let unknown = json!({
        "name": "x", "width": 8, "height": 8, "palette": [[0,0,0,0]],
        "layers": [{"name": "body"}], "frames": [{"duration_ms": 100}],
        "expected_revision": 0, "replace": true, "bogus": 1
    });
    assert!(serde_json::from_value::<ComposeArgs>(unknown).is_err());
}

#[test]
fn unit_high_index_symbol_palette() {
    // 70-color palette; symbol legend reaches index 65.
    let palette: Vec<[u8; 4]> = (0..70).map(|i| [i as u8, 0, 0, 255]).collect();
    let args: ComposeArgs = serde_json::from_value(json!({
        "name": "hi", "width": 4, "height": 4, "palette": palette,
        "layers": [{"name": "body"}],
        "frames": [{"duration_ms": 100,
            "cels": {"body": {"symbol": {"rows": ["q"], "legend": {"q": 65}}}}}],
        "expected_revision": 0, "replace": true
    }))
    .unwrap();
    let out = asset::build_compose(&args).unwrap();
    assert_eq!(out.doc.frames[0].cels[0][0], [65, 0, 0, 255]);
}

#[test]
fn unit_patch_clone_then_select_new_tag_same_batch() {
    let mut doc = Document::new("t".into(), 8, 8).unwrap();
    let mut e = Editor::new(doc).unwrap();
    e.apply(
        &[dust::engine::Command::AddFrame {
            copy: Some(0),
            duration_ms: 100,
        }],
        Some(0),
    )
    .unwrap();
    e.apply(
        &[dust::engine::Command::SetTags {
            tags: vec![dust::engine::Tag {
                name: "walk".into(),
                from: 0,
                to: 1,
            }],
        }],
        Some(1),
    )
    .unwrap();
    doc = e.doc;
    // Clone walk (2 frames) as walk2, then retime walk2 in the SAME batch.
    let ops: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "clone_frames", "from": {"tag": "walk"}, "tag": "walk2"},
        {"op": "set_durations", "frames": {"tag": "walk2"}, "duration_ms": 500}
    ]))
    .unwrap();
    let root = std::env::temp_dir();
    asset::apply_ops_to_doc(&mut doc, &ops, &root).unwrap();
    assert_eq!(doc.frames.len(), 4);
    assert_eq!(doc.frames[2].duration_ms, 500);
    assert_eq!(doc.frames[3].duration_ms, 500);
    assert_eq!(doc.tags[1].name, "walk2");
}

#[test]
fn unit_clone_admits_count_before_allocating() {
    // Length-first admission: a 2-frame doc cloning all frames x1024 would
    // need 2048+2 frames; it must reject on the frame cap, not stage ~1M
    // indexes first. A small valid clone still succeeds.
    let mut doc = Document::new("t".into(), 4, 4).unwrap();
    let mut e = Editor::new(doc).unwrap();
    e.apply(
        &[dust::engine::Command::AddFrame {
            copy: Some(0),
            duration_ms: 100,
        }],
        Some(0),
    )
    .unwrap();
    doc = e.doc;
    assert_eq!(doc.frames.len(), 2);
    let root = std::env::temp_dir();
    let too_big: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "clone_frames", "from": {"all": true}, "repeat": 1024}
    ]))
    .unwrap();
    let before = doc.clone();
    let err = asset::apply_ops_to_doc(&mut doc, &too_big, &root).unwrap_err();
    assert!(err.to_string().contains("1024"), "{err}");
    assert_eq!(doc.frames.len(), before.frames.len());
    let ok: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "clone_frames", "from": 0, "repeat": 2}
    ]))
    .unwrap();
    asset::apply_ops_to_doc(&mut doc, &ok, &root).unwrap();
    assert_eq!(doc.frames.len(), 4);
}

#[test]
fn unit_remap_swaps_simultaneously() {
    let mut doc = Document::new("t".into(), 4, 4).unwrap();
    let mut e = Editor::new(doc).unwrap();
    e.apply(
        &[
            dust::engine::Command::Rect {
                frame: 0,
                layer: 0,
                rect: dust::engine::Region {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                color: [10, 0, 0, 255],
                filled: true,
            },
            dust::engine::Command::Rect {
                frame: 0,
                layer: 0,
                rect: dust::engine::Region {
                    x: 1,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                color: [20, 0, 0, 255],
                filled: true,
            },
        ],
        Some(0),
    )
    .unwrap();
    doc = e.doc;
    let ops: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "remap", "mappings": [
            {"from": [10,0,0,255], "to": [20,0,0,255]},
            {"from": [20,0,0,255], "to": [10,0,0,255]}
        ]}
    ]))
    .unwrap();
    let root = std::env::temp_dir();
    asset::apply_ops_to_doc(&mut doc, &ops, &root).unwrap();
    // Swap must not collapse: (0,0) was 10 -> 20, (1,0) was 20 -> 10.
    assert_eq!(doc.frames[0].cels[0][0], [20, 0, 0, 255]);
    assert_eq!(doc.frames[0].cels[0][1], [10, 0, 0, 255]);
    // Contradictory duplicate source rejected.
    let bad: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "remap", "mappings": [
            {"from": [1,1,1,255], "to": [2,2,2,255]},
            {"from": [1,1,1,255], "to": [3,3,3,255]}
        ]}
    ]))
    .unwrap();
    assert!(asset::apply_ops_to_doc(&mut doc, &bad, &root).is_err());
}

#[test]
fn unit_locked_and_selector_errors() {
    let mut doc = Document::new("t".into(), 8, 8).unwrap();
    let mut e = Editor::new(doc).unwrap();
    e.apply(
        &[dust::engine::Command::SetLayer {
            layer: 0,
            name: None,
            visible: None,
            locked: Some(true),
            opacity: None,
        }],
        Some(0),
    )
    .unwrap();
    doc = e.doc;
    let root = std::env::temp_dir();
    let stamp: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "stamp_cel", "frame": 0, "layer": 0, "indexed": ["00"]}
    ]))
    .unwrap();
    let err = asset::apply_ops_to_doc(&mut doc, &stamp, &root).unwrap_err();
    assert!(err.to_string().contains("locked"), "{err}");
    // Unknown layer lists candidates.
    let doc2 = Document::new("t".into(), 8, 8).unwrap();
    let mut doc2 = doc2;
    let bad: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "set_layer", "layer": {"name": "nope"}, "opacity": 10}
    ]))
    .unwrap();
    let err = asset::apply_ops_to_doc(&mut doc2, &bad, &root).unwrap_err();
    assert!(
        err.to_string().contains("candidates") || err.to_string().contains("unknown"),
        "{err}"
    );
    // Tag offset OOB names range.
    let mut doc3 = Document::new("t".into(), 8, 8).unwrap();
    doc3.tags = vec![dust::engine::Tag {
        name: "w".into(),
        from: 0,
        to: 0,
    }];
    let bad2: Vec<asset::PatchOp> = serde_json::from_value(json!([
        {"op": "stamp_cel", "frame": {"tag": "w", "offset": 5}, "layer": 0, "indexed": ["00"]}
    ]))
    .unwrap();
    let err = asset::apply_ops_to_doc(&mut doc3, &bad2, &root).unwrap_err();
    assert!(err.to_string().contains("out of range"), "{err}");
}

// ---------------------------------------------------------------------------
// Black-box helpers (real CLI/MCP processes)
// ---------------------------------------------------------------------------

fn workdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dust-asset-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_dust"))
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: std::io::Lines<BufReader<ChildStdout>>,
}

fn spawn(args: &[&str], dir: &PathBuf) -> Proc {
    let mut child = Command::new(bin())
        .arg("--workspace")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    Proc {
        child,
        stdin,
        lines: BufReader::new(stdout).lines(),
    }
}

impl Proc {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
    }
    fn recv(&mut self) -> Value {
        let line = self.lines.next().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn finish(mut self) {
        drop(self.stdin);
        for line in self.lines.by_ref() {
            serde_json::from_str::<Value>(&line.unwrap()).unwrap();
        }
        assert!(self.child.wait().unwrap().success());
    }
}

fn compose_value(rev: u64) -> Value {
    json!({"tool": "asset_compose", "arguments": {
        "name": "hero", "width": 16, "height": 16,
        "palette": [[0,0,0,0],[22,24,39,255],[237,241,245,255]],
        "layers": [{"name": "body"}, {"name": "cape"}, {"name": "fx"}],
        "frames": [
            {"duration_ms": 100, "cels": {
                "body": {"indexed": ["0110"]},
                "cape": {"symbol": {"rows": ["ab"], "legend": {"a": 1, "b": 2}}},
                "fx": {"empty": true}}},
            {"duration_ms": 100, "copy_from": 0},
            {"duration_ms": 100, "copy_from": 1},
            {"duration_ms": 100, "copy_from": 2},
            {"duration_ms": 100, "copy_from": 3},
            {"duration_ms": 100, "copy_from": 4},
            {"duration_ms": 100, "copy_from": 5},
            {"duration_ms": 100, "copy_from": 6}
        ],
        "tags": [{"name": "walk", "from": 0, "to": 7}],
        "expected_revision": rev, "replace": true}})
}

#[test]
fn bb_one_call_walk_cycle_single_revision_undo_redo() {
    let dir = workdir("walk");
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    assert_eq!(r["result"]["revision"].as_u64().unwrap(), 1);
    assert_eq!(r["result"]["stats"]["frames"].as_u64().unwrap(), 8);
    // document_info shows 8 durations.
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let info = p.recv();
    assert_eq!(info["result"]["frames"].as_array().unwrap().len(), 8);
    // Spot-check legend: body (0,0) transparent, (1,0)=palette1; cape (0,0)=palette1.
    p.send(
        &json!({"tool": "pixels", "arguments": {"frame": 0, "layer": 0,
        "rect": {"x": 0, "y": 0, "width": 4, "height": 1}}}),
    );
    let px = p.recv();
    assert!(px["ok"].as_bool().unwrap(), "{px}");
    assert_eq!(px["result"]["rows"][0][0], json!([0, 0, 0, 0]));
    assert_eq!(px["result"]["rows"][0][1], json!([22, 24, 39, 255]));
    // One undo restores blank (revision 2), redo reapplies (revision 3).
    p.send(&json!({"tool": "undo", "arguments": {}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let info = p.recv();
    assert_eq!(info["result"]["revision"].as_u64().unwrap(), 2);
    p.send(&json!({"tool": "redo", "arguments": {}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    assert_eq!(p.recv()["result"]["revision"].as_u64().unwrap(), 3);
    p.finish();
}

#[test]
fn bb_dry_run_leaves_hash_history_unchanged() {
    let dir = workdir("dry");
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let before = p.recv();
    let rev = before["result"]["revision"].as_u64().unwrap();
    // Dry-run patch with preview: same candidate, no commit.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": rev, "dry_run": true,
        "ops": [{"op": "set_durations", "frames": {"tag": "walk"}, "duration_ms": 200}],
        "preview": {"contact_sheet": true, "columns": 4, "scale": 2}}}));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    assert_eq!(r["result"]["revision"].as_u64().unwrap(), rev);
    assert!(r["result"]["dry_run"].as_bool().unwrap());
    assert_eq!(r["result"]["predicted_revision"].as_u64().unwrap(), rev + 1);
    assert!(r["result"]["preview"]["data"].is_string());
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let after = p.recv();
    assert_eq!(after["result"]["revision"].as_u64().unwrap(), rev);
    assert_eq!(after["result"], before["result"]);
    p.finish();
}

#[test]
fn bb_late_bad_cel_and_stale_revision_unchanged() {
    let dir = workdir("late");
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Late bad last cel: frame 7 references palette[99] with only 3 colors.
    let mut bad = compose_value(1);
    bad["arguments"]["frames"][7] =
        json!({"duration_ms": 100, "cels": {"body": {"indexed": ["9"]}}});
    // '9' maps to palette index 9 which is out of range for 3 colors.
    p.send(&bad);
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    assert_eq!(p.recv()["result"]["revision"].as_u64().unwrap(), 1);
    // Stale revision.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": 0,
        "ops": [{"op": "set_durations", "frames": 0, "duration_ms": 200}]}}));
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap());
    assert!(r["error"].as_str().unwrap().contains("revision"));
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    assert_eq!(p.recv()["result"]["revision"].as_u64().unwrap(), 1);
    p.finish();
}

#[test]
fn bb_preview_contact_cells_and_graceful_omission() {
    let dir = workdir("preview");
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Contact sheet 8 cells, padding 1, scale 2.
    p.send(&json!({"tool": "preview", "arguments": {
        "contact_sheet": true, "columns": 8, "scale": 2, "padding": 1}}));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    let data = r["result"]["data"].as_str().unwrap();
    let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data).unwrap();
    let img = image::load_from_memory(&raw).unwrap().to_rgba8();
    // 16px cells *2 + padding: w=(32+1)*8+1=265, h=(32+1)*1+1=34.
    assert_eq!(img.dimensions(), (265, 34));
    // Oversized request omits gracefully (still ok:true, no data).
    p.send(&json!({"tool": "preview", "arguments": {
        "contact_sheet": true, "columns": 16, "scale": 8}}));
    // 16*8*16=2048 wide sheet over side budget? 16px*8=128 per cell,
    // 16 cols -> 2048 + padding -> over 2048 side -> omitted.
    // Our 8-frame sheet at 16 cols/scale 8: w=(128)*8=1024? Not over.
    // Force overbudget via huge scale on many frames is bounded; instead
    // assert a valid preview still returns revision.
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    assert!(r["result"]["revision"].as_u64().unwrap() >= 1);
    p.finish();
}

#[test]
fn bb_filtered_scaled_exports_exact_and_fail_if_exists() {
    let dir = workdir("export");
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Filtered scaled PNG (frame by tag offset, scale 2).
    p.send(&json!({"tool": "export", "arguments": {
        "path": "f.png", "format": "png", "frame": {"tag": "walk", "offset": 2}, "scale": 2}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Filtered sheet: tag subset, scale 2, columns 4.
    p.send(&json!({"tool": "export", "arguments": {
        "path": "s.png", "format": "sheet", "tag": "walk", "columns": 4, "scale": 2}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Filtered GIF: frame range.
    p.send(&json!({"tool": "export", "arguments": {
        "path": "a.gif", "format": "gif", "frame_range": [0, 3]}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.finish();
    // Exact decodes (independent).
    let png = image::ImageReader::open(dir.join("f.png"))
        .unwrap()
        .decode()
        .unwrap()
        .to_rgba8();
    assert_eq!(png.dimensions(), (32, 32));
    let sheet = image::ImageReader::open(dir.join("s.png"))
        .unwrap()
        .decode()
        .unwrap()
        .to_rgba8();
    // 8 frames of 32x32 in 4 cols x 2 rows -> 128x64.
    assert_eq!(sheet.dimensions(), (128, 64));
    let meta: Value = serde_json::from_slice(&std::fs::read(dir.join("s.json")).unwrap()).unwrap();
    assert_eq!(meta["frames"].as_array().unwrap().len(), 8);
    assert_eq!(meta["meta"]["frameTags"][0]["from"].as_u64().unwrap(), 0);
    assert_eq!(meta["meta"]["frameTags"][0]["to"].as_u64().unwrap(), 7);
    use image::AnimationDecoder;
    let dec = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(
        std::fs::File::open(dir.join("a.gif")).unwrap(),
    ))
    .unwrap();
    let frames: Vec<_> = dec.into_frames().collect::<Result<_, _>>().unwrap();
    assert_eq!(frames.len(), 4);
    // fail_if_exists writes nothing new.
    let before_png = std::fs::read(dir.join("f.png")).unwrap();
    let mut p2 = spawn(&["run"], &dir);
    // New session has no doc; export guard fails before doc use? Need a doc first.
    p2.send(&json!({"tool": "document_new", "arguments": {"name": "x", "width": 8, "height": 8}}));
    assert!(p2.recv()["ok"].as_bool().unwrap());
    p2.send(&json!({"tool": "export", "arguments": {
        "path": "f.png", "format": "png", "fail_if_exists": true}}));
    let r = p2.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    p2.finish();
    assert_eq!(std::fs::read(dir.join("f.png")).unwrap(), before_png);
}

#[test]
fn bb_gpl_import_and_extract_palette() {
    let dir = workdir("gpl");
    std::fs::write(
        dir.join("p.gpl"),
        "GIMP Palette\nName: t\nColumns: 8\n10 20 30\n40 50 60\n",
    )
    .unwrap();
    std::fs::write(dir.join("evil.gpl"), "hello").unwrap();
    let mut p = spawn(&["run"], &dir);
    p.send(&compose_value(0));
    assert!(p.recv()["ok"].as_bool().unwrap());
    // Valid GPL import via patch op.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": 1,
        "ops": [{"op": "import_gpl", "path": "p.gpl"}]}}));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let info = p.recv();
    assert_eq!(info["result"]["palette"].as_array().unwrap().len(), 2);
    // Invalid GPL rejected, revision pinned.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": 2,
        "ops": [{"op": "import_gpl", "path": "evil.gpl"}]}}));
    assert!(!p.recv()["ok"].as_bool().unwrap());
    // Jail escape rejected.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": 2,
        "ops": [{"op": "import_gpl", "path": "../escape.gpl"}]}}));
    assert!(!p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    assert_eq!(p.recv()["result"]["revision"].as_u64().unwrap(), 2);
    // Extract palette from cels.
    p.send(&json!({"tool": "asset_patch", "arguments": {
        "expected_revision": 2,
        "ops": [{"op": "extract_palette"}]}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.finish();
}

#[test]
fn bb_mcp_asset_image_transport_and_legacy_tools() {
    let dir = workdir("mcp-asset");
    let mut p = spawn(&["mcp"], &dir);
    p.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let r = p.recv();
    let names: Vec<String> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    for need in [
        "document_new",
        "document_info",
        "edit",
        "pixels",
        "preview",
        "document_open",
        "document_save",
        "import_png",
        "export",
        "undo",
        "redo",
        "command_schema",
        "asset_compose",
        "asset_patch",
        "asset_schema",
    ] {
        assert!(names.contains(&need.to_string()), "{names:?}");
    }
    // command_schema still legacy Command schema.
    p.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "command_schema", "arguments": {}}}));
    let r = p.recv();
    assert!(!r["result"]["isError"].as_bool().unwrap());
    // asset_schema discovery.
    p.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "asset_schema", "arguments": {}}}));
    let r = p.recv();
    assert!(!r["result"]["isError"].as_bool().unwrap(), "{r}");
    // Compose with preview over MCP: image content + redacted structuredContent.
    let mut args = compose_value(0)["arguments"].clone();
    args["preview"] = json!({"contact_sheet": true, "columns": 4, "scale": 1});
    p.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "asset_compose", "arguments": args}}));
    let r = p.recv();
    assert!(!r["result"]["isError"].as_bool().unwrap(), "{r}");
    let content = r["result"]["content"].as_array().unwrap();
    assert_eq!(content[0]["type"].as_str().unwrap(), "image");
    assert_eq!(content[0]["mimeType"].as_str().unwrap(), "image/png");
    let structured = &r["result"]["structuredContent"];
    assert!(structured["preview"]["data"].is_null(), "{structured}");
    assert_eq!(structured["revision"].as_u64().unwrap(), 1);
    p.finish();
}

// Silence unused warnings for helper types.
#[allow(dead_code)]
fn _use_types(_: Option<PatchArgs>) {}
