//! Whole-asset compose + atomic bulk patch for agents.
//!
//! Implemented exact semantics (see `docs/AGENT-WORKFLOW.md`):
//!
//! - `asset_compose` creates a complete multilayer multi-frame document in one
//!   call. Requires `expected_revision` + explicit `replace:true`. One undo
//!   step (`revision+1`) or zero on failure. Missing cels are transparent.
//! - `asset_patch` applies ordered ops against the CURRENT transaction
//!   candidate at each op (later ops see earlier clones/renames/tags).
//! - Compact cels: `indexed` base62 rows (`0-9`=0..9, `a-z`=10..35,
//!   `A-Z`=36..61, `.`/`_` = transparent WRITE that clears). `symbol` rows
//!   use a per-cel legend mapping ANY single character to ANY palette index
//!   (0..palette.len()-1); `' '` (space) always means SKIP (preserve).
//!   Indexed rows therefore address only palette 0..61 directly; palettes up
//!   to 256 remain legal and high indexes are reachable via `symbol` legends.
//! - Palette remap operates on real RGBA pixels (engine stores RGBA, palette
//!   is advisory). Index sources resolve via the candidate palette at op time.
//!   Multi-color mappings apply SIMULTANEOUSLY.
//! - `dry_run:true` runs identical resolution/validation and builds the same
//!   candidate but commits nothing (revision/history/path/dirty unchanged).

use crate::engine::{Color, Document, Frame, Layer, MAX_PIXELS, MAX_SIDE, Tag, Transform};
use anyhow::{Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

pub const PATCH_MAX_OPS: usize = 256;
pub const PREVIEW_MAX_COLS: usize = 16;
pub const PREVIEW_MAX_SIDE: u32 = 2048;
pub const PREVIEW_MAX_BYTES: usize = 2 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Base62 + symbol decoding
// ---------------------------------------------------------------------------

pub fn base62_val(c: char) -> Option<usize> {
    if c.is_ascii_digit() {
        Some((c as u8 - b'0') as usize)
    } else if c.is_ascii_lowercase() {
        Some(10 + (c as u8 - b'a') as usize)
    } else if c.is_ascii_uppercase() {
        Some(36 + (c as u8 - b'A') as usize)
    } else {
        None
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SymbolSpec {
    pub rows: Vec<String>,
    /// Single-character keys mapping to palette indexes (any 0..palette.len).
    pub legend: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerSpec {
    pub name: String,
    #[serde(default)]
    pub opacity: Option<u8>,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub locked: Option<bool>,
}

/// Compact cel for compose: exactly one of indexed/symbol/fill/empty/copy_from.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CelCompose {
    #[serde(default)]
    pub indexed: Option<Vec<String>>,
    #[serde(default)]
    pub symbol: Option<SymbolSpec>,
    #[serde(default)]
    pub fill: Option<usize>,
    #[serde(default)]
    pub empty: Option<bool>,
    #[serde(default)]
    pub copy_from: Option<usize>,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameCompose {
    pub duration_ms: u32,
    #[serde(default)]
    pub cels: BTreeMap<String, CelCompose>,
    #[serde(default)]
    pub copy_from: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewOpts {
    #[serde(default)]
    pub contact_sheet: Option<bool>,
    #[serde(default)]
    pub columns: Option<usize>,
    #[serde(default)]
    pub scale: Option<u32>,
    #[serde(default)]
    pub padding: Option<u32>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub range: Option<[usize; 2]>,
    #[serde(default)]
    pub frames: Option<Vec<usize>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComposeArgs {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub palette: Vec<Color>,
    pub layers: Vec<LayerSpec>,
    pub frames: Vec<FrameCompose>,
    #[serde(default)]
    pub tags: Option<Vec<Tag>>,
    pub expected_revision: u64,
    pub replace: bool,
    #[serde(default)]
    pub dry_run: Option<bool>,
    #[serde(default)]
    pub preview: Option<PreviewOpts>,
}

// ---------------------------------------------------------------------------
// Selectors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerName {
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LayerRef {
    Index(usize),
    Named(LayerName),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TagSingleObj {
    pub tag: String,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub position: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum FrameRef {
    Index(usize),
    Tag(TagSingleObj),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TagWhole {
    pub tag: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RangeSel {
    pub range: [usize; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AllSel {
    pub all: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum FrameSet {
    Tag(TagWhole),
    Range(RangeSel),
    All(AllSel),
    Single(FrameRef),
    List(Vec<FrameRef>),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemapEntry {
    #[serde(default)]
    pub from: Option<Color>,
    #[serde(default)]
    pub from_index: Option<usize>,
    #[serde(default)]
    pub to: Option<Color>,
    #[serde(default)]
    pub to_index: Option<usize>,
}

/// Compact cel for patch set_cel (full replace).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompactCel {
    #[serde(default)]
    pub indexed: Option<Vec<String>>,
    #[serde(default)]
    pub symbol: Option<SymbolSpec>,
    #[serde(default)]
    pub fill: Option<usize>,
    #[serde(default)]
    pub empty: Option<bool>,
    #[serde(default)]
    pub copy_from: Option<FrameRef>,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PatchOp {
    SetDurations {
        frames: FrameSet,
        duration_ms: u32,
    },
    CloneFrames {
        from: FrameSet,
        #[serde(default)]
        repeat: Option<u32>,
        #[serde(default)]
        reverse: Option<bool>,
        #[serde(default)]
        durations: Option<Vec<u32>>,
        #[serde(default)]
        tag: Option<String>,
    },
    StampCel {
        frame: FrameRef,
        layer: LayerRef,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        indexed: Option<Vec<String>>,
        #[serde(default)]
        symbol: Option<SymbolSpec>,
    },
    SetCel {
        frame: FrameRef,
        layer: LayerRef,
        cel: CompactCel,
    },
    TransformCel {
        frames: FrameSet,
        layer: LayerRef,
        kind: String,
        #[serde(default)]
        rect: Option<crate::engine::Region>,
    },
    MoveCel {
        from_frame: FrameRef,
        from_layer: LayerRef,
        to_frame: FrameRef,
        to_layer: LayerRef,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        cut: Option<bool>,
    },
    SetLayer {
        layer: LayerRef,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        #[serde(default)]
        opacity: Option<u8>,
    },
    AddLayer {
        name: String,
    },
    SetTags {
        tags: Vec<Tag>,
    },
    SetPalette {
        palette: Vec<Color>,
    },
    Rename {
        name: String,
    },
    Resize {
        width: u32,
        height: u32,
        #[serde(default)]
        scale: Option<bool>,
    },
    Remap {
        mappings: Vec<RemapEntry>,
        #[serde(default)]
        frames: Option<FrameSet>,
        #[serde(default)]
        layers: Option<Vec<LayerRef>>,
    },
    ExtractPalette {
        #[serde(default)]
        frames: Option<FrameSet>,
        #[serde(default)]
        layers: Option<Vec<LayerRef>>,
        #[serde(default)]
        from_composite: Option<bool>,
    },
    ImportGpl {
        path: String,
    },
    Raw {
        commands: Vec<crate::engine::Command>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchArgs {
    pub expected_revision: u64,
    pub ops: Vec<PatchOp>,
    #[serde(default)]
    pub dry_run: Option<bool>,
    #[serde(default)]
    pub preview: Option<PreviewOpts>,
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

pub fn resolve_layer(layers: &[Layer], r: &LayerRef) -> Result<usize> {
    match r {
        LayerRef::Index(i) => {
            if *i < layers.len() {
                Ok(*i)
            } else {
                bail!(
                    "unknown layer index {i}; candidates 0..{}",
                    layers.len().saturating_sub(1)
                )
            }
        }
        LayerRef::Named(n) => {
            let hits: Vec<usize> = layers
                .iter()
                .enumerate()
                .filter(|(_, l)| l.name == n.name)
                .map(|(i, _)| i)
                .collect();
            match hits.len() {
                0 => {
                    let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
                    bail!(
                        "unknown layer \"{}\"; candidates: {}",
                        n.name,
                        names.join(", ")
                    )
                }
                1 => Ok(hits[0]),
                _ => bail!(
                    "ambiguous layer name \"{}\"; matches {:?}; use an index",
                    n.name,
                    hits
                ),
            }
        }
    }
}

fn find_tag(doc: &Document, name: &str) -> Result<(usize, usize)> {
    for t in &doc.tags {
        if t.name == name {
            return Ok((t.from, t.to));
        }
    }
    let names: Vec<&str> = doc.tags.iter().map(|t| t.name.as_str()).collect();
    bail!("unknown tag \"{name}\"; candidates: {}", names.join(", "))
}

pub fn resolve_frame(doc: &Document, r: &FrameRef) -> Result<usize> {
    match r {
        FrameRef::Index(i) => {
            if *i < doc.frames.len() {
                Ok(*i)
            } else {
                bail!(
                    "frame index {i} out of range 0..{}",
                    doc.frames.len().saturating_sub(1)
                )
            }
        }
        FrameRef::Tag(t) => {
            let (from, to) = find_tag(doc, &t.tag)?;
            if let Some(pos) = &t.position {
                if t.offset.is_some() {
                    bail!(
                        "frame tag selector \"{}\": offset and position are mutually exclusive",
                        t.tag
                    );
                }
                match pos.as_str() {
                    "first" => Ok(from),
                    "last" => Ok(to),
                    _ => bail!("frame tag \"{}\": position must be first|last", t.tag),
                }
            } else {
                let off = t.offset.unwrap_or(0);
                if off > to - from {
                    bail!(
                        "frame tag \"{}\" offset {off} out of range 0..{}",
                        t.tag,
                        to - from
                    );
                }
                Ok(from + off)
            }
        }
    }
}

pub fn resolve_frames(doc: &Document, s: &FrameSet) -> Result<Vec<usize>> {
    match s {
        FrameSet::Tag(t) => {
            let (from, to) = find_tag(doc, &t.tag)?;
            Ok((from..=to).collect())
        }
        FrameSet::Range(r) => {
            let [a, b] = r.range;
            ensure!(a <= b, "frame range requires from<=to");
            ensure!(
                b < doc.frames.len(),
                "frame range [{a},{b}] out of range 0..{}",
                doc.frames.len().saturating_sub(1)
            );
            Ok((a..=b).collect())
        }
        FrameSet::All(a) => {
            ensure!(a.all, "frame set all:false selects nothing");
            Ok((0..doc.frames.len()).collect())
        }
        FrameSet::Single(r) => Ok(vec![resolve_frame(doc, r)?]),
        FrameSet::List(v) => {
            ensure!(!v.is_empty(), "frame list must not be empty");
            ensure!(v.len() <= 1024, "frame list exceeds 1024 entries");
            let mut out = Vec::with_capacity(v.len());
            for r in v {
                out.push(resolve_frame(doc, r)?);
            }
            Ok(out)
        }
    }
}

fn resolve_layers(doc: &Document, list: &[LayerRef]) -> Result<Vec<usize>> {
    let mut out = Vec::with_capacity(list.len());
    for r in list {
        out.push(resolve_layer(&doc.layers, r)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Compact writes
// ---------------------------------------------------------------------------

fn check_rows(rows: &[String], palette_len: usize, what: &str) -> Result<usize> {
    ensure!(!rows.is_empty(), "{what} rows must not be empty");
    ensure!(
        rows.len() <= MAX_SIDE as usize,
        "{what} rows exceed canvas bound"
    );
    let mut total = 0usize;
    for (ri, row) in rows.iter().enumerate() {
        let n = row.chars().count();
        ensure!(
            n <= MAX_SIDE as usize,
            "{what} rows[{ri}] exceeds canvas bound"
        );
        total = total.saturating_add(n);
    }
    ensure!(total <= MAX_PIXELS, "{what} exceeds {MAX_PIXELS} pixels");
    let _ = palette_len;
    Ok(total)
}

fn legend_map(
    legend: &BTreeMap<String, usize>,
    palette_len: usize,
) -> Result<HashMap<char, usize>> {
    let mut m = HashMap::new();
    for (k, v) in legend {
        let mut chs = k.chars();
        let (Some(c), None) = (chs.next(), chs.next()) else {
            bail!("symbol legend key {k:?} must be a single character");
        };
        ensure!(
            *v < palette_len,
            "symbol legend {k:?} maps to palette[{v}] out of range"
        );
        if m.insert(c, *v).is_some() {
            bail!("duplicate symbol legend key {k:?}");
        }
    }
    Ok(m)
}

/// Write indexed rows onto `cel` at (x0,y0), clipping like Stamp.
/// `.`/`_` write transparent [0,0,0,0]; other chars are base62 palette indexes.
/// Returns count of non-transparent writes.
#[allow(clippy::too_many_arguments)]
fn write_indexed(
    cel: &mut [Color],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    rows: &[String],
    palette: &[Color],
) -> Result<usize> {
    ensure!(
        x0.unsigned_abs() <= MAX_SIDE * 2 && y0.unsigned_abs() <= MAX_SIDE * 2,
        "cel origin out of range"
    );
    let mut set = 0usize;
    for (dy, row) in rows.iter().enumerate() {
        for (dx, ch) in row.chars().enumerate() {
            let (x, y) = (x0 + dx as i32, y0 + dy as i32);
            if ch == '.' || ch == '_' {
                if x >= 0 && y >= 0 && x < w && y < h {
                    cel[(y * w + x) as usize] = [0; 4];
                }
                continue;
            }
            let Some(idx) = base62_val(ch) else {
                bail!(
                    "invalid indexed char {ch:?} at row {dy} col {dx}; expected 0-9a-zA-Z or ./_"
                );
            };
            ensure!(
                idx < palette.len(),
                "indexed char {ch:?} at row {dy} col {dx} maps to palette[{idx}] with only {} colors",
                palette.len()
            );
            if x >= 0 && y >= 0 && x < w && y < h {
                let c = palette[idx];
                cel[(y * w + x) as usize] = c;
                if c != [0; 4] {
                    set += 1;
                }
            }
        }
    }
    Ok(set)
}

/// Write symbol rows onto `cel` at (x0,y0). `' '` skips (preserves).
#[allow(clippy::too_many_arguments)]
fn write_symbol(
    cel: &mut [Color],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    rows: &[String],
    legend: &HashMap<char, usize>,
    palette: &[Color],
) -> Result<usize> {
    ensure!(
        x0.unsigned_abs() <= MAX_SIDE * 2 && y0.unsigned_abs() <= MAX_SIDE * 2,
        "cel origin out of range"
    );
    let mut set = 0usize;
    for (dy, row) in rows.iter().enumerate() {
        for (dx, ch) in row.chars().enumerate() {
            if ch == ' ' {
                continue;
            }
            let Some(idx) = legend.get(&ch) else {
                bail!("unmapped symbol {ch:?} at row {dy} col {dx}");
            };
            let (x, y) = (x0 + dx as i32, y0 + dy as i32);
            if x >= 0 && y >= 0 && x < w && y < h {
                let c = palette[*idx];
                cel[(y * w + x) as usize] = c;
                if c != [0; 4] {
                    set += 1;
                }
            }
        }
    }
    Ok(set)
}

fn validate_cel_compose(c: &CelCompose) -> Result<()> {
    let mut kinds = 0;
    if c.indexed.is_some() {
        kinds += 1;
    }
    if c.symbol.is_some() {
        kinds += 1;
    }
    if c.fill.is_some() {
        kinds += 1;
    }
    if c.empty.unwrap_or(false) {
        kinds += 1;
    }
    if c.copy_from.is_some() {
        kinds += 1;
    }
    ensure!(
        kinds == 1,
        "cel must set exactly one of indexed/symbol/fill/empty/copy_from"
    );
    if let Some(true) = c.empty {
    } else if c.empty.is_some() {
        bail!("cel empty must be true when present");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Compose
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct ComposeOutcome {
    pub doc: Document,
    pub cels_written: usize,
    pub pixels_set: usize,
}

pub fn build_compose(args: &ComposeArgs) -> Result<ComposeOutcome> {
    ensure!(
        args.replace,
        "asset_compose requires replace:true to replace the current document"
    );
    ensure!(
        !args.name.is_empty() && args.name.len() <= 256,
        "name must have 1..256 bytes"
    );
    ensure!(
        args.width > 0 && args.height > 0 && args.width <= MAX_SIDE && args.height <= MAX_SIDE,
        "canvas sides must be 1..={MAX_SIDE}"
    );
    ensure!(
        !args.palette.is_empty() && args.palette.len() <= 256,
        "palette requires 1..256 colors"
    );
    ensure!(
        !args.layers.is_empty() && args.layers.len() <= 128,
        "layers require 1..128 entries"
    );
    ensure!(
        !args.frames.is_empty() && args.frames.len() <= 1024,
        "frames require 1..1024 entries"
    );
    let tags = args.tags.clone().unwrap_or_default();
    // Unique layer names.
    {
        let mut seen = std::collections::HashSet::new();
        for l in &args.layers {
            ensure!(
                !l.name.is_empty() && l.name.len() <= 256,
                "invalid layer name"
            );
            ensure!(seen.insert(&l.name), "duplicate layer name {:?}", l.name);
        }
    }
    // Dimension / allocation preflight before allocating cels.
    {
        let (w, h, nl, nf) = (
            args.width as u64,
            args.height as u64,
            args.layers.len() as u64,
            args.frames.len() as u64,
        );
        ensure!(
            w * h * nl * nf <= MAX_PIXELS as u64,
            "document exceeds {MAX_PIXELS} cel pixels"
        );
    }
    // Indexed/symbol payload preflight.
    {
        let mut total_chars = 0usize;
        for (fi, f) in args.frames.iter().enumerate() {
            ensure!(
                (10..=60_000).contains(&f.duration_ms),
                "frames[{fi}].duration_ms must be 10..60000"
            );
            if let Some(cf) = f.copy_from {
                ensure!(
                    cf < fi,
                    "frames[{fi}].copy_from must reference an earlier frame"
                );
            }
            for (lname, cel) in &f.cels {
                validate_cel_compose(cel)
                    .map_err(|e| anyhow::anyhow!("frames[{fi}].cels[{lname}]: {e}"))?;
                if let Some(rows) = &cel.indexed {
                    total_chars = total_chars
                        .saturating_add(rows.iter().map(|r| r.chars().count()).sum::<usize>());
                }
                if let Some(s) = &cel.symbol {
                    total_chars = total_chars
                        .saturating_add(s.rows.iter().map(|r| r.chars().count()).sum::<usize>());
                }
                if let Some(idx) = cel.fill {
                    ensure!(
                        idx < args.palette.len(),
                        "frames[{fi}].cels[{lname}].fill palette[{idx}] out of range"
                    );
                }
                if let Some(cf) = cel.copy_from {
                    ensure!(
                        cf < fi,
                        "frames[{fi}].cels[{lname}].copy_from must reference an earlier frame"
                    );
                }
            }
        }
        ensure!(
            total_chars <= MAX_PIXELS,
            "compact cels exceed {MAX_PIXELS} pixels"
        );
    }
    // Layers.
    let layers: Vec<Layer> = args
        .layers
        .iter()
        .map(|l| Layer {
            name: l.name.clone(),
            visible: l.visible.unwrap_or(true),
            locked: l.locked.unwrap_or(false),
            opacity: l.opacity.unwrap_or(255),
        })
        .collect();
    let name_to_layer: HashMap<&str, usize> = layers
        .iter()
        .enumerate()
        .map(|(i, l)| (l.name.as_str(), i))
        .collect();
    let (w, h) = (args.width, args.height);
    let blank: Arc<Vec<Color>> = Arc::new(vec![[0; 4]; (w * h) as usize]);
    let mut frames: Vec<Frame> = Vec::with_capacity(args.frames.len());
    let mut cels_written = 0usize;
    let mut pixels_set = 0usize;
    for (fi, f) in args.frames.iter().enumerate() {
        let mut cels: Vec<Arc<Vec<Color>>> = if let Some(cf) = f.copy_from {
            frames
                .get(cf)
                .ok_or_else(|| anyhow::anyhow!("frames[{fi}].copy_from frame {cf} out of range"))?
                .cels
                .clone()
        } else {
            (0..layers.len()).map(|_| blank.clone()).collect()
        };
        for (lname, cel) in &f.cels {
            let Some(li) = name_to_layer.get(lname.as_str()).copied() else {
                let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
                bail!(
                    "frames[{fi}].cels: unknown layer {lname:?}; candidates: {}",
                    names.join(", ")
                );
            };
            if let Some(cf) = cel.copy_from {
                let src = frames
                    .get(cf)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "frames[{fi}].cels[{lname}].copy_from frame {cf} out of range"
                        )
                    })?
                    .cels[li]
                    .clone();
                cels[li] = src;
                cels_written += 1;
                continue;
            }
            if cel.empty.unwrap_or(false) {
                cels[li] = blank.clone();
                cels_written += 1;
                continue;
            }
            if let Some(idx) = cel.fill {
                let mut v = vec![[0; 4]; (w * h) as usize];
                let c = args.palette[idx];
                for p in v.iter_mut() {
                    *p = c;
                }
                if c != [0; 4] {
                    pixels_set += v.len();
                }
                cels[li] = Arc::new(v);
                cels_written += 1;
                continue;
            }
            // Indexed / symbol write onto a fresh-or-cloned base:
            // compose starts transparent unless frame copy_from cloned; cel writes
            // apply sparsely at the given offset (missing rows preserve base).
            let x0 = cel.x.unwrap_or(0);
            let y0 = cel.y.unwrap_or(0);
            let base: Vec<Color> = cels[li].as_ref().clone();
            let mut work = base;
            if let Some(rows) = &cel.indexed {
                check_rows(
                    rows,
                    args.palette.len(),
                    &format!("frames[{fi}].cels[{lname}].indexed"),
                )
                .map_err(|e| anyhow::anyhow!("{e}"))?;
                pixels_set +=
                    write_indexed(&mut work, w as i32, h as i32, x0, y0, rows, &args.palette)
                        .map_err(|e| anyhow::anyhow!("frames[{fi}].cels[{lname}].indexed: {e}"))?;
                cels[li] = Arc::new(work);
                cels_written += 1;
            } else if let Some(s) = &cel.symbol {
                check_rows(
                    &s.rows,
                    args.palette.len(),
                    &format!("frames[{fi}].cels[{lname}].symbol"),
                )
                .map_err(|e| anyhow::anyhow!("{e}"))?;
                let legend = legend_map(&s.legend, args.palette.len()).map_err(|e| {
                    anyhow::anyhow!("frames[{fi}].cels[{lname}].symbol legend: {e}")
                })?;
                pixels_set += write_symbol(
                    &mut work,
                    w as i32,
                    h as i32,
                    x0,
                    y0,
                    &s.rows,
                    &legend,
                    &args.palette,
                )
                .map_err(|e| anyhow::anyhow!("frames[{fi}].cels[{lname}].symbol: {e}"))?;
                cels[li] = Arc::new(work);
                cels_written += 1;
            }
        }
        frames.push(Frame {
            duration_ms: f.duration_ms,
            cels,
        });
    }
    let doc = Document {
        format: 1,
        name: args.name.clone(),
        width: w,
        height: h,
        layers,
        frames,
        palette: args.palette.clone(),
        tags: tags.clone(),
    };
    doc.validate()?;
    Ok(ComposeOutcome {
        doc,
        cels_written,
        pixels_set,
    })
}

// ---------------------------------------------------------------------------
// Patch
// ---------------------------------------------------------------------------

fn op_name(op: &PatchOp) -> &'static str {
    match op {
        PatchOp::SetDurations { .. } => "set_durations",
        PatchOp::CloneFrames { .. } => "clone_frames",
        PatchOp::StampCel { .. } => "stamp_cel",
        PatchOp::SetCel { .. } => "set_cel",
        PatchOp::TransformCel { .. } => "transform_cel",
        PatchOp::MoveCel { .. } => "move_cel",
        PatchOp::SetLayer { .. } => "set_layer",
        PatchOp::AddLayer { .. } => "add_layer",
        PatchOp::SetTags { .. } => "set_tags",
        PatchOp::SetPalette { .. } => "set_palette",
        PatchOp::Rename { .. } => "rename",
        PatchOp::Resize { .. } => "resize",
        PatchOp::Remap { .. } => "remap",
        PatchOp::ExtractPalette { .. } => "extract_palette",
        PatchOp::ImportGpl { .. } => "import_gpl",
        PatchOp::Raw { .. } => "raw",
    }
}

fn kind_to_transform(kind: &str) -> Result<Transform> {
    match kind {
        "flip_x" => Ok(Transform::FlipX),
        "flip_y" => Ok(Transform::FlipY),
        "rotate90" => Ok(Transform::Rotate90),
        _ => bail!("unknown transform kind {kind:?}; expected flip_x|flip_y|rotate90"),
    }
}

#[derive(Debug)]
pub struct PatchOutcome {
    pub cels_written: usize,
    pub pixels_set: usize,
    pub durations_changed: usize,
    pub frames_added: usize,
    pub layers_added: Vec<String>,
    pub tags_set: Vec<String>,
}

/// Apply patch ops to `doc` in order, resolving against the CURRENT candidate
/// at each op. All-or-nothing is enforced by the caller (clone first).
pub fn apply_ops_to_doc(
    doc: &mut Document,
    ops: &[PatchOp],
    root: &std::path::Path,
) -> Result<PatchOutcome> {
    ensure!(
        !ops.is_empty() && ops.len() <= PATCH_MAX_OPS,
        "patch requires 1..{PATCH_MAX_OPS} ops"
    );
    let mut cels_written = 0usize;
    let mut pixels_set = 0usize;
    let mut durations_changed = 0usize;
    let mut frames_added = 0usize;
    let mut layers_added: Vec<String> = vec![];
    for (i, op) in ops.iter().enumerate() {
        let r: Result<()> = (|| {
            match op {
                PatchOp::SetDurations {
                    frames,
                    duration_ms,
                } => {
                    ensure!(
                        (10..=60_000).contains(duration_ms),
                        "duration must be 10..60000 ms"
                    );
                    let idx = resolve_frames(doc, frames)?;
                    for f in idx {
                        doc.frames[f].duration_ms = *duration_ms;
                        durations_changed += 1;
                    }
                    Ok(())
                }
                PatchOp::CloneFrames {
                    from,
                    repeat,
                    reverse,
                    durations,
                    tag,
                } => {
                    let mut order = resolve_frames(doc, from)?;
                    if reverse.unwrap_or(false) {
                        order.reverse();
                    }
                    let rep = repeat.unwrap_or(1);
                    ensure!((1..=1024).contains(&rep), "repeat must be 1..1024");
                    // Length-first admission: admit the count with checked
                    // arithmetic BEFORE building the index Vec (order<=1024,
                    // rep<=1024 could otherwise stage ~1M entries/~8MiB first).
                    let rep_u64 = rep as u64;
                    let order_len_u64 = order.len() as u64;
                    let cloned_u64 = order_len_u64
                        .checked_mul(rep_u64)
                        .ok_or_else(|| anyhow::anyhow!("clone count overflow"))?;
                    ensure!(cloned_u64 >= 1, "clone source selects no frames");
                    ensure!(cloned_u64 <= 1024, "clone would exceed 1024 frames");
                    ensure!(
                        doc.frames.len() as u64 + cloned_u64 <= 1024,
                        "clone would exceed 1024 frames"
                    );
                    let cloned_len = cloned_u64 as usize;
                    let mut full: Vec<usize> = Vec::with_capacity(cloned_len);
                    for _ in 0..rep {
                        full.extend_from_slice(&order);
                    }
                    debug_assert_eq!(full.len(), cloned_len);
                    ensure!(!full.is_empty(), "clone source selects no frames");
                    // Pixel preflight before Arc cloning loop.
                    {
                        let px = doc.width as u64
                            * doc.height as u64
                            * doc.layers.len() as u64
                            * full.len() as u64;
                        ensure!(
                            doc.width as u64
                                * doc.height as u64
                                * doc.layers.len() as u64
                                * (doc.frames.len() + full.len()) as u64
                                <= MAX_PIXELS as u64,
                            "clone would exceed {MAX_PIXELS} cel pixels"
                        );
                        let _ = px;
                    }
                    if let Some(durs) = durations {
                        ensure!(
                            durs.len() == full.len(),
                            "durations length {} must match cloned count {}",
                            durs.len(),
                            full.len()
                        );
                        for d in durs {
                            ensure!((10..=60_000).contains(d), "duration must be 10..60000 ms");
                        }
                    }
                    if let Some(t) = tag {
                        ensure!(!t.is_empty() && t.len() <= 256, "invalid tag name");
                        ensure!(
                            !doc.tags.iter().any(|x| x.name == *t),
                            "duplicate tag name {t:?}"
                        );
                    }
                    let start = doc.frames.len();
                    for (k, src) in full.iter().enumerate() {
                        let d = if let Some(durs) = durations {
                            durs[k]
                        } else {
                            doc.frames[*src].duration_ms
                        };
                        let cels = doc.frames[*src].cels.clone();
                        doc.frames.push(Frame {
                            duration_ms: d,
                            cels,
                        });
                    }
                    if let Some(t) = tag {
                        doc.tags.push(Tag {
                            name: t.clone(),
                            from: start,
                            to: doc.frames.len() - 1,
                        });
                    }
                    frames_added += full.len();
                    Ok(())
                }
                PatchOp::StampCel {
                    frame,
                    layer,
                    x,
                    y,
                    indexed,
                    symbol,
                } => {
                    let fi = resolve_frame(doc, frame)?;
                    let li = resolve_layer(&doc.layers, layer)?;
                    ensure!(doc.layers[li].visible || true, "unreachable");
                    let has_idx = indexed.is_some();
                    let has_sym = symbol.is_some();
                    ensure!(
                        has_idx ^ has_sym,
                        "stamp_cel requires exactly one of indexed/symbol"
                    );
                    let (w, h) = (doc.width as i32, doc.height as i32);
                    let x0 = x.unwrap_or(0);
                    let y0 = y.unwrap_or(0);
                    // Locked enforcement mirrors engine cel_mut.
                    ensure!(!doc.layers[li].locked, "layer is locked");
                    let cel = Arc::make_mut(&mut doc.frames[fi].cels[li]);
                    if let Some(rows) = indexed {
                        check_rows(rows, doc.palette.len(), "stamp_cel.indexed")?;
                        pixels_set += write_indexed(cel, w, h, x0, y0, rows, &doc.palette.clone())?;
                    } else if let Some(s) = symbol {
                        check_rows(&s.rows, doc.palette.len(), "stamp_cel.symbol")?;
                        let legend = legend_map(&s.legend, doc.palette.len())?;
                        pixels_set += write_symbol(
                            cel,
                            w,
                            h,
                            x0,
                            y0,
                            &s.rows,
                            &legend,
                            &doc.palette.clone(),
                        )?;
                    }
                    cels_written += 1;
                    Ok(())
                }
                PatchOp::SetCel { frame, layer, cel } => {
                    let fi = resolve_frame(doc, frame)?;
                    let li = resolve_layer(&doc.layers, layer)?;
                    ensure!(!doc.layers[li].locked, "layer is locked");
                    // Full replace: transparent base, then apply compact.
                    let (w, h) = (doc.width, doc.height);
                    if let Some(src) = &cel.copy_from {
                        let si = resolve_frame(doc, src)?;
                        let cloned = doc.frames[si].cels[li].clone();
                        doc.frames[fi].cels[li] = cloned;
                        cels_written += 1;
                        return Ok(());
                    }
                    if cel.empty.unwrap_or(false) {
                        ensure!(
                            cel.indexed.is_none() && cel.symbol.is_none() && cel.fill.is_none(),
                            "set_cel empty must not combine with indexed/symbol/fill"
                        );
                        doc.frames[fi].cels[li] = Arc::new(vec![[0; 4]; (w * h) as usize]);
                        cels_written += 1;
                        return Ok(());
                    }
                    if let Some(idx) = cel.fill {
                        ensure!(
                            cel.indexed.is_none() && cel.symbol.is_none(),
                            "set_cel fill must not combine with indexed/symbol"
                        );
                        ensure!(
                            idx < doc.palette.len(),
                            "set_cel fill palette[{idx}] out of range"
                        );
                        let c = doc.palette[idx];
                        let mut v = vec![[0; 4]; (w * h) as usize];
                        for p in v.iter_mut() {
                            *p = c;
                        }
                        if c != [0; 4] {
                            pixels_set += v.len();
                        }
                        doc.frames[fi].cels[li] = Arc::new(v);
                        cels_written += 1;
                        return Ok(());
                    }
                    let has_idx = cel.indexed.is_some();
                    let has_sym = cel.symbol.is_some();
                    ensure!(
                        has_idx ^ has_sym,
                        "set_cel requires exactly one of indexed/symbol/fill/empty/copy_from"
                    );
                    let mut work = vec![[0; 4]; (w * h) as usize];
                    let x0 = cel.x.unwrap_or(0);
                    let y0 = cel.y.unwrap_or(0);
                    if let Some(rows) = &cel.indexed {
                        check_rows(rows, doc.palette.len(), "set_cel.indexed")?;
                        pixels_set += write_indexed(
                            &mut work,
                            w as i32,
                            h as i32,
                            x0,
                            y0,
                            rows,
                            &doc.palette.clone(),
                        )?;
                    } else if let Some(s) = &cel.symbol {
                        check_rows(&s.rows, doc.palette.len(), "set_cel.symbol")?;
                        let legend = legend_map(&s.legend, doc.palette.len())?;
                        pixels_set += write_symbol(
                            &mut work,
                            w as i32,
                            h as i32,
                            x0,
                            y0,
                            &s.rows,
                            &legend,
                            &doc.palette.clone(),
                        )?;
                    }
                    doc.frames[fi].cels[li] = Arc::new(work);
                    cels_written += 1;
                    Ok(())
                }
                PatchOp::TransformCel {
                    frames,
                    layer,
                    kind,
                    rect,
                } => {
                    let fis = resolve_frames(doc, frames)?;
                    let li = resolve_layer(&doc.layers, layer)?;
                    let t = kind_to_transform(kind)?;
                    let (w, h) = (doc.width as i32, doc.height as i32);
                    for fi in fis {
                        let r = rect.unwrap_or(crate::engine::Region {
                            x: 0,
                            y: 0,
                            width: doc.width,
                            height: doc.height,
                        });
                        // Mirror engine validation.
                        ensure!(r.width > 0 && r.height > 0, "invalid region size");
                        ensure!(
                            r.x >= 0
                                && r.y >= 0
                                && r.x as u64 + r.width as u64 <= w as u64
                                && r.y as u64 + r.height as u64 <= h as u64,
                            "transform region outside canvas"
                        );
                        if matches!(t, Transform::Rotate90) {
                            ensure!(r.width == r.height, "rotation requires a square region");
                        }
                        ensure!(!doc.layers[li].locked, "layer is locked");
                        let cel = Arc::make_mut(&mut doc.frames[fi].cels[li]);
                        let src = cel.clone();
                        let (rw, rh) = (r.width as i32, r.height as i32);
                        for y in 0..rh {
                            for x in 0..rw {
                                let (sx, sy) = match t {
                                    Transform::FlipX => (rw - 1 - x, y),
                                    Transform::FlipY => (x, rh - 1 - y),
                                    Transform::Rotate90 => (y, rw - 1 - x),
                                };
                                let v = src[((r.y + sy) * w + r.x + sx) as usize];
                                cel[((r.y + y) * w + r.x + x) as usize] = v;
                            }
                        }
                        cels_written += 1;
                    }
                    Ok(())
                }
                PatchOp::MoveCel {
                    from_frame,
                    from_layer,
                    to_frame,
                    to_layer,
                    x,
                    y,
                    cut,
                } => {
                    let sfi = resolve_frame(doc, from_frame)?;
                    let sli = resolve_layer(&doc.layers, from_layer)?;
                    let dfi = resolve_frame(doc, to_frame)?;
                    let dli = resolve_layer(&doc.layers, to_layer)?;
                    ensure!(!doc.layers[dli].locked, "layer is locked");
                    if cut.unwrap_or(false) {
                        ensure!(!doc.layers[sli].locked, "layer is locked");
                    }
                    let (w, h) = (doc.width as i32, doc.height as i32);
                    let (x0, y0) = (x.unwrap_or(0), y.unwrap_or(0));
                    ensure!(
                        x0.unsigned_abs() <= MAX_SIDE * 2 && y0.unsigned_abs() <= MAX_SIDE * 2,
                        "destination out of range"
                    );
                    let src = doc.frames[sfi].cels[sli].as_ref().clone();
                    {
                        let cel = Arc::make_mut(&mut doc.frames[dfi].cels[dli]);
                        for yy in 0..h {
                            for xx in 0..w {
                                let (sx, sy) = (xx - x0, yy - y0);
                                if sx >= 0 && sy >= 0 && sx < w && sy < h {
                                    cel[(yy * w + xx) as usize] = src[(sy * w + sx) as usize];
                                }
                            }
                        }
                    }
                    if cut.unwrap_or(false) {
                        let cel = Arc::make_mut(&mut doc.frames[sfi].cels[sli]);
                        for p in cel.iter_mut() {
                            *p = [0; 4];
                        }
                    }
                    cels_written += 1;
                    Ok(())
                }
                PatchOp::SetLayer {
                    layer,
                    name,
                    visible,
                    locked,
                    opacity,
                } => {
                    let li = resolve_layer(&doc.layers, layer)?;
                    if let Some(n) = name {
                        ensure!(!n.is_empty() && n.len() <= 256, "invalid layer name");
                        doc.layers[li].name = n.clone();
                    }
                    if let Some(v) = visible {
                        doc.layers[li].visible = *v;
                    }
                    if let Some(v) = locked {
                        doc.layers[li].locked = *v;
                    }
                    if let Some(v) = opacity {
                        doc.layers[li].opacity = *v;
                    }
                    Ok(())
                }
                PatchOp::AddLayer { name } => {
                    ensure!(!name.is_empty() && name.len() <= 256, "invalid layer name");
                    let (w, h) = (doc.width, doc.height);
                    ensure!(doc.layers.len() < 128, "layer/frame limit exceeded");
                    ensure!(
                        (w as u64)
                            * (h as u64)
                            * (doc.layers.len() as u64 + 1)
                            * (doc.frames.len() as u64)
                            <= MAX_PIXELS as u64,
                        "document exceeds {MAX_PIXELS} cel pixels"
                    );
                    doc.layers.push(Layer {
                        name: name.clone(),
                        visible: true,
                        locked: false,
                        opacity: 255,
                    });
                    for f in &mut doc.frames {
                        f.cels.push(Arc::new(vec![[0; 4]; (w * h) as usize]));
                    }
                    layers_added.push(name.clone());
                    Ok(())
                }
                PatchOp::SetTags { tags } => {
                    doc.tags = tags.clone();
                    Ok(())
                }
                PatchOp::SetPalette { palette } => {
                    doc.palette = palette.clone();
                    Ok(())
                }
                PatchOp::Rename { name } => {
                    doc.name = name.clone();
                    Ok(())
                }
                PatchOp::Resize {
                    width,
                    height,
                    scale,
                } => {
                    ensure!(
                        doc.layers.iter().all(|l| !l.locked),
                        "unlock all layers before resizing"
                    );
                    let (ow, oh) = (doc.width, doc.height);
                    ensure!(
                        *width > 0 && *height > 0 && *width <= MAX_SIDE && *height <= MAX_SIDE,
                        "canvas sides must be 1..={MAX_SIDE}"
                    );
                    ensure!(
                        (*width as u64)
                            * (*height as u64)
                            * (doc.layers.len() as u64)
                            * (doc.frames.len() as u64)
                            <= MAX_PIXELS as u64,
                        "document exceeds {MAX_PIXELS} cel pixels"
                    );
                    let sc = scale.unwrap_or(false);
                    for f in &mut doc.frames {
                        for cel in &mut f.cels {
                            let mut dst = vec![[0; 4]; (*width * *height) as usize];
                            for y in 0..*height {
                                for x in 0..*width {
                                    let (sx, sy) = if sc {
                                        (x * ow / *width, y * oh / *height)
                                    } else {
                                        (x, y)
                                    };
                                    if sx < ow && sy < oh {
                                        dst[(y * *width + x) as usize] =
                                            cel[(sy * ow + sx) as usize];
                                    }
                                }
                            }
                            *cel = Arc::new(dst);
                        }
                    }
                    doc.width = *width;
                    doc.height = *height;
                    Ok(())
                }
                PatchOp::Remap {
                    mappings,
                    frames,
                    layers,
                } => {
                    ensure!(!mappings.is_empty(), "remap requires at least one mapping");
                    ensure!(mappings.len() <= 256, "remap exceeds 256 mappings");
                    // Resolve palette indexes via CURRENT candidate.
                    let mut map: HashMap<Color, Color> = HashMap::new();
                    for m in mappings {
                        let src = if let Some(c) = m.from {
                            c
                        } else if let Some(idx) = m.from_index {
                            ensure!(
                                idx < doc.palette.len(),
                                "remap from_index {idx} out of range"
                            );
                            doc.palette[idx]
                        } else {
                            bail!("remap mapping requires from or from_index");
                        };
                        let dst = if let Some(c) = m.to {
                            c
                        } else if let Some(idx) = m.to_index {
                            ensure!(idx < doc.palette.len(), "remap to_index {idx} out of range");
                            doc.palette[idx]
                        } else {
                            bail!("remap mapping requires to or to_index");
                        };
                        if let Some(prev) = map.get(&src) {
                            ensure!(
                                *prev == dst,
                                "remap has contradictory destinations for source {src:?}"
                            );
                        } else {
                            map.insert(src, dst);
                        }
                    }
                    let scoped = frames.is_some() || layers.is_some();
                    let fis: Vec<usize> = if let Some(fs) = frames {
                        resolve_frames(doc, fs)?
                    } else {
                        (0..doc.frames.len()).collect()
                    };
                    let lis: Vec<usize> = if let Some(ls) = layers {
                        resolve_layers(doc, ls)?
                    } else {
                        (0..doc.layers.len()).collect()
                    };
                    for li in &lis {
                        ensure!(!doc.layers[*li].locked, "layer is locked");
                    }
                    // SIMULTANEOUS: read all targets first via map lookup per pixel.
                    for fi in &fis {
                        for li in &lis {
                            let cel = Arc::make_mut(&mut doc.frames[*fi].cels[*li]);
                            for p in cel.iter_mut() {
                                if let Some(dst) = map.get(p) {
                                    *p = *dst;
                                }
                            }
                        }
                    }
                    if !scoped {
                        for p in doc.palette.iter_mut() {
                            if let Some(dst) = map.get(p) {
                                *p = *dst;
                            }
                        }
                    }
                    Ok(())
                }
                PatchOp::ExtractPalette {
                    frames,
                    layers,
                    from_composite,
                } => {
                    let fis: Vec<usize> = if let Some(fs) = frames {
                        resolve_frames(doc, fs)?
                    } else {
                        (0..doc.frames.len()).collect()
                    };
                    let mut colors: Vec<Color> = vec![];
                    let mut seen = std::collections::HashSet::new();
                    let push = |c: Color,
                                colors: &mut Vec<Color>,
                                seen: &mut std::collections::HashSet<Color>|
                     -> Result<()> {
                        if seen.insert(c) {
                            ensure!(
                                colors.len() < 256,
                                "extract_palette found more than 256 colors; refusing to quantize"
                            );
                            colors.push(c);
                        }
                        Ok(())
                    };
                    if from_composite.unwrap_or(false) {
                        for fi in &fis {
                            let comp = doc.composite(*fi)?;
                            for c in comp {
                                push(c, &mut colors, &mut seen)?;
                            }
                        }
                    } else {
                        let lis: Vec<usize> = if let Some(ls) = layers {
                            resolve_layers(doc, ls)?
                        } else {
                            (0..doc.layers.len()).collect()
                        };
                        for fi in &fis {
                            for li in &lis {
                                for c in doc.frames[*fi].cels[*li].iter() {
                                    push(*c, &mut colors, &mut seen)?;
                                }
                            }
                        }
                    }
                    ensure!(!colors.is_empty(), "extract_palette found no pixels");
                    ensure!(colors.len() <= 256, "extract_palette exceeds 256 colors");
                    doc.palette = colors;
                    Ok(())
                }
                PatchOp::ImportGpl { path } => {
                    let p = crate::io::workspace_path(root, path)?;
                    let text = std::fs::read_to_string(&p)?;
                    let colors = crate::io::parse_gpl(&text)?;
                    doc.palette = colors;
                    Ok(())
                }
                PatchOp::Raw { commands } => {
                    ensure!(
                        !commands.is_empty() && commands.len() <= 4096,
                        "batch requires 1..4096 commands"
                    );
                    for (j, c) in commands.iter().enumerate() {
                        crate::engine::apply_one(doc, c)
                            .map_err(|e| anyhow::anyhow!("raw command {j}: {e}"))?;
                    }
                    Ok(())
                }
            }
        })();
        if let Err(e) = r {
            bail!("op {i} ({}): {e}", op_name(op));
        }
    }
    // Late whole-asset validation (same guarantee as edit: atomic).
    doc.validate()?;
    Ok(PatchOutcome {
        cels_written,
        pixels_set,
        durations_changed,
        frames_added,
        layers_added,
        tags_set: vec![],
    })
}

// ---------------------------------------------------------------------------
// Preview validation + contact sheet selection
// ---------------------------------------------------------------------------

pub fn validate_preview(opts: &PreviewOpts) -> Result<()> {
    if let Some(c) = opts.columns {
        ensure!(
            (1..=PREVIEW_MAX_COLS).contains(&c),
            "preview columns must be 1..={PREVIEW_MAX_COLS}"
        );
    }
    if let Some(s) = opts.scale {
        ensure!((1..=8).contains(&s), "preview scale must be 1..8");
    }
    if let Some(p) = opts.padding {
        ensure!(p <= 64, "preview padding must be 0..64");
    }
    if opts.tag.is_some() && (opts.range.is_some() || opts.frames.is_some()) {
        bail!("preview selects at most one of tag/range/frames");
    }
    if opts.range.is_some() && opts.frames.is_some() {
        bail!("preview selects at most one of tag/range/frames");
    }
    Ok(())
}

pub fn preview_frames(doc: &Document, opts: &PreviewOpts) -> Result<Vec<usize>> {
    if let Some(t) = &opts.tag {
        let (_, _) = find_tag(doc, t)?;
        let (from, to) = find_tag(doc, t)?;
        return Ok((from..=to).collect());
    }
    if let Some([a, b]) = opts.range {
        ensure!(a <= b, "preview range requires from<=to");
        ensure!(
            b < doc.frames.len(),
            "preview range [{a},{b}] out of range 0..{}",
            doc.frames.len().saturating_sub(1)
        );
        return Ok((a..=b).collect());
    }
    if let Some(list) = &opts.frames {
        ensure!(!list.is_empty(), "preview frames must not be empty");
        ensure!(list.len() <= 1024, "preview frames exceed 1024 entries");
        for i in list {
            ensure!(*i < doc.frames.len(), "preview frame {i} out of range");
        }
        return Ok(list.clone());
    }
    Ok((0..doc.frames.len()).collect())
}

pub struct PreviewRender {
    pub png: Option<Vec<u8>>,
    pub omitted: Option<String>,
    pub columns: usize,
    pub scale: u32,
    pub frames: Vec<usize>,
    pub width: u32,
    pub height: u32,
}

/// Render contact-sheet scratch BEFORE commit. Overbudget omits with reason;
/// malformed selectors are errors (caller validates before commit).
pub fn render_preview(doc: &Document, opts: &PreviewOpts) -> Result<PreviewRender> {
    validate_preview(opts)?;
    let frames = preview_frames(doc, opts)?;
    ensure!(!frames.is_empty(), "preview selects no frames");
    ensure!(frames.len() <= 1024, "preview selects too many frames");
    let columns = opts
        .columns
        .unwrap_or_else(|| frames.len().clamp(1, PREVIEW_MAX_COLS));
    ensure!(
        (1..=PREVIEW_MAX_COLS).contains(&columns),
        "preview columns must be 1..=16"
    );
    let scale = opts.scale.unwrap_or(4);
    ensure!((1..=8).contains(&scale), "preview scale must be 1..8");
    let padding = opts.padding.unwrap_or(0);
    let rows = frames.len().div_ceil(columns);
    let w = (doc.width * scale + padding) * columns as u32 + padding;
    let h = (doc.height * scale + padding) * rows as u32 + padding;
    if w > PREVIEW_MAX_SIDE || h > PREVIEW_MAX_SIDE {
        return Ok(PreviewRender {
            png: None,
            omitted: Some(format!(
                "preview {w}x{h} exceeds side budget {PREVIEW_MAX_SIDE}"
            )),
            columns,
            scale,
            frames,
            width: w,
            height: h,
        });
    }
    if w as u64 * h as u64 > MAX_PIXELS as u64 {
        return Ok(PreviewRender {
            png: None,
            omitted: Some("preview exceeds pixel budget".into()),
            columns,
            scale,
            frames,
            width: w,
            height: h,
        });
    }
    // Compose sheet via nearest-neighbor composites.
    let mut sheet = image::RgbaImage::new(w, h);
    for (k, fi) in frames.iter().enumerate() {
        let comp = doc.composite(*fi)?;
        let raw: Vec<u8> = comp.into_iter().flatten().collect();
        let base = image::RgbaImage::from_raw(doc.width, doc.height, raw)
            .ok_or_else(|| anyhow::anyhow!("invalid composite size"))?;
        let big = if scale == 1 {
            base
        } else {
            image::imageops::resize(
                &base,
                doc.width * scale,
                doc.height * scale,
                image::imageops::FilterType::Nearest,
            )
        };
        let x = padding + (k % columns) as u32 * (doc.width * scale + padding);
        let y = padding + (k / columns) as u32 * (doc.height * scale + padding);
        image::imageops::overlay(&mut sheet, &big, x as i64, y as i64);
    }
    let mut out = std::io::Cursor::new(vec![]);
    sheet.write_to(&mut out, image::ImageFormat::Png)?;
    let bytes = out.into_inner();
    if bytes.len() > PREVIEW_MAX_BYTES {
        return Ok(PreviewRender {
            png: None,
            omitted: Some(format!(
                "preview PNG {} bytes exceeds {} budget",
                bytes.len(),
                PREVIEW_MAX_BYTES
            )),
            columns,
            scale,
            frames,
            width: w,
            height: h,
        });
    }
    Ok(PreviewRender {
        png: Some(bytes),
        omitted: None,
        columns,
        scale,
        frames,
        width: w,
        height: h,
    })
}

pub fn composite_hash(doc: &Document) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    doc.width.hash(&mut h);
    doc.height.hash(&mut h);
    for f in &doc.frames {
        f.duration_ms.hash(&mut h);
        for cel in &f.cels {
            for px in cel.iter() {
                px.hash(&mut h);
            }
        }
    }
    format!("{:016x}", h.finish())
}

// ---------------------------------------------------------------------------
// Schemas for discovery
// ---------------------------------------------------------------------------

pub fn asset_schemas() -> serde_json::Value {
    serde_json::json!({
        "compose": schemars::schema_for!(ComposeArgs),
        "patch": schemars::schema_for!(PatchArgs),
        "patch_op": schemars::schema_for!(PatchOp),
        "preview": schemars::schema_for!(PreviewOpts),
        "examples": "examples/walk-cycle.jsonl",
        "notes": "indexed base62 0-9a-zA-Z (0..61) with ./_ transparent WRITE; symbol legend maps ANY single char to ANY palette index with ' ' skip; missing cels transparent; remap is simultaneous RGBA; dry_run commits nothing",
    })
}
