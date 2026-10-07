use crate::engine::{Color, Document, Frame, Layer, MAX_PIXELS, Tag};
use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use image::{ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Serialize, Deserialize)]
struct Project {
    kind: String,
    revision: u64,
    document: serde_json::Value,
}
#[derive(Clone, Debug, PartialEq)]
pub struct FileStamp(pub Vec<u8>);
/// Compact on-disk form (format 2): cels are base64 RGBA instead of nested
/// JSON arrays. A valid all-white 4096x4096 cel needs ~288 MiB nested but
/// only ~22 MiB base64, so every valid document (at most MAX_PIXELS cel
/// pixels, i.e. ~90 MiB worst case) fits the 256 MiB load cap below.
/// The loader still reads legacy format-1 nested projects.
#[derive(Serialize, Deserialize)]
struct CompactDoc {
    format: u32,
    name: String,
    width: u32,
    height: u32,
    layers: Vec<Layer>,
    frames: Vec<CompactFrame>,
    palette: Vec<Color>,
    tags: Vec<Tag>,
}
#[derive(Serialize, Deserialize)]
struct CompactFrame {
    duration_ms: u32,
    cels: Vec<String>,
}
/// Base64 ceiling for one cel: 4096x4096 RGBA bytes, inflated 4/3 plus slack.
const MAX_CEL_B64: usize = 96 * 1024 * 1024;
fn compact_doc(doc: &Document) -> CompactDoc {
    let frames = doc
        .frames
        .iter()
        .map(|f| CompactFrame {
            duration_ms: f.duration_ms,
            cels: f
                .cels
                .iter()
                .map(|cel| {
                    let flat: Vec<u8> = cel.iter().flatten().copied().collect();
                    base64::engine::general_purpose::STANDARD.encode(&flat)
                })
                .collect(),
        })
        .collect();
    CompactDoc {
        format: 2,
        name: doc.name.clone(),
        width: doc.width,
        height: doc.height,
        layers: doc.layers.clone(),
        frames,
        palette: doc.palette.clone(),
        tags: doc.tags.clone(),
    }
}
fn expand_doc(value: &serde_json::Value) -> Result<Document> {
    let format = value.get("format").and_then(|v| v.as_u64()).unwrap_or(0);
    if format == 1 {
        return serde_json::from_value::<Document>(value.clone())
            .context("invalid v1 Dust project");
    }
    ensure!(format == 2, "unsupported document version");
    let c: CompactDoc = serde_json::from_value(value.clone()).context("invalid v2 Dust project")?;
    let expect = c.width as usize * c.height as usize * 4;
    let mut frames = Vec::with_capacity(c.frames.len());
    for f in &c.frames {
        let mut cels = Vec::with_capacity(f.cels.len());
        for b64 in &f.cels {
            ensure!(b64.len() <= MAX_CEL_B64, "cel exceeds size bound");
            let raw = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .context("invalid cel encoding")?;
            ensure!(raw.len() == expect, "cel size mismatch");
            cels.push(Arc::new(
                raw.chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect::<Vec<Color>>(),
            ));
        }
        frames.push(Frame {
            duration_ms: f.duration_ms,
            cels,
        });
    }
    Ok(Document {
        // Engine document model stays version 1 in memory; the envelope
        // `format` above only selects the on-disk cel encoding.
        format: 1,
        name: c.name,
        width: c.width,
        height: c.height,
        layers: c.layers,
        frames,
        palette: c.palette,
        tags: c.tags,
    })
}
pub fn load(path: &Path) -> Result<(Document, FileStamp)> {
    ensure!(
        fs::metadata(path)?.len() <= 256 * 1024 * 1024,
        "project too large"
    );
    let bytes = fs::read(path)?;
    let p: Project = serde_json::from_slice(&bytes).context("invalid Dust project")?;
    ensure!(p.kind == "dust-pixel", "not a Dust project");
    let doc = expand_doc(&p.document)?;
    doc.validate()?;
    Ok((doc, FileStamp(bytes)))
}
pub fn save(
    path: &Path,
    doc: &Document,
    revision: u64,
    expected: Option<&FileStamp>,
) -> Result<FileStamp> {
    doc.validate()?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let lockpath = path.with_extension("dust.lock");
    refuse_symlink(&lockpath, "lock")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lockpath)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("project is being saved by another process")?;
    if let Some(stamp) = expected {
        ensure!(
            fs::read(path).ok().as_ref() == Some(&stamp.0),
            "file conflict: project changed on disk; open it again or Save As"
        );
    }
    let bytes = serde_json::to_vec(&Project {
        kind: "dust-pixel".into(),
        revision,
        document: serde_json::to_value(compact_doc(doc))?,
    })?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(FileStamp(bytes))
}
pub fn rgba(doc: &Document, frame: usize) -> Result<RgbaImage> {
    let pixels = doc.composite(frame)?;
    Ok(RgbaImage::from_raw(
        doc.width,
        doc.height,
        pixels.into_iter().flatten().collect(),
    )
    .expect("validated dimensions"))
}
pub fn png(doc: &Document, frame: usize, scale: u32) -> Result<Vec<u8>> {
    ensure!((1..=32).contains(&scale), "scale must be 1..32");
    ensure!(
        doc.width as u64 * doc.height as u64 * (scale as u64).pow(2) <= MAX_PIXELS as u64,
        "preview too large"
    );
    let original = rgba(doc, frame)?;
    let img = if scale == 1 {
        original
    } else {
        image::imageops::resize(
            &original,
            doc.width * scale,
            doc.height * scale,
            image::imageops::FilterType::Nearest,
        )
    };
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}
fn read_png(path: &Path) -> Result<RgbaImage> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.to_rgba8())
}
pub fn import_png(path: &Path, cell: Option<[u32; 2]>) -> Result<Document> {
    let img = read_png(path)?;
    let [w, h] = cell.unwrap_or([img.width(), img.height()]);
    ensure!(
        w > 0 && h > 0 && img.width() % w == 0 && img.height() % h == 0,
        "sheet dimensions must divide evenly by cell dimensions"
    );
    let mut d = Document::new(
        path.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        w,
        h,
    )?;
    let count = (img.width() / w) as usize * (img.height() / h) as usize;
    ensure!(
        count <= 1024 && img.width() as usize * img.height() as usize <= MAX_PIXELS,
        "sheet too large"
    );
    d.frames.clear();
    let mut palette = vec![[0; 4]];
    for row in 0..img.height() / h {
        for col in 0..img.width() / w {
            let mut cel = vec![];
            for y in 0..h {
                for x in 0..w {
                    let color = img.get_pixel(col * w + x, row * h + y).0;
                    cel.push(color);
                    if palette.len() < 256 && !palette.contains(&color) {
                        palette.push(color);
                    }
                }
            }
            d.frames.push(Frame {
                duration_ms: 100,
                cels: vec![Arc::new(cel)],
            });
        }
    }
    d.palette = palette;
    d.validate()?;
    Ok(d)
}
pub fn export_sheet(
    doc: &Document,
    path: &Path,
    columns: usize,
    padding: u32,
) -> Result<serde_json::Value> {
    export_sheet_inner(doc, path, columns, padding, FailPoint::None).map(|(meta, _)| meta)
}
/// Failure-injection hook for tests. `FailPoint::None` is the production
/// path; the other variants abort at exact commit stages to prove the old
/// pair survives and recovery completes or restores a full pair.
#[derive(Clone, Copy, PartialEq)]
pub enum FailPoint {
    None,
    /// Abort after staging + journal, before any target is replaced.
    BeforePngRename,
    /// Abort after the PNG rename, before the JSON rename.
    BetweenRenames,
    /// Abort after both renames, before journal removal.
    BeforeJournalRemove,
}
/// Portable conservative paired-export filename policy.
///
/// `export_sheet` writes two files that must stay distinct: the sheet PNG
/// (`path`) and its JSON metadata (`path` with a `.json` extension). On
/// case-insensitive filesystems (default macOS APFS) and on Windows (which
/// additionally ignores trailing ASCII spaces/dots), two lexically different
/// spellings can address one file, so the second rename would clobber the
/// first and destroy data. This was reproduced with `atlas.JSON` /
/// `atlasmixed.JsOn` (see `.delegation/export-case-repro-result.md`).
///
/// Preflight comparison only (never a rename): file names are compared via
/// `trim_end_matches([' ', '.'])` + Unicode `to_uppercase` (covers
/// `.json`/`.JSON`/`.JsOn` at minimum; long-`ſ` case-folds to `S` via
/// uppercase). Both the PNG target and the derived metadata name are
/// normalized the same way, with no OS guesses or extra dependencies.
/// `metadata` generation still uses the normal `with_extension("json")`.
///
/// Conservative examples validated by reasoning (not by Windows execution,
/// which remains unverified on this host):
///
/// - `alias.JSON` vs `alias.json` normalize equal, so alias, reject.
/// - `alias.json ` (trailing space) vs `alias.json` normalize equal on a
///   Windows-style trim, so alias, reject.
/// - `alias.JSON.` derives metadata `alias.JSON.json`; normalized names are
///   `ALIAS.JSON` vs `ALIAS.JSON.JSON`, so different and no alias is claimed
///   (no false positive); the direct `.json`-extension check below also
///   leaves it alone since its raw extension is empty.
///
/// Direct `.json`-looking PNG names are rejected even if a future
/// `with_extension` spelling ever diverged, so symlink/lock/journal sidecars
/// cannot bypass the guard: the check runs before any write, lock, or
/// journal.
pub fn is_json_sheet_target(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains('.') {
        return false;
    }
    let ext = name.rsplit('.').next().unwrap_or("");
    ext.trim_end_matches([' ', '.']).to_uppercase() == "JSON"
}

/// True when the PNG target and its derived JSON metadata would normalize to
/// the same file name under the portable policy above.
pub fn sheet_targets_alias(png: &Path, json: &Path) -> bool {
    fn key(p: &Path) -> String {
        p.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
            .trim_end_matches([' ', '.'])
            .to_uppercase()
    }
    key(png) == key(json)
}

/// Shared sprite-sheet grid geometry: cell pitch uses width for columns and
/// height for rows. Both legacy and filtered writers go through these so a
/// nonsquare cell (e.g. 12x8) cannot regress one path into using width for
/// the row pitch again.
pub fn sheet_grid_dims(cw: u32, ch: u32, columns: usize, rows: usize, padding: u32) -> (u32, u32) {
    (
        (cw + padding) * columns as u32 + padding,
        (ch + padding) * rows as u32 + padding,
    )
}

pub fn sheet_cell_pos(k: usize, columns: usize, cw: u32, ch: u32, padding: u32) -> (u32, u32) {
    (
        padding + (k % columns) as u32 * (cw + padding),
        padding + (k / columns) as u32 * (ch + padding),
    )
}

pub fn export_sheet_inner(
    doc: &Document,
    path: &Path,
    columns: usize,
    padding: u32,
    fail: FailPoint,
) -> Result<(serde_json::Value, SheetOutcome)> {
    let json_path = path.with_extension("json");
    ensure!(
        !is_json_sheet_target(path),
        "sheet PNG path must not use a .json extension: PNG and JSON targets would alias"
    );
    ensure!(
        !sheet_targets_alias(path, &json_path),
        "sheet PNG path must not alias its JSON metadata: PNG and JSON targets would alias"
    );
    ensure!(
        columns > 0 && columns <= 1024 && padding <= 64,
        "invalid columns or padding"
    );
    let columns = columns.min(doc.frames.len());
    let rows = doc.frames.len().div_ceil(columns);
    let (w, h) = sheet_grid_dims(doc.width, doc.height, columns, rows, padding);
    ensure!(w as u64 * h as u64 <= MAX_PIXELS as u64, "sheet too large");
    let mut sheet = RgbaImage::new(w, h);
    let mut frames = vec![];
    for (i, f) in doc.frames.iter().enumerate() {
        let (x, y) = sheet_cell_pos(i, columns, doc.width, doc.height, padding);
        image::imageops::overlay(&mut sheet, &rgba(doc, i)?, x as i64, y as i64);
        frames.push(serde_json::json!({"filename":format!("{}-{}",doc.name,i),"frame":{"x":x,"y":y,"w":doc.width,"h":doc.height},"rotated":false,"trimmed":false,"spriteSourceSize":{"x":0,"y":0,"w":doc.width,"h":doc.height},"sourceSize":{"w":doc.width,"h":doc.height},"duration":f.duration_ms}));
    }
    let meta = serde_json::json!({"frames":frames,"meta":{"app":"Dust","version":"1","image":path.file_name().unwrap_or_default().to_string_lossy(),"format":"RGBA8888","size":{"w":w,"h":h},"scale":"1","frameTags":doc.tags.iter().map(|t|serde_json::json!({"name":t.name,"from":t.from,"to":t.to,"direction":"forward"})).collect::<Vec<_>>()}});
    let mut out = Cursor::new(vec![]);
    sheet.write_to(&mut out, image::ImageFormat::Png)?;
    let recovered = commit_pair(
        path,
        &json_path,
        &out.into_inner(),
        &serde_json::to_vec_pretty(&meta)?,
        fail,
    )?;
    Ok((
        meta,
        if recovered {
            SheetOutcome::RecoveredThenCommitted
        } else {
            SheetOutcome::Committed
        },
    ))
}
/// How a sheet export finished: a fresh commit, or a commit that first
/// recovered a previous interrupted pair write (see `commit_pair`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SheetOutcome {
    Committed,
    RecoveredThenCommitted,
}
#[derive(Serialize, Deserialize)]
struct PairJournal {
    png_target: PathBuf,
    json_target: PathBuf,
    old_png: Option<Vec<u8>>,
    old_json: Option<Vec<u8>>,
    new_png: Vec<u8>,
    new_json: Vec<u8>,
}
/// Commit two files (sheet PNG + JSON metadata) as a cooperating pair.
///
/// Contract: both new payloads are fully prepared in memory first; staged
/// temp files plus a journal (old pair bytes + new pair bytes) are fsynced;
/// then the two atomic renames run under an exclusive pair lock. If the
/// second rename fails, the old PNG is rewritten from the journal so a new
/// PNG is never left beside old metadata. If the process crashes between
/// the two renames, the journal remains and the *next* `commit_pair` for
/// the same pair recovers first: when both targets already equal the
/// journaled new bytes the interrupted commit is treated as complete,
/// otherwise the old pair is restored before proceeding.
///
/// Limitation: a crash strictly between the two renames leaves
/// PNG-new/JSON-old on disk until the next export to that pair recovers
/// it. Cooperating processes serialize on the pair lock; concurrent
/// directory replacement between path validation and use (TOCTOU) is
/// documented in `workspace_path`, not prevented here.
fn commit_pair(
    png: &Path,
    json: &Path,
    new_png: &[u8],
    new_json: &[u8],
    fail: FailPoint,
) -> Result<bool> {
    let parent = png
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(
        json.parent().unwrap_or(Path::new(".")) == parent,
        "pair files must share a directory"
    );
    let lock_path = png.with_extension("sheet.lock");
    let journal_path = png.with_extension("sheet.journal");
    refuse_symlink(&lock_path, "lock")?;
    refuse_symlink(&journal_path, "journal")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .context("sheet pair is being written by another process")?;
    let recovered = recover_pair(&journal_path, png, json)?;
    // Stage new payloads under unique names; nothing user-visible yet.
    let staged_png = stage_temp(parent, new_png)?;
    let staged_json = stage_temp(parent, new_json)?;
    let journal = PairJournal {
        png_target: png.to_path_buf(),
        json_target: json.to_path_buf(),
        old_png: fs::read(png).ok(),
        old_json: fs::read(json).ok(),
        new_png: new_png.to_vec(),
        new_json: new_json.to_vec(),
    };
    write_journal(&journal_path, &journal)?;
    if fail == FailPoint::BeforePngRename {
        anyhow::bail!("injected failure before PNG rename (old pair untouched)");
    }
    if let Err(e) = fs::rename(&staged_png, png).context("PNG rename failed") {
        cleanup_pair(&journal_path, &[&staged_png, &staged_json]);
        return Err(e);
    }
    // Test-only real-PID crash barrier (absent in production builds).
    // When `DUST_TEST_BETWEEN_RENAMES_DIR` is set, the child has just
    // installed PNG-new beside JSON-old with the journal fsynced and the
    // pair lock held. It durably writes `<png>.phase-png-new`, fsyncs it,
    // then waits (bounded) for the parent to observe the true crash-window
    // state and SIGKILL it. Production `cfg(not(test))` contains none of
    // this: no env read, no marker, no wait. The public `FailPoint` enum is
    // unchanged; canonical `export_sheet` always passes `FailPoint::None`.
    #[cfg(test)]
    {
        if let Ok(dir) = std::env::var("DUST_TEST_BETWEEN_RENAMES_DIR") {
            let marker = png.with_extension("phase-png-new");
            if let Ok(mut f) = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&marker)
            {
                use std::io::Write;
                let _ = writeln!(
                    f,
                    "png-new json-old journal-present pid={}",
                    std::process::id()
                );
                let _ = f.sync_all();
            }
            // Bounded wait: parent observes then kills (SIGKILL). If the
            // release file appears the child completes normally; on timeout
            // it exits abruptly WITHOUT the JSON rename or cleanup, leaving
            // the genuine PNG-new/JSON-old + journal state for recovery.
            // No handler runs on SIGKILL; `process::exit` below also skips
            // destructors so no cleanup can hide the crash state.
            let release = std::path::Path::new(&dir).join("DUST_RELEASE_BETWEEN_RENAMES");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
            while std::time::Instant::now() < deadline {
                if release.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if !release.exists() {
                // Leave PNG-new/JSON-old/journal/marker; skip JSON rename.
                // Exit code 42 marks barrier-timeout (parent should have
                // killed first; tests treat timeout as a coordination miss,
                // still recoverable, but report the gap truthfully).
                let _ = fs::remove_file(&staged_json);
                std::process::exit(42);
            }
            let _ = fs::remove_file(&marker);
        }
    }
    if fail == FailPoint::BetweenRenames {
        // PNG is new, JSON is old: restore the old PNG so the pair matches.
        if let Some(old) = &journal.old_png {
            let _ = atomic_write(png, old);
        } else {
            let _ = fs::remove_file(png);
        }
        anyhow::bail!("injected failure between renames (old pair restored)");
    }
    if let Err(e) = fs::rename(&staged_json, json).context("JSON rename failed") {
        if let Some(old) = &journal.old_png {
            let _ = atomic_write(png, old);
        } else {
            let _ = fs::remove_file(png);
        }
        cleanup_pair(&journal_path, &[&staged_json]);
        return Err(e);
    }
    if fail == FailPoint::BeforeJournalRemove {
        anyhow::bail!("injected failure before journal removal (pair complete)");
    }
    cleanup_pair(&journal_path, &[]);
    Ok(recovered)
}
fn stage_temp(parent: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let mut file = tempfile::Builder::new()
        .suffix(".dust-stage")
        .tempfile_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file.into_temp_path().keep()?)
}
fn write_journal(path: &Path, journal: &PairJournal) -> Result<()> {
    let bytes = serde_json::to_vec(journal)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
/// Recover an interrupted pair commit. Returns true when a journal was
/// found and resolved. A journal whose new bytes already match both targets
/// means the commit finished before the crash: just clean up. Otherwise the
/// old pair is restored so the next export starts from a matched pair.
///
/// Fail-closed corruption policy: an unreadable journal, or one naming a
/// different pair, blocks the export with an actionable error instead of
/// guessing. Nothing is deleted or overwritten: inspect the PNG/JSON
/// targets, and if they already form the intended matched pair, delete the
/// journal file and retry; otherwise export under a fresh name and reconcile
/// by hand.
fn recover_pair(journal_path: &Path, png: &Path, json: &Path) -> Result<bool> {
    let bytes = match fs::read(journal_path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let journal: PairJournal = serde_json::from_slice(&bytes).map_err(|e| {
        anyhow::anyhow!(
            "pair journal is corrupt ({}: {e}); exports to this pair are blocked to protect unknown originals. Inspect the PNG/JSON targets; if they form a matched pair, delete the journal and retry, otherwise export under a fresh name",
            journal_path.display()
        )
    })?;
    if journal.png_target != png || journal.json_target != json {
        anyhow::bail!(
            "pair journal targets another pair (journal covers {} + {}; this export covers {} + {}); exports here are blocked to protect unknown originals. Delete the journal only after verifying both pairs by hand, otherwise export under a fresh name",
            journal.png_target.display(),
            journal.json_target.display(),
            png.display(),
            json.display()
        );
    }
    let png_now = fs::read(&journal.png_target).ok();
    let json_now = fs::read(&journal.json_target).ok();
    if png_now.as_deref() == Some(journal.new_png.as_slice())
        && json_now.as_deref() == Some(journal.new_json.as_slice())
    {
        cleanup_pair(journal_path, &[]);
        return Ok(true);
    }
    restore_side(&journal.png_target, journal.old_png.as_deref());
    restore_side(&journal.json_target, journal.old_json.as_deref());
    cleanup_pair(journal_path, &[]);
    Ok(true)
}
fn restore_side(target: &Path, old: Option<&[u8]>) {
    match old {
        Some(bytes) => {
            let _ = atomic_write(target, bytes);
        }
        None => {
            let _ = fs::remove_file(target);
        }
    }
}
fn cleanup_pair(journal_path: &Path, staged: &[&PathBuf]) {
    for s in staged {
        let _ = fs::remove_file(s);
    }
    // Best effort: sweep orphaned staged temps from crashed runs. The
    // `.dust-stage` suffix is unique to this commit protocol.
    if let Some(parent) = journal_path.parent()
        && let Ok(entries) = fs::read_dir(parent)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("dust-stage") {
                let _ = fs::remove_file(&p);
            }
        }
    }
    let _ = fs::remove_file(journal_path);
}
/// Refuse symlinked lock/journal sidecars: following them could lock or
/// truncate files outside the workspace. `persist` renames already replace
/// (never follow) symlinks at the target itself.
fn refuse_symlink(path: &Path, kind: &str) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            !meta.file_type().is_symlink(),
            "refusing symlinked {kind} file: {}",
            path.display()
        );
    }
    Ok(())
}
pub fn export_gif(doc: &Document, path: &Path) -> Result<()> {
    export_gif_filtered(doc, path, (0..doc.frames.len()).collect(), None, 1)
}
/// Composite a single frame with an optional layer subset. `None` composites
/// all visible layers (legacy behavior); `Some` composites exactly the listed
/// layers in document order, ignoring visibility (explicit selection wins).
pub fn composite_filtered(
    doc: &Document,
    frame: usize,
    layers: Option<&[usize]>,
) -> Result<Vec<Color>> {
    let f = doc
        .frames
        .get(frame)
        .ok_or_else(|| anyhow::anyhow!("frame out of range"))?;
    let mut pixels = vec![[0; 4]; (doc.width * doc.height) as usize];
    match layers {
        None => Ok(doc.composite(frame)?),
        Some(sel) => {
            for li in sel {
                let l = doc
                    .layers
                    .get(*li)
                    .ok_or_else(|| anyhow::anyhow!("layer out of range"))?;
                let cel = f
                    .cels
                    .get(*li)
                    .ok_or_else(|| anyhow::anyhow!("cel/layer mismatch"))?;
                for (dst, src) in pixels.iter_mut().zip(cel.iter()) {
                    *dst = crate::engine::over(*dst, *src, l.opacity);
                }
            }
            Ok(pixels)
        }
    }
}

fn scaled_rgba(pixels: Vec<Color>, w: u32, h: u32, scale: u32) -> Result<RgbaImage> {
    ensure!((1..=32).contains(&scale), "scale must be 1..32");
    ensure!(
        w as u64 * h as u64 * (scale as u64).pow(2) <= MAX_PIXELS as u64,
        "scaled image too large"
    );
    let base = RgbaImage::from_raw(w, h, pixels.into_iter().flatten().collect())
        .ok_or_else(|| anyhow::anyhow!("invalid image size"))?;
    if scale == 1 {
        Ok(base)
    } else {
        Ok(image::imageops::resize(
            &base,
            w * scale,
            h * scale,
            image::imageops::FilterType::Nearest,
        ))
    }
}

fn encode_png(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

pub fn export_png_filtered(
    doc: &Document,
    path: &Path,
    frame: usize,
    layers: Option<&[usize]>,
    scale: u32,
) -> Result<()> {
    let px = composite_filtered(doc, frame, layers)?;
    let img = scaled_rgba(px, doc.width, doc.height, scale)?;
    atomic_write(path, &encode_png(&img)?)
}

/// Reindex tags for an ordered export selection. For each original tag, the
/// new range covers the exported positions whose source frame lies inside the
/// original range; tags with no overlap are omitted.
pub fn reindex_tags(tags: &[Tag], order: &[usize]) -> Vec<Tag> {
    let mut out = vec![];
    for t in tags {
        let mut pos: Vec<usize> = order
            .iter()
            .enumerate()
            .filter(|(_, src)| **src >= t.from && **src <= t.to)
            .map(|(j, _)| j)
            .collect();
        if pos.is_empty() {
            continue;
        }
        pos.sort_unstable();
        out.push(Tag {
            name: t.name.clone(),
            from: pos[0],
            to: pos[pos.len() - 1],
            // direction is emitted by the sheet writer
        });
    }
    out
}

pub fn export_sheet_filtered(
    doc: &Document,
    path: &Path,
    order: Vec<usize>,
    columns: usize,
    padding: u32,
    layers: Option<&[usize]>,
    scale: u32,
) -> Result<serde_json::Value> {
    use std::io::Cursor;
    ensure!(!order.is_empty(), "export selects no frames");
    ensure!(order.len() <= 1024, "export selects too many frames");
    for i in &order {
        ensure!(*i < doc.frames.len(), "export frame {i} out of range");
    }
    let json_path = path.with_extension("json");
    ensure!(
        !is_json_sheet_target(path),
        "sheet PNG path must not use a .json extension: PNG and JSON targets would alias"
    );
    ensure!(
        !sheet_targets_alias(path, &json_path),
        "sheet PNG path must not alias its JSON metadata: PNG and JSON targets would alias"
    );
    ensure!(
        columns > 0 && columns <= 1024 && padding <= 64,
        "invalid columns or padding"
    );
    ensure!((1..=32).contains(&scale), "scale must be 1..32");
    let cw = doc.width * scale;
    let ch = doc.height * scale;
    let columns = columns.min(order.len());
    let rows = order.len().div_ceil(columns);
    let (w, h) = sheet_grid_dims(cw, ch, columns, rows, padding);
    ensure!(w as u64 * h as u64 <= MAX_PIXELS as u64, "sheet too large");
    let mut sheet = RgbaImage::new(w, h);
    let mut frames_meta = vec![];
    for (k, src) in order.iter().enumerate() {
        let px = composite_filtered(doc, *src, layers)?;
        let img = scaled_rgba(px, doc.width, doc.height, scale)?;
        let (x, y) = sheet_cell_pos(k, columns, cw, ch, padding);
        image::imageops::overlay(&mut sheet, &img, x as i64, y as i64);
        let dur = doc.frames[*src].duration_ms;
        frames_meta.push(serde_json::json!({"filename":format!("{}-{}",doc.name,k),"frame":{"x":x,"y":y,"w":cw,"h":ch},"rotated":false,"trimmed":false,"spriteSourceSize":{"x":0,"y":0,"w":cw,"h":ch},"sourceSize":{"w":cw,"h":ch},"duration":dur}));
    }
    let tags = reindex_tags(&doc.tags, &order);
    let meta = serde_json::json!({"frames":frames_meta,"meta":{"app":"Dust","version":"1","image":path.file_name().unwrap_or_default().to_string_lossy(),"format":"RGBA8888","size":{"w":w,"h":h},"scale":scale.to_string(),"frameTags":tags.iter().map(|t|serde_json::json!({"name":t.name,"from":t.from,"to":t.to,"direction":"forward"})).collect::<Vec<_>>()}});
    let mut out = Cursor::new(vec![]);
    sheet.write_to(&mut out, image::ImageFormat::Png)?;
    commit_pair(
        path,
        &json_path,
        &out.into_inner(),
        &serde_json::to_vec_pretty(&meta)?,
        FailPoint::None,
    )?;
    Ok(meta)
}

pub fn export_gif_filtered(
    doc: &Document,
    path: &Path,
    order: Vec<usize>,
    layers: Option<&[usize]>,
    scale: u32,
) -> Result<()> {
    ensure!(!order.is_empty(), "export selects no frames");
    for i in &order {
        ensure!(*i < doc.frames.len(), "export frame {i} out of range");
    }
    ensure!((1..=32).contains(&scale), "scale must be 1..32");
    let mut out = vec![];
    {
        let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
        encoder.set_repeat(image::codecs::gif::Repeat::Infinite)?;
        for src in &order {
            let px = composite_filtered(doc, *src, layers)?;
            let img = scaled_rgba(px, doc.width, doc.height, scale)?;
            encoder.encode_frame(image::Frame::from_parts(
                img,
                0,
                0,
                image::Delay::from_numer_denom_ms(doc.frames[*src].duration_ms, 1),
            ))?;
        }
    }
    atomic_write(path, &out)
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub fn palette_gpl(colors: &[Color]) -> String {
    let mut s =
        String::from("GIMP Palette\nName: Dust\nColumns: 8\n# Alpha omitted by GPL format\n");
    for c in colors {
        s.push_str(&format!(
            "{} {} {}\t#{:02x}{:02x}{:02x}\n",
            c[0], c[1], c[2], c[0], c[1], c[2]
        ));
    }
    s
}
/// Parse a GIMP palette (.gpl) into RGBA colors with full opacity.
/// Lines are `R G B [name]`; the header and `#` comments are skipped.
pub fn parse_gpl(text: &str) -> Result<Vec<Color>> {
    ensure!(
        text.lines().take(8).any(|l| l.contains("GIMP Palette")),
        "not a GIMP palette"
    );
    let mut colors = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("Name:")
            || line.starts_with("Columns:")
            || line == "GIMP Palette"
        {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        ensure!(parts.len() >= 3, "malformed GPL line: {line}");
        let rgb: Result<Vec<u8>> = parts[..3]
            .iter()
            .map(|p| {
                p.parse::<u8>()
                    .map_err(|_| anyhow::anyhow!("bad GPL component in: {line}"))
            })
            .collect();
        let rgb = rgb?;
        colors.push([rgb[0], rgb[1], rgb[2], 255]);
        ensure!(colors.len() <= 4096, "GPL has too many entries");
    }
    ensure!(
        !colors.is_empty() && colors.len() <= 256,
        "GPL must yield 1..256 colors, got {}",
        colors.len()
    );
    Ok(colors)
}
/// Resolve only paths beneath the explicit workspace, including existing symlinks.
///
/// Static escapes (`..`, absolute paths, symlinks that currently resolve
/// outside the root, symlinked subdirectories) are rejected. This is a
/// best-effort check, not OS sandboxing: an adversarial writer that replaces
/// directories or swaps symlinks *between* this check and the subsequent
/// file operation (TOCTOU) can still redirect access. Lock and journal
/// sidecars additionally refuse symlinks outright (see `refuse_symlink`),
/// and renames replace symlinks rather than following them, but a full
/// server sandbox is out of scope.
pub fn workspace_path(root: &Path, path: &str) -> Result<PathBuf> {
    let p = Path::new(path);
    ensure!(
        !p.is_absolute()
            && !p.components().any(|c| matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )),
        "path must be relative to workspace without '..'"
    );
    let target = root.join(p);
    let check = if target.exists() {
        target.canonicalize()?
    } else {
        target
            .parent()
            .unwrap_or(root)
            .canonicalize()?
            .join(target.file_name().unwrap_or_default())
    };
    ensure!(check.starts_with(root), "path escapes workspace");
    Ok(check)
}

/// Real-PID sheet crash-window verification (test-only).
///
/// See module docs in the test below. The between-renames barrier in
/// `commit_pair` is `#[cfg(test)]`-gated, so this test must live here (unit
/// scope): integration-test binaries link the library *without* `cfg(test)`
/// and would never trigger the barrier. The child is this same unittest
/// binary (`std::env::current_exe`) re-invoked with `--exact` on this test
/// name plus `DUST_CRASH_CHILD` set.
#[cfg(test)]
mod real_crash_tests {
    use super::*;
    use crate::engine::{Command, Document};
    use std::time::{Duration, Instant};

    const CHILD_ENV: &str = "DUST_CRASH_CHILD";
    const DIR_ENV: &str = "DUST_CRASH_DIR";
    const BARRIER_ENV: &str = "DUST_TEST_BETWEEN_RENAMES_DIR";
    const CLI_ENV: &str = "DUST_CANONICAL_CLI";
    const TEST_PATH: &str =
        "io::real_crash_tests::real_pid_between_renames_crash_and_canonical_recovery";

    fn pair_doc(name: &str, color: [u8; 4]) -> Document {
        let mut d = Document::new(name.into(), 8, 6).unwrap();
        let mut e = crate::engine::Editor::new(d).unwrap();
        let rev = e.revision;
        e.apply(
            &[Command::Rect {
                frame: 0,
                layer: 0,
                rect: crate::engine::Region {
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

    fn fixture(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "dust-real-crash-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Canonicalize (resolves /var -> /private/var on macOS): the crash
        // journal records absolute pair targets, and the packaged CLI
        // resolves workspace paths canonically. Without this the CLI leg
        // would hit the fail-closed foreign-journal guard instead of
        // recovering.
        d.canonicalize().unwrap()
    }

    struct Guard(Option<std::process::Child>);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    fn child_main() -> ! {
        let mode = std::env::var(CHILD_ENV).unwrap();
        let dir = PathBuf::from(std::env::var(DIR_ENV).unwrap());
        let png = dir.join("s.png");
        match mode.as_str() {
            "between" => {
                let new = pair_doc("new", [200, 20, 20, 255]);
                match export_sheet_inner(&new, &png, 1, 0, FailPoint::None) {
                    Ok(_) => std::process::exit(0),
                    Err(e) => {
                        eprintln!("child between export err: {e}");
                        std::process::exit(1);
                    }
                }
            }
            "recover-old" => {
                let old = pair_doc("old", [10, 10, 10, 255]);
                export_sheet(&old, &png, 1, 0).unwrap();
                std::process::exit(0);
            }
            "commit-new" => {
                let new = pair_doc("new", [200, 20, 20, 255]);
                export_sheet(&new, &png, 1, 0).unwrap();
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown child mode {other}");
                std::process::exit(99);
            }
        }
    }

    fn spawn_child(mode: &str, dir: &Path, extra_barrier: bool) -> std::process::Child {
        let exe = std::env::current_exe().unwrap();
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--exact")
            .arg(TEST_PATH)
            .arg("--nocapture")
            .env(CHILD_ENV, mode)
            .env(DIR_ENV, dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if extra_barrier {
            cmd.env(BARRIER_ENV, dir);
        } else {
            cmd.env_remove(BARRIER_ENV);
        }
        cmd.spawn().expect("spawn child helper")
    }

    fn wait_for(path: &Path, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if path.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        path.exists()
    }

    fn lock_held(dir: &Path) -> bool {
        let lock_path = dir.join("s.sheet.lock");
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
        {
            Ok(f) => fs2::FileExt::try_lock_exclusive(&f).is_err(),
            Err(_) => true,
        }
    }

    fn run_helper(mode: &str, dir: &Path, timeout: Duration) -> (bool, String) {
        let mut child = spawn_child(mode, dir, false);
        let start = Instant::now();
        loop {
            match child.try_wait().expect("try_wait") {
                Some(status) => return (status.success(), format!("exit {status}")),
                None => {
                    if start.elapsed() > timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return (false, "TIMEOUT helper did not exit".into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn run_cli_with_input(
        cli: &str,
        workspace: &Path,
        input: &str,
        timeout: Duration,
    ) -> Option<std::process::Output> {
        use std::io::Write;
        let mut child = std::process::Command::new(cli)
            .arg("--workspace")
            .arg(workspace)
            .arg("run")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn canonical CLI");
        if let Some(stdin) = child.stdin.take() {
            let mut stdin = stdin;
            let _ = stdin.write_all(input.as_bytes());
            drop(stdin);
        }
        let start = Instant::now();
        loop {
            match child.try_wait().expect("try_wait cli") {
                Some(_) => {
                    let mut stdout = Vec::new();
                    let mut stderr = Vec::new();
                    use std::io::Read;
                    if let Some(mut o) = child.stdout.take() {
                        let _ = o.read_to_end(&mut stdout);
                    }
                    if let Some(mut e) = child.stderr.take() {
                        let _ = e.read_to_end(&mut stderr);
                    }
                    let status = child.wait().expect("wait cli");
                    return Some(std::process::Output {
                        status,
                        stdout,
                        stderr,
                    });
                }
                None => {
                    if start.elapsed() > timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn check_pair_consistent(png: &Path, json: &Path) -> (u32, u32, usize) {
        let img = image::ImageReader::open(png)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();
        let (w, h) = img.dimensions();
        let meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(json).unwrap()).unwrap();
        let frames = meta["frames"].as_array().unwrap();
        assert!(!frames.is_empty(), "sheet meta must list frames");
        let size_w = meta["meta"]["size"]["w"].as_u64().unwrap() as u32;
        let size_h = meta["meta"]["size"]["h"].as_u64().unwrap() as u32;
        assert_eq!((size_w, size_h), (w, h), "meta size must match PNG");
        (w, h, frames.len())
    }

    #[test]
    fn real_pid_between_renames_crash_and_canonical_recovery() {
        if std::env::var(CHILD_ENV).is_ok() {
            child_main();
        }

        // ---- Cycle 1 (helper scope): crash -> recover-old -> commit-new ----
        let dir = fixture("cycle1");
        eprintln!("CYCLE1 fixture: {}", dir.display());
        let png = dir.join("s.png");
        let json = dir.join("s.json");
        let journal = dir.join("s.sheet.journal");
        let marker = dir.join("s.phase-png-new");

        let old = pair_doc("old", [10, 10, 10, 255]);
        let new = pair_doc("new", [200, 20, 20, 255]);
        export_sheet(&old, &png, 1, 0).unwrap();
        let old_png = std::fs::read(&png).unwrap();
        let old_json = std::fs::read(&json).unwrap();

        let scratch = fixture("scratch");
        let s_png = scratch.join("s.png");
        export_sheet(&new, &s_png, 1, 0).unwrap();
        let new_png = std::fs::read(&s_png).unwrap();
        let new_json = std::fs::read(scratch.join("s.json")).unwrap();
        assert_ne!(new_png, old_png, "new pair must differ from old");

        // Phase 1 (existing FailPoint, in-process): BeforePngRename keeps old.
        {
            let dir1 = fixture("phase1");
            let p1 = dir1.join("s.png");
            export_sheet(&old, &p1, 1, 0).unwrap();
            let o_png = std::fs::read(&p1).unwrap();
            let o_json = std::fs::read(dir1.join("s.json")).unwrap();
            let err = export_sheet_inner(&new, &p1, 1, 0, FailPoint::BeforePngRename).unwrap_err();
            assert!(err.to_string().contains("old pair untouched"), "{err}");
            assert_eq!(std::fs::read(&p1).unwrap(), o_png);
            assert_eq!(std::fs::read(dir1.join("s.json")).unwrap(), o_json);
            eprintln!("PHASE1 BeforePngRename preserved: {}", dir1.display());
        }

        let mut guard = Guard(Some(spawn_child("between", &dir, true)));
        let child_pid = guard.0.as_ref().unwrap().id();
        eprintln!("CHILD pid={child_pid} spawned");

        assert!(
            wait_for(&marker, Duration::from_secs(10)),
            "phase marker never appeared (fixture {}; marker {})",
            dir.display(),
            marker.display()
        );
        assert_eq!(
            std::fs::read(&png).unwrap(),
            new_png,
            "PNG must already be new while child waits"
        );
        assert_eq!(
            std::fs::read(&json).unwrap(),
            old_json,
            "JSON must still be old while child waits"
        );
        assert!(journal.exists(), "journal must exist while child waits");
        assert!(marker.exists(), "phase marker must exist while child waits");
        assert!(
            lock_held(&dir),
            "pair lock must be held by the live child (kernel lock)"
        );
        match guard.0.as_mut().unwrap().try_wait().unwrap() {
            None => eprintln!("CHILD alive at kill time pid={child_pid}"),
            Some(s) => panic!("child exited before kill: {s}"),
        }

        guard.0.as_mut().unwrap().kill().expect("kill child");
        let status = guard.0.as_mut().unwrap().wait().expect("wait child");
        eprintln!("CHILD rawstatus: {status}");
        assert!(!status.success(), "killed child must not report success");
        drop(guard);

        {
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(dir.join("s.sheet.lock"))
                .unwrap();
            fs2::FileExt::try_lock_exclusive(&f).expect("lock released after kill");
            fs2::FileExt::unlock(&f).unwrap();
        }
        assert_eq!(std::fs::read(&png).unwrap(), new_png);
        assert_eq!(std::fs::read(&json).unwrap(), old_json);
        assert!(journal.exists());

        let (ok, raw) = run_helper("recover-old", &dir, Duration::from_secs(15));
        assert!(ok, "recover-old helper failed: {raw}");
        assert_eq!(std::fs::read(&png).unwrap(), old_png, "old PNG restored");
        assert_eq!(std::fs::read(&json).unwrap(), old_json, "old JSON restored");
        assert!(!journal.exists(), "journal removed after recovery");
        let _ = std::fs::remove_file(&marker);
        eprintln!("RECOVER-OLD ok raw={raw}");

        let (ok, raw) = run_helper("commit-new", &dir, Duration::from_secs(15));
        assert!(ok, "commit-new helper failed: {raw}");
        assert_eq!(std::fs::read(&png).unwrap(), new_png);
        assert_eq!(std::fs::read(&json).unwrap(), new_json);
        let (w, h, n) = check_pair_consistent(&png, &json);
        assert_eq!((w, h), (8, 6));
        assert_eq!(n, 1);
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|f| f.contains("journal") || f.contains("stage") || f.contains("phase"))
            .collect();
        assert!(leftovers.is_empty(), "no leftovers: {leftovers:?}");
        assert!(!journal.exists());
        eprintln!("COMMIT-NEW ok raw={raw} fixture={}", dir.display());

        // ---- Cycle 2 (canonical CLI scope, fresh fixture) ----
        if let Ok(cli) = std::env::var(CLI_ENV) {
            let dir2 = fixture("cycle2cli");
            eprintln!("CYCLE2 fixture: {}", dir2.display());
            let png2 = dir2.join("s.png");
            let json2 = dir2.join("s.json");
            let journal2 = dir2.join("s.sheet.journal");
            let marker2 = dir2.join("s.phase-png-new");
            export_sheet(&old, &png2, 1, 0).unwrap();
            let mut guard2 = Guard(Some(spawn_child("between", &dir2, true)));
            assert!(
                wait_for(&marker2, Duration::from_secs(10)),
                "CLI cycle marker never appeared in {}",
                dir2.display()
            );
            assert!(journal2.exists());
            assert!(lock_held(&dir2));
            guard2.0.as_mut().unwrap().kill().expect("kill cycle2");
            let st = guard2.0.as_mut().unwrap().wait().unwrap();
            eprintln!("CYCLE2 child rawstatus: {st}");
            drop(guard2);
            let line = serde_json::json!({"tool":"export","arguments":{"path":"s.png","format":"sheet","columns":4,"padding":0}})
                .to_string()
                + "\n";
            let out = run_cli_with_input(&cli, &dir2, &line, Duration::from_secs(15));
            match out {
                Some(o) => {
                    eprintln!("CLI rawstatus: {}", o.status);
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    eprintln!("CLI stdout: {}", stdout.lines().next().unwrap_or(""));
                    assert!(
                        o.status.success(),
                        "CLI run failed: {}",
                        String::from_utf8_lossy(&o.stderr)
                    );
                    let v: serde_json::Value =
                        serde_json::from_str(stdout.lines().next().unwrap_or(""))
                            .expect("CLI must emit one JSON reply");
                    assert_eq!(
                        v.get("ok"),
                        Some(&serde_json::Value::Bool(true)),
                        "CLI export must report ok:true, got {v}"
                    );
                }
                None => panic!("CLI timed out in {}", dir2.display()),
            }
            assert!(!journal2.exists(), "CLI must remove journal");
            assert!(png2.exists() && json2.exists());
            let (w2, h2, n2) = check_pair_consistent(&png2, &json2);
            eprintln!("CLI pair consistent {w2}x{h2} frames={n2}");
            let _ = std::fs::remove_file(&marker2);
            eprintln!("CYCLE2 CLI ok fixture={}", dir2.display());
        } else {
            eprintln!(
                "CLI_SKIPPED: set {CLI_ENV} to a packaged `dust` binary for the canonical-CLI leg"
            );
        }
    }
}
