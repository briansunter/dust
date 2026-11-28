use dust::{
    engine::{Command, Document},
    io,
};
use std::path::PathBuf;

fn workdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dust-test-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sample() -> Document {
    let mut d = Document::new("sample".into(), 8, 6).unwrap();
    let mut e = dust::engine::Editor::new(d).unwrap();
    let rev = e.revision;
    let mut colors = std::collections::BTreeMap::new();
    colors.insert('#', [200, 10, 10, 255]);
    e.apply(
        &[
            Command::AddLayer { name: "fx".into() },
            Command::Stamp {
                frame: 0,
                layer: 1,
                x: 1,
                y: 1,
                rows: vec!["###".into(), "# #".into()],
                colors,
            },
            Command::AddFrame {
                copy: Some(0),
                duration_ms: 250,
            },
            Command::SetDuration {
                frame: 0,
                duration_ms: 120,
            },
            Command::SetTags {
                tags: vec![dust::engine::Tag {
                    name: "idle".into(),
                    from: 0,
                    to: 1,
                }],
            },
            Command::SetPalette {
                colors: vec![[1, 2, 3, 255], [200, 10, 10, 255]],
            },
        ],
        Some(rev),
    )
    .unwrap();
    d = e.doc;
    d
}

#[test]
fn save_load_preserves_every_field() {
    let dir = workdir("roundtrip");
    let path = dir.join("s.dust");
    let d = sample();
    let stamp = io::save(&path, &d, 7, None).unwrap();
    let (back, _) = io::load(&path).unwrap();
    assert_eq!(back, d);
    assert_eq!(back.frames[0].duration_ms, 120);
    assert_eq!(back.frames[1].duration_ms, 250);
    assert_eq!(back.tags.len(), 1);
    assert_eq!(back.palette.len(), 2);
    // Repeat save with the stamp succeeds; the stamp matches the file bytes.
    let stamp2 = io::save(&path, &back, 8, Some(&stamp)).unwrap();
    let (back2, _) = io::load(&path).unwrap();
    assert_eq!(back2, back);
    let _ = stamp2;
}

#[test]
fn save_detects_concurrent_writer() {
    let dir = workdir("conflict");
    let path = dir.join("c.dust");
    let d = sample();
    let stamp = io::save(&path, &d, 3, None).unwrap();
    // Another writer replaces the file.
    let mut other = d.clone();
    other.name = "other".into();
    io::save(&path, &other, 9, None).unwrap();
    // Our stale stamp must be rejected and the other writer's content kept.
    let mut mine = d.clone();
    mine.name = "mine".into();
    assert!(io::save(&path, &mine, 4, Some(&stamp)).is_err());
    let (back, _) = io::load(&path).unwrap();
    assert_eq!(back.name, "other");
}

#[test]
fn workspace_paths_stay_inside() {
    let dir = workdir("ws");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let root = dir.canonicalize().unwrap();
    assert!(io::workspace_path(&root, "sub/a.dust").is_ok());
    assert!(io::workspace_path(&root, "../escape.dust").is_err());
    assert!(io::workspace_path(&root, "/absolute.dust").is_err());
    assert!(io::workspace_path(&root, "sub/../../escape.dust").is_err());
}

#[cfg(unix)]
#[test]
fn workspace_symlink_escape_is_rejected() {
    let dir = workdir("symlink");
    let root = dir.canonicalize().unwrap();
    let outside = workdir("symlink-outside");
    std::fs::write(outside.join("secret.dust"), b"{}").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.dust"), root.join("link.dust")).unwrap();
    assert!(io::workspace_path(&root, "link.dust").is_err());
}

#[test]
fn png_export_import_roundtrip_is_exact() {
    let dir = workdir("png");
    let d = sample();
    let png_path = dir.join("f.png");
    let bytes = io::png(&d, 0, 1).unwrap();
    io::atomic_write(&png_path, &bytes).unwrap();
    let back = io::import_png(&png_path, None).unwrap();
    assert_eq!((back.width, back.height), (d.width, d.height));
    assert_eq!(back.frames.len(), 1);
    let want = d.composite(0).unwrap();
    let got = back.composite(0).unwrap();
    assert_eq!(want, got);
}

#[test]
fn sheet_export_has_grid_meta_and_ordering() {
    let dir = workdir("sheet");
    let d = sample(); // 2 frames
    let sheet = dir.join("s.png");
    let meta = io::export_sheet(&d, &sheet, 2, 1).unwrap();
    assert!(sheet.exists());
    assert!(dir.join("s.json").exists());
    let img = image::ImageReader::open(&sheet)
        .unwrap()
        .decode()
        .unwrap()
        .to_rgba8();
    // Grid: columns=2, padding=1 over 8x6 cels -> 19x8 sheet.
    assert_eq!(img.dimensions(), (19, 8));
    let frames = meta["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 2);
    // Row-major order: frame 1 sits right of frame 0.
    assert_eq!(frames[0]["frame"]["x"].as_u64().unwrap(), 1);
    assert_eq!(frames[1]["frame"]["x"].as_u64().unwrap(), 1 + 8 + 1);
    assert_eq!(frames[0]["duration"].as_u64().unwrap(), 120);
    assert_eq!(frames[1]["duration"].as_u64().unwrap(), 250);
    let tags = meta["meta"]["frameTags"].as_array().unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0]["direction"].as_str().unwrap(), "forward");
}

#[test]
fn gif_preserves_frame_count_and_timing_within_format_limits() {
    let dir = workdir("gif");
    let d = sample();
    let path = dir.join("a.gif");
    io::export_gif(&d, &path).unwrap();
    let data = std::fs::read(&path).unwrap();
    assert!(data.len() > 32);
    // Decode and compare delays: GIF stores centiseconds, so allow 10 ms slack.
    use image::AnimationDecoder;
    use std::io::BufReader;
    let file = BufReader::new(std::fs::File::open(&path).unwrap());
    let dec = image::codecs::gif::GifDecoder::new(file).unwrap();
    let frames: Vec<_> = dec.into_frames().collect::<Result<_, _>>().unwrap();
    assert_eq!(frames.len(), 2);
    let mut delays = vec![];
    for f in &frames {
        let (num, den) = f.delay().numer_denom_ms();
        delays.push(num as f64 / den as f64);
    }
    assert!((delays[0] - 120.0).abs() <= 10.0, "got {delays:?}");
    assert!((delays[1] - 250.0).abs() <= 10.0, "got {delays:?}");
}

#[test]
fn gpl_roundtrip_keeps_rgb_and_drops_alpha_by_format_design() {
    let colors = vec![[10, 20, 30, 128], [255, 0, 0, 255]];
    let text = io::palette_gpl(&colors);
    assert!(text.starts_with("GIMP Palette"));
    let back = io::parse_gpl(&text).unwrap();
    assert_eq!(back, vec![[10, 20, 30, 255], [255, 0, 0, 255]]);
}

#[test]
fn gpl_rejects_garbage() {
    assert!(io::parse_gpl("hello").is_err());
    assert!(io::parse_gpl("GIMP Palette\nName: x\n").is_err());
    assert!(io::parse_gpl("GIMP Palette\nnot numbers here\n").is_err());
}

#[test]
fn gpl_enforces_1_to_256_color_bounds() {
    // The filter-less Import GPL dialog relies on this validation: any
    // selected file with a non-palette color count is rejected.
    fn gpl_with(n: usize) -> String {
        let mut s = String::from("GIMP Palette\nName: t\n");
        for i in 0..n {
            s.push_str(&format!("{} 0 0\n", i % 256));
        }
        s
    }
    assert_eq!(io::parse_gpl(&gpl_with(256)).unwrap().len(), 256);
    assert!(io::parse_gpl(&gpl_with(257)).is_err());
}

#[test]
fn import_png_slices_sheets_row_major() {
    let dir = workdir("slice");
    // 2x1 sheet of 4x4 cells: left cell red, right cell green.
    let mut sheet = image::RgbaImage::new(8, 4);
    for y in 0..4 {
        for x in 0..8 {
            sheet.put_pixel(
                x,
                y,
                image::Rgba(if x < 4 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 255]
                }),
            );
        }
    }
    let path = dir.join("sheet.png");
    sheet.save(&path).unwrap();
    let d = io::import_png(&path, Some([4, 4])).unwrap();
    assert_eq!(d.frames.len(), 2);
    assert_eq!(d.frames[0].cels[0][0], [255, 0, 0, 255]);
    assert_eq!(d.frames[1].cels[0][0], [0, 255, 0, 255]);
    // Uneven cell sizes are rejected.
    assert!(io::import_png(&path, Some([3, 4])).is_err());
}

fn pair_doc(name: &str, color: [u8; 4]) -> Document {
    let mut d = Document::new(name.into(), 8, 6).unwrap();
    let mut e = dust::engine::Editor::new(d).unwrap();
    let rev = e.revision;
    e.apply(
        &[Command::Rect {
            frame: 0,
            layer: 0,
            rect: dust::engine::Region {
                x: 0,
                y: 0,
                width: 8,
                height: 6,
            },
            color,
            filled: true,
        }],
        Some(rev),
    )
    .unwrap();
    d = e.doc;
    d
}

fn pair_paths(dir: &std::path::Path) -> (PathBuf, PathBuf) {
    (dir.join("s.png"), dir.join("s.json"))
}

fn dir_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn sheet_pair_staging_failure_preserves_old_pair() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = workdir("pair-stage");
    let old = pair_doc("old", [10, 10, 10, 255]);
    io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap();
    let (png, json) = pair_paths(&dir);
    let old_png = std::fs::read(&png).unwrap();
    let old_json = std::fs::read(&json).unwrap();
    let new = pair_doc("new", [200, 20, 20, 255]);
    let err = export_sheet_inner(&new, &png, 1, 0, FailPoint::BeforePngRename).unwrap_err();
    assert!(err.to_string().contains("old pair untouched"), "{err}");
    // Targets byte-identical; nothing partially installed.
    assert_eq!(std::fs::read(&png).unwrap(), old_png);
    assert_eq!(std::fs::read(&json).unwrap(), old_json);
    // Recovery + fresh commit completes the new pair with no leftovers.
    let (_, outcome) = export_sheet_inner(&new, &png, 1, 0, FailPoint::None).unwrap();
    assert_eq!(outcome, dust::io::SheetOutcome::RecoveredThenCommitted);
    assert_ne!(std::fs::read(&png).unwrap(), old_png);
    let files = dir_files(&dir);
    assert!(
        !files
            .iter()
            .any(|f| f.contains("journal") || f.contains("stage")),
        "{files:?}"
    );
}

#[test]
fn sheet_pair_between_renames_restores_and_recovers() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = workdir("pair-mid");
    let old = pair_doc("old", [10, 10, 10, 255]);
    io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap();
    let (png, json) = pair_paths(&dir);
    let old_png = std::fs::read(&png).unwrap();
    let old_json = std::fs::read(&json).unwrap();
    let new = pair_doc("new", [20, 200, 20, 255]);
    export_sheet_inner(&new, &png, 1, 0, FailPoint::BetweenRenames).unwrap_err();
    // Rollback restored the matched old pair.
    assert_eq!(std::fs::read(&png).unwrap(), old_png);
    assert_eq!(std::fs::read(&json).unwrap(), old_json);
    // Next export recovers the leftover journal and commits fresh.
    let (_, outcome) = export_sheet_inner(&new, &png, 1, 0, FailPoint::None).unwrap();
    assert_eq!(outcome, dust::io::SheetOutcome::RecoveredThenCommitted);
    assert_ne!(std::fs::read(&png).unwrap(), old_png);
    let files = dir_files(&dir);
    assert!(
        !files
            .iter()
            .any(|f| f.contains("journal") || f.contains("stage")),
        "{files:?}"
    );
}

#[test]
fn sheet_pair_fresh_partial_is_completed_not_installed() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = workdir("pair-fresh");
    let (png, json) = pair_paths(&dir);
    let new = pair_doc("new", [20, 20, 200, 255]);
    export_sheet_inner(&new, &png, 1, 0, FailPoint::BetweenRenames).unwrap_err();
    // No old pair existed: nothing partial may remain visible.
    assert!(!png.exists());
    assert!(!json.exists());
    let (_, outcome) = export_sheet_inner(&new, &png, 1, 0, FailPoint::None).unwrap();
    assert_eq!(outcome, dust::io::SheetOutcome::RecoveredThenCommitted);
    assert!(png.exists() && json.exists());
    let files = dir_files(&dir);
    assert!(
        !files
            .iter()
            .any(|f| f.contains("journal") || f.contains("stage")),
        "{files:?}"
    );
}

#[test]
fn sheet_pair_completed_crash_cleans_journal() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = workdir("pair-done");
    let old = pair_doc("old", [10, 10, 10, 255]);
    io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap();
    let (png, json) = pair_paths(&dir);
    let new = pair_doc("new", [200, 200, 20, 255]);
    export_sheet_inner(&new, &png, 1, 0, FailPoint::BeforeJournalRemove).unwrap_err();
    let new_png = std::fs::read(&png).unwrap();
    let new_json = std::fs::read(&json).unwrap();
    // Both targets are already the new pair; recovery must keep them.
    let (_, _) = export_sheet_inner(&new, &png, 1, 0, FailPoint::None).unwrap();
    assert_eq!(std::fs::read(&png).unwrap(), new_png);
    assert_eq!(std::fs::read(&json).unwrap(), new_json);
    let files = dir_files(&dir);
    assert!(
        !files
            .iter()
            .any(|f| f.contains("journal") || f.contains("stage")),
        "{files:?}"
    );
}

#[test]
fn symlinked_save_lock_is_refused() {
    let dir = workdir("locklink");
    let outside = workdir("locklink-out");
    std::fs::write(outside.join("victim"), b"lock me").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("victim"), dir.join("x.dust.lock")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(outside.join("victim"), dir.join("x.dust.lock")).unwrap();
    let d = pair_doc("s", [1, 2, 3, 255]);
    assert!(io::save(&dir.join("x.dust"), &d, 0, None).is_err());
    assert!(!dir.join("x.dust").exists());
}

#[test]
fn symlinked_export_lock_is_refused() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = workdir("sheetlink");
    let outside = workdir("sheetlink-out");
    std::fs::write(outside.join("victim"), b"lock me").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("victim"), dir.join("s.sheet.lock")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(outside.join("victim"), dir.join("s.sheet.lock")).unwrap();
    let d = pair_doc("s", [1, 2, 3, 255]);
    assert!(export_sheet_inner(&d, &dir.join("s.png"), 1, 0, FailPoint::None).is_err());
    assert!(!dir.join("s.png").exists());
}

#[test]
fn symlinked_subdirectory_is_rejected() {
    let dir = workdir("subdirlink");
    let outside = workdir("subdirlink-out");
    std::fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("sub")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside, dir.join("sub")).unwrap();
    let root = dir.canonicalize().unwrap();
    assert!(io::workspace_path(&root, "sub/evil.dust").is_err());
}

#[test]
fn gif_preserves_solid_colors_and_transparency() {
    let mut d = Document::new("g".into(), 4, 4).unwrap();
    let mut e = dust::engine::Editor::new(d).unwrap();
    let rev = e.revision;
    e.apply(
        &[
            Command::Rect {
                frame: 0,
                layer: 0,
                rect: dust::engine::Region {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 4,
                },
                color: [255, 0, 0, 255],
                filled: true,
            },
            Command::AddFrame {
                copy: None,
                duration_ms: 100,
            },
            Command::Rect {
                frame: 1,
                layer: 0,
                rect: dust::engine::Region {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 4,
                },
                color: [0, 0, 255, 255],
                filled: true,
            },
            // Transparent pixel must survive the round trip.
            Command::Clear {
                frame: 1,
                layer: 0,
                rect: Some(dust::engine::Region {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                }),
            },
        ],
        Some(rev),
    )
    .unwrap();
    d = e.doc;
    let dir = workdir("gifcolor");
    let path = dir.join("c.gif");
    io::export_gif(&d, &path).unwrap();
    use image::AnimationDecoder;
    use std::io::BufReader;
    let dec =
        image::codecs::gif::GifDecoder::new(BufReader::new(std::fs::File::open(&path).unwrap()))
            .unwrap();
    let frames: Vec<_> = dec.into_frames().collect::<Result<_, _>>().unwrap();
    assert_eq!(frames.len(), 2);
    let f0 = frames[0].buffer();
    let f1 = frames[1].buffer();
    assert_eq!(f0.get_pixel(2, 2).0, [255, 0, 0, 255]);
    assert_eq!(f1.get_pixel(2, 2).0, [0, 0, 255, 255]);
    assert_eq!(f1.get_pixel(0, 0).0[3], 0);
}

#[test]
fn save_writes_compact_v2_that_loads() {
    let dir = workdir("compact");
    let path = dir.join("c.dust");
    let d = sample();
    io::save(&path, &d, 0, None).unwrap();
    let raw = std::fs::read(&path).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(v["document"]["format"].as_u64().unwrap(), 2);
    assert!(v["document"]["frames"][0]["cels"][0].is_string());
    let (back, _) = io::load(&path).unwrap();
    assert_eq!(back, d);
}

#[test]
fn load_reads_legacy_v1_nested_projects() {
    let dir = workdir("legacy");
    let path = dir.join("old.dust");
    let v1 = serde_json::json!({
        "kind": "dust-pixel", "revision": 3,
        "document": {
            "format": 1, "name": "old", "width": 2, "height": 2,
            "layers": [{"name": "Ink", "visible": true, "locked": false, "opacity": 255}],
            "frames": [{"duration_ms": 100, "cels": [[[1,2,3,255],[0,0,0,0],[0,0,0,0],[4,5,6,255]]]}],
            "palette": [[1,2,3,255]], "tags": []
        }
    });
    std::fs::write(&path, serde_json::to_vec(&v1).unwrap()).unwrap();
    let (back, _) = io::load(&path).unwrap();
    assert_eq!(back.name, "old");
    assert_eq!(back.frames[0].cels[0][0], [1, 2, 3, 255]);
    assert_eq!(back.frames[0].cels[0][3], [4, 5, 6, 255]);
}

#[test]
fn compact_storage_bounds_every_valid_document() {
    // Worst case: MAX_PIXELS cel pixels -> ~90 MiB base64, under the
    // 256 MiB load cap, without allocating enormous fixtures.
    const {
        assert!(
            dust::engine::MAX_PIXELS * 4 * 4 / 3 < 256 * 1024 * 1024,
            "compact bound must fit the load cap"
        )
    }
    // A 256x256 doc is ~1.2 MiB nested but must stay small on disk.
    let dir = workdir("boundsize");
    let path = dir.join("b.dust");
    let d = Document::new("b".into(), 256, 256).unwrap();
    io::save(&path, &d, 0, None).unwrap();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size < 512 * 1024, "compact file was {size} bytes");
    let (back, _) = io::load(&path).unwrap();
    assert_eq!(back, d);
}

#[test]
fn compact_rejects_mismatched_cel_bytes() {
    use base64::Engine;
    let dir = workdir("badcel");
    let path = dir.join("bad.dust");
    let short = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]);
    let v2 = serde_json::json!({
        "kind": "dust-pixel", "revision": 0,
        "document": {
            "format": 2, "name": "x", "width": 2, "height": 2,
            "layers": [{"name": "Ink", "visible": true, "locked": false, "opacity": 255}],
            "frames": [{"duration_ms": 100, "cels": [short]}],
            "palette": [[1,2,3,255]], "tags": []
        }
    });
    std::fs::write(&path, serde_json::to_vec(&v2).unwrap()).unwrap();
    assert!(io::load(&path).is_err());
}

#[test]
fn sheet_png_json_alias_is_rejected_before_mutation() {
    let dir = workdir("alias");
    // Pre-existing file must be preserved byte-for-byte.
    std::fs::write(dir.join("s.json"), b"{\"keep\":true}").unwrap();
    let d = pair_doc("a", [9, 9, 9, 255]);
    let err = io::export_sheet(&d, &dir.join("s.json"), 1, 0).unwrap_err();
    assert!(err.to_string().contains("alias"), "{err}");
    assert_eq!(
        std::fs::read(dir.join("s.json")).unwrap(),
        b"{\"keep\":true}"
    );
    let files = dir_files(&dir);
    assert_eq!(files, vec!["s.json".to_string()], "{files:?}");
}

#[test]
fn symlinked_journal_sidecar_is_refused() {
    let dir = workdir("journallink");
    let outside = workdir("journallink-out");
    std::fs::write(outside.join("victim.bin"), b"untouched").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("victim.bin"), dir.join("s.sheet.journal")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(outside.join("victim.bin"), dir.join("s.sheet.journal"))
        .unwrap();
    let d = pair_doc("s", [1, 2, 3, 255]);
    let err = io::export_sheet(&d, &dir.join("s.png"), 1, 0).unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
    // Out-of-workspace target preserved; no pair output created.
    assert_eq!(
        std::fs::read(outside.join("victim.bin")).unwrap(),
        b"untouched"
    );
    assert!(!dir.join("s.png").exists());
    assert!(!dir.join("s.json").exists());
}

#[test]
fn corrupt_journal_fails_closed_with_recovery_route() {
    let dir = workdir("badjournal");
    let old = pair_doc("old", [10, 10, 10, 255]);
    io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap();
    let old_png = std::fs::read(dir.join("s.png")).unwrap();
    let old_json = std::fs::read(dir.join("s.json")).unwrap();
    std::fs::write(dir.join("s.sheet.journal"), b"{not a journal").unwrap();
    let new = pair_doc("new", [200, 20, 20, 255]);
    // Fail closed: actionable error, unknown originals preserved.
    let err = io::export_sheet(&new, &dir.join("s.png"), 1, 0).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("corrupt") && msg.contains("blocked"), "{msg}");
    assert!(msg.contains("s.sheet.journal"), "{msg}");
    assert!(msg.contains("fresh name"), "{msg}");
    assert_eq!(std::fs::read(dir.join("s.png")).unwrap(), old_png);
    assert_eq!(std::fs::read(dir.join("s.json")).unwrap(), old_json);
    assert!(dir.join("s.sheet.journal").exists());
    // Documented operator route: matched pair verified, journal removed.
    std::fs::remove_file(dir.join("s.sheet.journal")).unwrap();
    io::export_sheet(&new, &dir.join("s.png"), 1, 0).unwrap();
    assert_ne!(std::fs::read(dir.join("s.png")).unwrap(), old_png);
}

#[test]
fn foreign_journal_fails_closed() {
    let dir = workdir("foreignjournal");
    let old = pair_doc("old", [10, 10, 10, 255]);
    io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap();
    // Journal naming a different pair (e.g. left by an "s.PNG" alias path).
    let foreign = serde_json::json!({
        "png_target": dir.join("other.png"), "json_target": dir.join("other.json"),
        "old_png": null, "old_json": null, "new_png": [], "new_json": []
    });
    std::fs::write(
        dir.join("s.sheet.journal"),
        serde_json::to_vec(&foreign).unwrap(),
    )
    .unwrap();
    let err = io::export_sheet(&old, &dir.join("s.png"), 1, 0).unwrap_err();
    assert!(err.to_string().contains("another pair"), "{err}");
}

#[test]
fn sheet_case_variant_alias_rejected_before_mutation() {
    // Upper/mixed-case `.JSON`/`.JsOn` must fail before any write, preserving
    // seeded sentinel bytes and leaving the directory listing unchanged.
    for name in ["alias.JSON", "aliasmixed.JsOn"] {
        let dir = workdir(&format!("alias-{}", name.replace('.', "-")));
        let target = dir.join(name);
        let sentinel = b"SENTINEL-ALIAS-v1";
        std::fs::write(&target, sentinel).unwrap();
        let before = {
            let mut v = dir_files(&dir);
            v.sort();
            v
        };
        let d = pair_doc("a", [9, 9, 9, 255]);
        let err = io::export_sheet(&d, &target, 1, 0).unwrap_err();
        assert!(err.to_string().contains("alias"), "{name}: {err}");
        assert_eq!(std::fs::read(&target).unwrap(), sentinel, "{name}");
        let mut after = dir_files(&dir);
        after.sort();
        assert_eq!(after, before, "{name}: {after:?}");
        assert!(
            !after.iter().any(|f| f.contains("journal")
                || f.contains("lock")
                || f.contains("stage")
                || f.ends_with(".json")),
            "{name}: {after:?}"
        );
    }
}

#[test]
fn sheet_portable_policy_unit_cases() {
    use std::path::Path;
    // Minimum case variants.
    assert!(io::is_json_sheet_target(Path::new("a.json")));
    assert!(io::is_json_sheet_target(Path::new("a.JSON")));
    assert!(io::is_json_sheet_target(Path::new("a.JsOn")));
    // Unicode long-s case-folds to S via uppercase.
    assert!(io::is_json_sheet_target(Path::new("a.j\u{17f}on")));
    // Ordinary PNG/GIF are not JSON targets.
    assert!(!io::is_json_sheet_target(Path::new("s.png")));
    assert!(!io::is_json_sheet_target(Path::new("a.gif")));
    assert!(!io::is_json_sheet_target(Path::new("noext")));
    // Alias comparison: PNG vs derived metadata.
    assert!(io::sheet_targets_alias(
        Path::new("alias.JSON"),
        Path::new("alias.json")
    ));
    assert!(io::sheet_targets_alias(
        Path::new("aliasmixed.JsOn"),
        Path::new("aliasmixed.json")
    ));
    // `alias.JSON.` derives `alias.JSON.json`: different names, no alias claim.
    let png = Path::new("alias.JSON.");
    let meta = png.with_extension("json");
    assert_eq!(
        meta.file_name().unwrap().to_string_lossy(),
        "alias.JSON.json"
    );
    assert!(!io::sheet_targets_alias(png, &meta));
    assert!(!io::is_json_sheet_target(png));
}

#[test]
fn sheet_normal_png_pair_still_commits_exact_pixels() {
    let dir = workdir("alias-positive");
    let d = pair_doc("pos", [11, 22, 33, 255]);
    let png = dir.join("ok.png");
    let meta = io::export_sheet(&d, &png, 1, 0).unwrap();
    let json_path = dir.join("ok.json");
    assert!(png.exists() && json_path.exists());
    let img = image::ImageReader::open(&png)
        .unwrap()
        .decode()
        .unwrap()
        .to_rgba8();
    assert_eq!(img.dimensions(), (8, 6));
    assert_eq!(img.get_pixel(0, 0).0, [11, 22, 33, 255]);
    assert_eq!(meta["meta"]["image"].as_str().unwrap(), "ok.png");
}

/// Build a nonsquare doc with one distinct solid color per frame.
fn solid_frames_doc(name: &str, w: u32, h: u32, colors: &[[u8; 4]]) -> Document {
    let mut d = Document::new(name.into(), w, h).unwrap();
    let mut e = dust::engine::Editor::new(d).unwrap();
    let rev = e.revision;
    // Frame 0: paint solid.
    e.apply(
        &[Command::Rect {
            frame: 0,
            layer: 0,
            rect: dust::engine::Region {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            color: colors[0],
            filled: true,
        }],
        Some(rev),
    )
    .unwrap();
    for (i, c) in colors.iter().enumerate().skip(1) {
        let rev = e.revision;
        e.apply(
            &[Command::AddFrame {
                copy: None,
                duration_ms: 100 + i as u32,
            }],
            Some(rev),
        )
        .unwrap();
        let rev = e.revision;
        e.apply(
            &[Command::Rect {
                frame: i,
                layer: 0,
                rect: dust::engine::Region {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                },
                color: *c,
                filled: true,
            }],
            Some(rev),
        )
        .unwrap();
    }
    d = e.doc;
    d
}

fn decode_sheet(png: &std::path::Path) -> image::RgbaImage {
    image::ImageReader::open(png)
        .unwrap()
        .decode()
        .unwrap()
        .to_rgba8()
}

#[test]
fn filtered_sheet_wide_cells_use_height_for_row_pitch() {
    // Regression: filtered writer used cell width for the row pitch, so the
    // third 12x8 cell landed at y=14 instead of y=10.
    let dir = workdir("sheet-wide");
    let colors = [[200, 20, 20, 255], [20, 200, 20, 255], [20, 20, 200, 255]];
    let d = solid_frames_doc("wide", 12, 8, &colors);
    let png = dir.join("w.png");
    let meta = io::export_sheet_filtered(&d, &png, vec![0, 1, 2], 2, 1, None, 1).unwrap();
    let img = decode_sheet(&png);
    // (12+1)*2+1 = 27 wide; (8+1)*2+1 = 19 tall.
    assert_eq!(img.dimensions(), (27, 19));
    let frames = meta["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(
        (
            frames[0]["frame"]["x"].as_u64().unwrap(),
            frames[0]["frame"]["y"].as_u64().unwrap()
        ),
        (1, 1)
    );
    assert_eq!(
        (
            frames[1]["frame"]["x"].as_u64().unwrap(),
            frames[1]["frame"]["y"].as_u64().unwrap()
        ),
        (14, 1)
    );
    assert_eq!(
        (
            frames[2]["frame"]["x"].as_u64().unwrap(),
            frames[2]["frame"]["y"].as_u64().unwrap()
        ),
        (1, 10)
    );
    for f in frames {
        assert_eq!(f["frame"]["w"].as_u64().unwrap(), 12);
        assert_eq!(f["frame"]["h"].as_u64().unwrap(), 8);
    }
    assert_eq!(meta["meta"]["size"]["w"].as_u64().unwrap(), 27);
    assert_eq!(meta["meta"]["size"]["h"].as_u64().unwrap(), 19);
    // Exact cell pixels (independent of writer math).
    assert_eq!(img.get_pixel(1, 1).0, colors[0]);
    assert_eq!(img.get_pixel(12, 8).0, colors[0]);
    assert_eq!(img.get_pixel(14, 1).0, colors[1]);
    assert_eq!(img.get_pixel(1, 10).0, colors[2]);
    assert_eq!(img.get_pixel(12, 17).0, colors[2]);
    // Padding gutters stay transparent.
    assert_eq!(img.get_pixel(0, 0).0[3], 0);
    assert_eq!(img.get_pixel(13, 1).0[3], 0);
    assert_eq!(img.get_pixel(1, 9).0[3], 0);
    // Source bboxes valid: inside sheet, non-overlapping.
    let mut boxes = vec![];
    for f in frames {
        let (x, y, w, h) = (
            f["frame"]["x"].as_u64().unwrap(),
            f["frame"]["y"].as_u64().unwrap(),
            f["frame"]["w"].as_u64().unwrap(),
            f["frame"]["h"].as_u64().unwrap(),
        );
        assert!(x + w <= 27 && y + h <= 19, "cell out of bounds");
        boxes.push((x, y, w, h));
    }
    assert!(boxes[0] != boxes[1] && boxes[1] != boxes[2] && boxes[0] != boxes[2]);
}

#[test]
fn filtered_sheet_tall_cells_subset_scaled_reordered() {
    // 8x12 tall cells: row pitch must use height (12), not width (8).
    let dir = workdir("sheet-tall");
    let colors = [[200, 20, 20, 255], [20, 200, 20, 255], [20, 20, 200, 255]];
    let d = solid_frames_doc("tall", 8, 12, &colors);
    let png = dir.join("t.png");
    let meta = io::export_sheet_filtered(&d, &png, vec![0, 1, 2], 2, 1, None, 1).unwrap();
    let img = decode_sheet(&png);
    // (8+1)*2+1 = 19 wide; (12+1)*2+1 = 27 tall.
    assert_eq!(img.dimensions(), (19, 27));
    let frames = meta["frames"].as_array().unwrap();
    assert_eq!(
        (
            frames[2]["frame"]["x"].as_u64().unwrap(),
            frames[2]["frame"]["y"].as_u64().unwrap()
        ),
        (1, 14)
    );
    assert_eq!(img.get_pixel(1, 14).0, colors[2]);
    assert_eq!(img.get_pixel(8, 25).0, colors[2]);
    assert_eq!(img.get_pixel(9, 14).0[3], 0);

    // Subset + scale + reorder + no padding: order [2,0], scale 2.
    // Cell 16x24; sheet 32x24; meta durations follow export order.
    let png2 = dir.join("t2.png");
    let meta2 = io::export_sheet_filtered(&d, &png2, vec![2, 0], 2, 0, None, 2).unwrap();
    let img2 = decode_sheet(&png2);
    assert_eq!(img2.dimensions(), (32, 24));
    let f2 = meta2["frames"].as_array().unwrap();
    assert_eq!(f2.len(), 2);
    assert_eq!(
        (
            f2[0]["frame"]["x"].as_u64().unwrap(),
            f2[0]["frame"]["y"].as_u64().unwrap()
        ),
        (0, 0)
    );
    assert_eq!(
        (
            f2[1]["frame"]["x"].as_u64().unwrap(),
            f2[1]["frame"]["y"].as_u64().unwrap()
        ),
        (16, 0)
    );
    assert_eq!(f2[0]["frame"]["w"].as_u64().unwrap(), 16);
    assert_eq!(f2[0]["frame"]["h"].as_u64().unwrap(), 24);
    // First exported cell is source frame 2 (blue), second is frame 0 (red).
    assert_eq!(img2.get_pixel(0, 0).0, colors[2]);
    assert_eq!(img2.get_pixel(15, 23).0, colors[2]);
    assert_eq!(img2.get_pixel(16, 0).0, colors[0]);
    assert_eq!(img2.get_pixel(31, 23).0, colors[0]);
    // Durations follow order: frame2 duration 102, frame0 duration 100.
    assert_eq!(f2[0]["duration"].as_u64().unwrap(), 102);
    assert_eq!(f2[1]["duration"].as_u64().unwrap(), 100);
}

#[test]
fn legacy_sheet_wide_cells_match_filtered_geometry() {
    // Same 12x8 geometry through the legacy full-doc path (shared helper):
    // guards against the two writers diverging again.
    let dir = workdir("sheet-legacy-wide");
    let colors = [[200, 20, 20, 255], [20, 200, 20, 255], [20, 20, 200, 255]];
    let d = solid_frames_doc("wide", 12, 8, &colors);
    let png = dir.join("w.png");
    let meta = io::export_sheet(&d, &png, 2, 1).unwrap();
    let img = decode_sheet(&png);
    assert_eq!(img.dimensions(), (27, 19));
    let frames = meta["frames"].as_array().unwrap();
    assert_eq!(
        (
            frames[2]["frame"]["x"].as_u64().unwrap(),
            frames[2]["frame"]["y"].as_u64().unwrap()
        ),
        (1, 10)
    );
    assert_eq!(img.get_pixel(1, 10).0, colors[2]);
}

#[test]
fn sheet_recovery_preserves_unrelated_files_and_retries_read_errors() {
    use dust::io::{FailPoint, export_sheet_inner};
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("sprite.png");
    let json = png.with_extension("json");
    let journal = png.with_extension("sheet.journal");
    let other = dir.path().join("other.dust-stage");
    std::fs::write(&other, b"another export").unwrap();
    let doc = pair_doc("sprite", [1, 2, 3, 255]);
    assert!(export_sheet_inner(&doc, &png, 1, 0, FailPoint::BeforePngRename).is_err());
    std::fs::create_dir(&json).unwrap();
    assert!(io::export_sheet(&doc, &png, 1, 0).is_err());
    assert!(journal.is_file());
    std::fs::remove_dir(&json).unwrap();
    io::export_sheet(&doc, &png, 1, 0).unwrap();
    assert!(!journal.exists());
    assert_eq!(std::fs::read(other).unwrap(), b"another export");
}

#[test]
fn layer_filter_respects_stack_order_opacity_and_duplicates() {
    let mut doc = pair_doc("layers", [200, 10, 20, 255]);
    let mut top = doc.layers[0].clone();
    top.visible = false;
    top.opacity = 128;
    doc.layers.push(top);
    let n = (doc.width * doc.height) as usize;
    doc.frames[0]
        .cels
        .push(std::sync::Arc::new(vec![[10, 20, 200, 255]; n]));
    let filtered = io::composite_filtered(&doc, 0, Some(&[1, 0, 1])).unwrap();
    doc.layers[1].visible = true;
    assert_eq!(filtered, doc.composite(0).unwrap());
}
