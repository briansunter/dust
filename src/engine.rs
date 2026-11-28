use anyhow::{Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

pub type Color = [u8; 4];
pub const MAX_PIXELS: usize = 16_777_216;
pub const MAX_SIDE: u32 = 4096;
/// Memory policy: undo + redo snapshots share one ~64 MiB budget counted in
/// unique cel bytes (shared `Arc` cels are counted once per snapshot, so
/// duplicating an unchanged frame costs almost nothing). Each operation
/// protects only the history its inverse needs — one-step undo after
/// commit/redo, one-step redo after undo — and prunes the opposite side
/// oldest-first, down to empty under pressure. Bounded exception: at most
/// one protected newest snapshot may remain over budget (a single snapshot
/// larger than the whole budget still gets one-step history). Byte counters
/// use saturating arithmetic and are consistency-checked in debug builds.
pub const HISTORY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Frame {
    pub duration_ms: u32,
    pub cels: Vec<Arc<Vec<Color>>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Tag {
    pub name: String,
    pub from: usize,
    pub to: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Document {
    pub format: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<Layer>,
    pub frames: Vec<Frame>,
    pub palette: Vec<Color>,
    pub tags: Vec<Tag>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Region {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x as i64 >= self.x as i64
            && y as i64 >= self.y as i64
            && (x as i64) < self.x as i64 + self.width as i64
            && (y as i64) < self.y as i64 + self.height as i64
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Draw connected integer-coordinate segments; paint a single point with a one-element list.
    Stroke {
        frame: usize,
        layer: usize,
        points: Vec<[i32; 2]>,
        color: Color,
        #[serde(default = "one")]
        size: u32,
        #[serde(default)]
        mirror_x: bool,
        #[serde(default)]
        mirror_y: bool,
    },
    Rect {
        frame: usize,
        layer: usize,
        rect: Region,
        color: Color,
        #[serde(default)]
        filled: bool,
    },
    Ellipse {
        frame: usize,
        layer: usize,
        rect: Region,
        color: Color,
        #[serde(default)]
        filled: bool,
    },
    Fill {
        frame: usize,
        layer: usize,
        x: i32,
        y: i32,
        color: Color,
    },
    Clear {
        frame: usize,
        layer: usize,
        #[serde(default)]
        rect: Option<Region>,
    },
    /// Token-efficient pixel art: each character maps to an RGBA color. Unmapped spaces are skipped.
    Stamp {
        frame: usize,
        layer: usize,
        x: i32,
        y: i32,
        rows: Vec<String>,
        colors: BTreeMap<char, Color>,
    },
    ReplaceColor {
        from: Color,
        to: Color,
    },
    AddLayer {
        name: String,
    },
    SetLayer {
        layer: usize,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        #[serde(default)]
        opacity: Option<u8>,
    },
    MoveLayer {
        layer: usize,
        to: usize,
    },
    DeleteLayer {
        layer: usize,
    },
    MergeDown {
        layer: usize,
    },
    AddFrame {
        #[serde(default)]
        copy: Option<usize>,
        #[serde(default = "duration")]
        duration_ms: u32,
    },
    DeleteFrame {
        frame: usize,
    },
    MoveFrame {
        frame: usize,
        to: usize,
    },
    SetDuration {
        frame: usize,
        duration_ms: u32,
    },
    SetPalette {
        colors: Vec<Color>,
    },
    SetTags {
        tags: Vec<Tag>,
    },
    /// Transform a region in place; quarter turns require a square region.
    Transform {
        frame: usize,
        layer: usize,
        rect: Region,
        kind: Transform,
    },
    /// Move/copy a region with clipping. Coordinates refer to the original image.
    /// Source and destination are the same cel; cross-cel copies use `Paste`
    /// with pixels captured beforehand (the studio clipboard works this way).
    Blit {
        frame: usize,
        layer: usize,
        rect: Region,
        x: i32,
        y: i32,
        #[serde(default)]
        cut: bool,
    },
    /// Stamp exact pixels (including transparency) onto any frame/layer with
    /// clipping. `pixels` is row-major `width` x `height` and overwrites the
    /// destination exactly; it is the cross-frame/layer clipboard primitive.
    Paste {
        frame: usize,
        layer: usize,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: Vec<Color>,
    },
    Resize {
        width: u32,
        height: u32,
        #[serde(default)]
        scale: bool,
    },
    Rename {
        name: String,
    },
}
fn one() -> u32 {
    1
}
fn duration() -> u32 {
    100
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Transform {
    FlipX,
    FlipY,
    Rotate90,
}

pub fn default_palette() -> Vec<Color> {
    [
        "00000000", "161827ff", "30304aff", "575478ff", "a09db0ff", "edf1f5ff", "55314fff",
        "96395dff", "e46379ff", "f7b7a3ff", "9d583cff", "d99850ff", "f4d780ff", "28545bff",
        "398b80ff", "83c99aff", "263957ff", "3966a5ff", "63aeeaff", "a6dcefff", "59479aff",
        "9b76c8ff", "d1b2e5ff", "ffffffff",
    ]
    .into_iter()
    .map(|s| {
        let mut c = [0; 4];
        for i in 0..4 {
            c[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        c
    })
    .collect()
}
pub(crate) fn dimensions(w: u32, h: u32, layers: usize, frames: usize) -> Result<()> {
    ensure!(
        w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE,
        "canvas sides must be 1..={MAX_SIDE}"
    );
    ensure!(
        layers > 0 && layers <= 128 && frames > 0 && frames <= 1024,
        "layer/frame limit exceeded"
    );
    ensure!(
        (w as u64) * (h as u64) * (layers as u64) * (frames as u64) <= MAX_PIXELS as u64,
        "document exceeds {MAX_PIXELS} cel pixels"
    );
    Ok(())
}
impl Document {
    pub fn new(name: String, width: u32, height: u32) -> Result<Self> {
        dimensions(width, height, 1, 1)?;
        Ok(Self {
            format: 1,
            name,
            width,
            height,
            layers: vec![Layer {
                name: "Ink".into(),
                visible: true,
                locked: false,
                opacity: 255,
            }],
            frames: vec![Frame {
                duration_ms: 100,
                cels: vec![Arc::new(vec![[0; 4]; (width * height) as usize])],
            }],
            palette: default_palette(),
            tags: vec![],
        })
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.format == 1, "unsupported document version");
        dimensions(
            self.width,
            self.height,
            self.layers.len(),
            self.frames.len(),
        )?;
        ensure!(
            !self.name.is_empty() && self.name.len() <= 256,
            "name must have 1..256 bytes"
        );
        ensure!(
            !self.palette.is_empty() && self.palette.len() <= 256,
            "palette requires 1..256 colors"
        );
        for l in &self.layers {
            ensure!(
                !l.name.is_empty() && l.name.len() <= 256,
                "invalid layer name"
            );
        }
        for f in &self.frames {
            ensure!(
                (10..=60_000).contains(&f.duration_ms),
                "duration must be 10..60000 ms"
            );
            ensure!(f.cels.len() == self.layers.len(), "cel/layer mismatch");
            for cel in &f.cels {
                ensure!(
                    cel.len() == (self.width * self.height) as usize,
                    "invalid cel size"
                );
            }
        }
        let mut names = std::collections::HashSet::new();
        for t in &self.tags {
            ensure!(
                !t.name.is_empty()
                    && t.name.len() <= 256
                    && t.from <= t.to
                    && t.to < self.frames.len(),
                "invalid tag range/name"
            );
            ensure!(names.insert(&t.name), "duplicate tag name");
        }
        Ok(())
    }
    /// Sample one flattened pixel without allocating an entire canvas.
    pub(crate) fn composite_pixel(&self, frame: &Frame, index: usize) -> Color {
        self.layers
            .iter()
            .zip(&frame.cels)
            .filter(|(layer, _)| layer.visible)
            .fold([0; 4], |dst, (layer, cel)| {
                over(dst, cel[index], layer.opacity)
            })
    }
    pub fn composite(&self, frame: usize) -> Result<Vec<Color>> {
        let f = self
            .frames
            .get(frame)
            .ok_or_else(|| anyhow::anyhow!("frame out of range"))?;
        let mut pixels = vec![[0; 4]; (self.width * self.height) as usize];
        for (l, cel) in self.layers.iter().zip(&f.cels) {
            if l.visible {
                for (dst, src) in pixels.iter_mut().zip(cel.iter()) {
                    *dst = over(*dst, *src, l.opacity);
                }
            }
        }
        Ok(pixels)
    }
    pub(crate) fn cel_mut(&mut self, frame: usize, layer: usize) -> Result<&mut Vec<Color>> {
        ensure!(
            layer < self.layers.len() && frame < self.frames.len(),
            "frame or layer out of range"
        );
        ensure!(!self.layers[layer].locked, "layer is locked");
        Ok(Arc::make_mut(&mut self.frames[frame].cels[layer]))
    }
    pub(crate) fn region(&self, r: Region) -> Result<()> {
        ensure!(
            r.width > 0 && r.height > 0 && r.width <= MAX_SIDE && r.height <= MAX_SIDE,
            "invalid region size"
        );
        ensure!(
            r.x.unsigned_abs() <= MAX_SIDE * 2 && r.y.unsigned_abs() <= MAX_SIDE * 2,
            "region origin too far from canvas"
        );
        Ok(())
    }
    pub(crate) fn apply(&mut self, c: &Command) -> Result<()> {
        let (w, h) = (self.width as i32, self.height as i32);
        match c {
            Command::Stroke {
                frame,
                layer,
                points,
                color,
                size,
                mirror_x,
                mirror_y,
            } => {
                ensure!(
                    !points.is_empty() && points.len() <= 65536,
                    "stroke requires 1..65536 points"
                );
                ensure!((1..=64).contains(size), "brush size must be 1..64");
                ensure!(
                    points.iter().all(|p| p[0].unsigned_abs() <= MAX_SIDE * 2
                        && p[1].unsigned_abs() <= MAX_SIDE * 2),
                    "stroke coordinates out of range"
                );
                let cel = self.cel_mut(*frame, *layer)?;
                let mut paint = |x: i32, y: i32| {
                    for dy in 0..*size as i32 {
                        for dx in 0..*size as i32 {
                            let (x, y) = (
                                x + dx - (*size as i32 - 1) / 2,
                                y + dy - (*size as i32 - 1) / 2,
                            );
                            put(cel, w, h, x, y, *color);
                            if *mirror_x {
                                put(cel, w, h, w - 1 - x, y, *color);
                            }
                            if *mirror_y {
                                put(cel, w, h, x, h - 1 - y, *color);
                            }
                            if *mirror_x && *mirror_y {
                                put(cel, w, h, w - 1 - x, h - 1 - y, *color);
                            }
                        }
                    }
                };
                paint(points[0][0], points[0][1]);
                for pair in points.windows(2) {
                    line(pair[0], pair[1], &mut paint);
                }
            }
            Command::Rect {
                frame,
                layer,
                rect,
                color,
                filled,
            }
            | Command::Ellipse {
                frame,
                layer,
                rect,
                color,
                filled,
            } => {
                self.region(*rect)?;
                let ellipse = matches!(c, Command::Ellipse { .. });
                let cel = self.cel_mut(*frame, *layer)?;
                let rx = rect.width as f64 / 2.0;
                let ry = rect.height as f64 / 2.0;
                let inside = |x: i32, y: i32| {
                    let dx = (x as f64 + 0.5) / rx - 1.0;
                    let dy = (y as f64 + 0.5) / ry - 1.0;
                    dx * dx + dy * dy <= 1.0
                };
                for y in 0..rect.height as i32 {
                    for x in 0..rect.width as i32 {
                        let yes = if ellipse {
                            inside(x, y)
                                && (*filled
                                    || !inside(x - 1, y)
                                    || !inside(x + 1, y)
                                    || !inside(x, y - 1)
                                    || !inside(x, y + 1))
                        } else {
                            *filled
                                || x == 0
                                || y == 0
                                || x == rect.width as i32 - 1
                                || y == rect.height as i32 - 1
                        };
                        if yes {
                            put(cel, w, h, rect.x + x, rect.y + y, *color);
                        }
                    }
                }
            }
            Command::Fill {
                frame,
                layer,
                x,
                y,
                color,
            } => {
                ensure!(
                    *x >= 0 && *y >= 0 && *x < w && *y < h,
                    "fill origin outside canvas"
                );
                let cel = self.cel_mut(*frame, *layer)?;
                let old = cel[(y * w + x) as usize];
                if old == *color {
                    return Ok(());
                }
                let mut q = VecDeque::from([(*x, *y)]);
                cel[(y * w + x) as usize] = *color;
                while let Some((x, y)) = q.pop_front() {
                    for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                        if nx >= 0 && ny >= 0 && nx < w && ny < h {
                            let i = (ny * w + nx) as usize;
                            if cel[i] == old {
                                cel[i] = *color;
                                q.push_back((nx, ny));
                            }
                        }
                    }
                }
            }
            Command::Clear { frame, layer, rect } => {
                let r = rect.unwrap_or(Region {
                    x: 0,
                    y: 0,
                    width: w as u32,
                    height: h as u32,
                });
                self.region(r)?;
                let cel = self.cel_mut(*frame, *layer)?;
                // Iterate only the clamped intersection instead of the whole canvas.
                let x0 = r.x.max(0);
                let y0 = r.y.max(0);
                let x1 = (r.x as i64 + r.width as i64).min(w as i64);
                let y1 = (r.y as i64 + r.height as i64).min(h as i64);
                for y in y0..y1 as i32 {
                    for x in x0..x1 as i32 {
                        cel[(y * w + x) as usize] = [0; 4];
                    }
                }
            }
            Command::Stamp {
                frame,
                layer,
                x,
                y,
                rows,
                colors,
            } => {
                ensure!(
                    rows.len() <= MAX_SIDE as usize
                        && rows.iter().all(|r| r.chars().count() <= MAX_SIDE as usize),
                    "stamp too large"
                );
                ensure!(
                    x.unsigned_abs() <= MAX_SIDE * 2 && y.unsigned_abs() <= MAX_SIDE * 2,
                    "stamp origin out of range"
                );
                let cel = self.cel_mut(*frame, *layer)?;
                for (dy, row) in rows.iter().enumerate() {
                    for (dx, ch) in row.chars().enumerate() {
                        if let Some(color) = colors.get(&ch) {
                            put(cel, w, h, x + dx as i32, y + dy as i32, *color);
                        } else {
                            ensure!(ch == ' ', "unmapped stamp character {ch}");
                        }
                    }
                }
            }
            Command::ReplaceColor { from, to } => {
                ensure!(
                    self.layers.iter().all(|l| !l.locked),
                    "unlock all layers before global color replacement"
                );
                for f in &mut self.frames {
                    for cel in &mut f.cels {
                        for p in Arc::make_mut(cel) {
                            if p == from {
                                *p = *to;
                            }
                        }
                    }
                }
                for p in &mut self.palette {
                    if p == from {
                        *p = *to;
                    }
                }
            }
            Command::AddLayer { name } => {
                dimensions(
                    self.width,
                    self.height,
                    self.layers.len() + 1,
                    self.frames.len(),
                )?;
                self.layers.push(Layer {
                    name: name.clone(),
                    visible: true,
                    locked: false,
                    opacity: 255,
                });
                for f in &mut self.frames {
                    f.cels.push(Arc::new(vec![[0; 4]; (w * h) as usize]));
                }
            }
            Command::SetLayer {
                layer,
                name,
                visible,
                locked,
                opacity,
            } => {
                let l = self
                    .layers
                    .get_mut(*layer)
                    .ok_or_else(|| anyhow::anyhow!("layer out of range"))?;
                if let Some(v) = name {
                    l.name = v.clone();
                }
                if let Some(v) = visible {
                    l.visible = *v;
                }
                if let Some(v) = locked {
                    l.locked = *v;
                }
                if let Some(v) = opacity {
                    l.opacity = *v;
                }
            }
            Command::MoveLayer { layer, to } => {
                ensure!(
                    *layer < self.layers.len() && *to < self.layers.len(),
                    "layer out of range"
                );
                let l = self.layers.remove(*layer);
                self.layers.insert(*to, l);
                for f in &mut self.frames {
                    let cel = f.cels.remove(*layer);
                    f.cels.insert(*to, cel);
                }
            }
            Command::DeleteLayer { layer } => {
                ensure!(self.layers.len() > 1, "cannot delete last layer");
                self.cel_mut(0, *layer)?;
                self.layers.remove(*layer);
                for f in &mut self.frames {
                    f.cels.remove(*layer);
                }
            }
            Command::MergeDown { layer } => {
                ensure!(*layer > 0 && *layer < self.layers.len(), "no layer below");
                ensure!(
                    !self.layers[*layer].locked && !self.layers[*layer - 1].locked,
                    "layer is locked"
                );
                ensure!(
                    self.layers[*layer].visible && self.layers[*layer - 1].visible,
                    "show both layers before merging"
                );
                let (top, bottom) = (self.layers[*layer].opacity, self.layers[*layer - 1].opacity);
                for f in &mut self.frames {
                    let src = f.cels[*layer].clone();
                    let dst = Arc::make_mut(&mut f.cels[*layer - 1]);
                    for (d, s) in dst.iter_mut().zip(src.iter()) {
                        d[3] = ((d[3] as u32 * bottom as u32 + 127) / 255) as u8;
                        *d = over(*d, *s, top);
                    }
                    f.cels.remove(*layer);
                }
                self.layers.remove(*layer);
                self.layers[*layer - 1].opacity = 255;
            }
            Command::AddFrame { copy, duration_ms } => {
                ensure!(
                    (10..=60_000).contains(duration_ms),
                    "duration must be 10..60000 ms"
                );
                dimensions(
                    self.width,
                    self.height,
                    self.layers.len(),
                    self.frames.len() + 1,
                )?;
                let cels = if let Some(i) = copy {
                    self.frames
                        .get(*i)
                        .ok_or_else(|| anyhow::anyhow!("frame out of range"))?
                        .cels
                        .clone()
                } else {
                    (0..self.layers.len())
                        .map(|_| Arc::new(vec![[0; 4]; (w * h) as usize]))
                        .collect()
                };
                self.frames.push(Frame {
                    duration_ms: *duration_ms,
                    cels,
                });
            }
            Command::DeleteFrame { frame } => {
                ensure!(
                    self.frames.len() > 1 && *frame < self.frames.len(),
                    "cannot delete frame"
                );
                self.frames.remove(*frame);
                self.tags.retain_mut(|t| {
                    if t.from == *frame && t.to == *frame {
                        return false;
                    }
                    if t.from > *frame {
                        t.from -= 1;
                    }
                    if t.to >= *frame {
                        t.to = t.to.saturating_sub(1);
                    }
                    true
                });
            }
            // Tag semantics: tags name positional timeline ranges, not content.
            // Deleting a frame shifts/clips positional ranges (above); moving a
            // frame reorders content only and leaves every tag range unchanged.
            Command::MoveFrame { frame, to } => {
                ensure!(
                    *frame < self.frames.len() && *to < self.frames.len(),
                    "frame out of range"
                );
                let f = self.frames.remove(*frame);
                self.frames.insert(*to, f);
            }
            Command::SetDuration { frame, duration_ms } => {
                ensure!(
                    (10..=60_000).contains(duration_ms),
                    "duration must be 10..60000 ms"
                );
                self.frames
                    .get_mut(*frame)
                    .ok_or_else(|| anyhow::anyhow!("frame out of range"))?
                    .duration_ms = *duration_ms;
            }
            Command::SetPalette { colors } => self.palette = colors.clone(),
            Command::SetTags { tags } => self.tags = tags.clone(),
            Command::Transform {
                frame,
                layer,
                rect,
                kind,
            } => {
                self.region(*rect)?;
                ensure!(
                    rect.x >= 0
                        && rect.y >= 0
                        && rect.x as u64 + rect.width as u64 <= w as u64
                        && rect.y as u64 + rect.height as u64 <= h as u64,
                    "transform region outside canvas"
                );
                if matches!(kind, Transform::Rotate90) {
                    ensure!(
                        rect.width == rect.height,
                        "rotation requires a square region"
                    );
                }
                let cel = self.cel_mut(*frame, *layer)?;
                let src = cel.clone();
                let (rw, rh) = (rect.width as i32, rect.height as i32);
                for y in 0..rh {
                    for x in 0..rw {
                        let (sx, sy) = match kind {
                            Transform::FlipX => (rw - 1 - x, y),
                            Transform::FlipY => (x, rh - 1 - y),
                            Transform::Rotate90 => (y, rw - 1 - x),
                        };
                        put(
                            cel,
                            w,
                            h,
                            rect.x + x,
                            rect.y + y,
                            src[((rect.y + sy) * w + rect.x + sx) as usize],
                        );
                    }
                }
            }
            Command::Blit {
                frame,
                layer,
                rect,
                x,
                y,
                cut,
            } => {
                self.region(*rect)?;
                ensure!(
                    x.unsigned_abs() <= MAX_SIDE * 2 && y.unsigned_abs() <= MAX_SIDE * 2,
                    "destination out of range"
                );
                let cel = self.cel_mut(*frame, *layer)?;
                let src = cel.clone();
                if *cut {
                    let x0 = rect.x.max(0);
                    let y0 = rect.y.max(0);
                    let x1 = (rect.x as i64 + rect.width as i64).min(w as i64);
                    let y1 = (rect.y as i64 + rect.height as i64).min(h as i64);
                    for yy in y0..y1 as i32 {
                        for xx in x0..x1 as i32 {
                            cel[(yy * w + xx) as usize] = [0; 4];
                        }
                    }
                }
                for dy in 0..rect.height as i32 {
                    for dx in 0..rect.width as i32 {
                        let (sx, sy) = (rect.x + dx, rect.y + dy);
                        if sx >= 0 && sy >= 0 && sx < w && sy < h {
                            put(cel, w, h, x + dx, y + dy, src[(sy * w + sx) as usize]);
                        }
                    }
                }
            }
            Command::Paste {
                frame,
                layer,
                x,
                y,
                width,
                height,
                pixels,
            } => {
                ensure!(
                    *width > 0 && *height > 0 && *width <= MAX_SIDE && *height <= MAX_SIDE,
                    "invalid paste size"
                );
                ensure!(
                    x.unsigned_abs() <= MAX_SIDE * 2 && y.unsigned_abs() <= MAX_SIDE * 2,
                    "paste origin out of range"
                );
                ensure!(
                    pixels.len() == (*width as usize) * (*height as usize),
                    "paste pixels must be width*height entries"
                );
                ensure!(pixels.len() <= MAX_PIXELS, "paste too large");
                let cel = self.cel_mut(*frame, *layer)?;
                for dy in 0..*height as i32 {
                    for dx in 0..*width as i32 {
                        put(
                            cel,
                            w,
                            h,
                            x + dx,
                            y + dy,
                            pixels[(dy as usize) * (*width as usize) + dx as usize],
                        );
                    }
                }
            }
            Command::Resize {
                width,
                height,
                scale,
            } => {
                ensure!(
                    self.layers.iter().all(|l| !l.locked),
                    "unlock all layers before resizing"
                );
                dimensions(*width, *height, self.layers.len(), self.frames.len())?;
                for f in &mut self.frames {
                    for cel in &mut f.cels {
                        let mut dst = vec![[0; 4]; (width * height) as usize];
                        for y in 0..*height {
                            for x in 0..*width {
                                let (sx, sy) = if *scale {
                                    (x * w as u32 / width, y * h as u32 / height)
                                } else {
                                    (x, y)
                                };
                                if sx < w as u32 && sy < h as u32 {
                                    dst[(y * width + x) as usize] =
                                        cel[(sy * w as u32 + sx) as usize];
                                }
                            }
                        }
                        *cel = Arc::new(dst);
                    }
                }
                self.width = *width;
                self.height = *height;
            }
            Command::Rename { name } => self.name = name.clone(),
        }
        Ok(())
    }
}
pub(crate) fn apply_one(doc: &mut Document, c: &Command) -> Result<()> {
    doc.apply(c)
}
pub fn over(dst: Color, src: Color, opacity: u8) -> Color {
    let sa = (src[3] as u32 * opacity as u32 + 127) / 255;
    let da = dst[3] as u32;
    let a = sa * 255 + da * (255 - sa);
    if a == 0 {
        return [0; 4];
    }
    let mut out = [0; 4];
    for i in 0..3 {
        out[i] = ((src[i] as u32 * sa * 255 + dst[i] as u32 * da * (255 - sa) + a / 2) / a) as u8;
    }
    out[3] = ((a + 127) / 255) as u8;
    out
}
fn put(cel: &mut [Color], w: i32, h: i32, x: i32, y: i32, color: Color) {
    if x >= 0 && y >= 0 && x < w && y < h {
        cel[(y * w + x) as usize] = color;
    }
}
fn line(a: [i32; 2], b: [i32; 2], paint: &mut impl FnMut(i32, i32)) {
    let (mut x, mut y) = (a[0], a[1]);
    let dx = (b[0] - x).abs();
    let sx = if x < b[0] { 1 } else { -1 };
    let dy = -(b[1] - y).abs();
    let sy = if y < b[1] { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        paint(x, y);
        if x == b[0] && y == b[1] {
            break;
        }
        let e = 2 * err;
        if e >= dy {
            err += dy;
            x += sx;
        }
        if e <= dx {
            err += dx;
            y += sy;
        }
    }
}

pub struct Editor {
    pub doc: Document,
    pub revision: u64,
    pub(crate) content_revision: u64,
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    undo_bytes: usize,
    redo_bytes: usize,
    pub last_action: String,
}
/// One retained history entry with its unique-cel byte estimate, so
/// retention accounting tracks what is actually retained — not the size of
/// whatever document happens to be current.
struct Snapshot {
    content_revision: u64,
    doc: Document,
    bytes: usize,
}
/// Unique cel bytes in a snapshot: each distinct `Arc` buffer counted once.
fn snapshot_bytes(doc: &Document) -> usize {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    for f in &doc.frames {
        for cel in &f.cels {
            seen.insert(Arc::as_ptr(cel));
        }
    }
    let pixels = doc.width as usize * doc.height as usize;
    seen.len() * pixels * 4 + doc.layers.len() * 64 + doc.frames.len() * 32
}
impl Editor {
    pub fn new(doc: Document) -> Result<Self> {
        doc.validate()?;
        Ok(Self {
            doc,
            revision: 0,
            content_revision: 0,
            undo: VecDeque::new(),
            redo: vec![],
            undo_bytes: 0,
            redo_bytes: 0,
            last_action: "Ready".into(),
        })
    }
    /// Preview handle over an already-validated snapshot document. Skips
    /// revalidation and history tracking; used for live gesture previews.
    pub fn preview(doc: Document) -> Self {
        Self {
            doc,
            revision: 0,
            content_revision: 0,
            undo: VecDeque::new(),
            redo: vec![],
            undo_bytes: 0,
            redo_bytes: 0,
            last_action: String::new(),
        }
    }
    pub fn apply(&mut self, commands: &[Command], expected: Option<u64>) -> Result<()> {
        if let Some(r) = expected {
            ensure!(
                r == self.revision,
                "revision conflict: expected {r}, current {}",
                self.revision
            );
        }
        ensure!(
            !commands.is_empty() && commands.len() <= 4096,
            "batch requires 1..4096 commands"
        );
        let mut candidate = self.doc.clone();
        for (i, c) in commands.iter().enumerate() {
            candidate
                .apply(c)
                .map_err(|e| anyhow::anyhow!("command {i}: {e}"))?;
        }
        candidate.validate()?;
        self.commit(candidate, format!("{} command(s)", commands.len()));
        Ok(())
    }
    pub fn commit(&mut self, doc: Document, label: String) {
        let bytes = snapshot_bytes(&self.doc);
        self.undo_bytes += bytes;
        self.undo.push_back(Snapshot {
            content_revision: self.content_revision,
            doc: std::mem::replace(&mut self.doc, doc),
            bytes,
        });
        for gone in self.redo.drain(..) {
            self.redo_bytes = self.redo_bytes.saturating_sub(gone.bytes);
        }
        self.enforce_budget(1, 0);
        self.revision += 1;
        self.content_revision = self.revision;
        self.last_action = label;
    }
    /// Drop retained snapshots while the combined undo + redo total exceeds
    /// the budget. `keep_undo`/`keep_redo` protect that many newest entries
    /// on each side — always the entries the just-completed operation needs
    /// (one-step undo after commit/redo, one-step redo after undo) — while
    /// the opposite history is pruned oldest-first, down to empty when the
    /// pressure requires it. The precisely bounded exception: at most one
    /// protected newest snapshot may remain over budget (a single snapshot
    /// larger than the budget still gets one-step history); two-sided
    /// over-budget retention is never kept.
    fn enforce_budget(&mut self, keep_undo: usize, keep_redo: usize) {
        while self.undo_bytes + self.redo_bytes > HISTORY_BYTES {
            if self.undo.len() > keep_undo {
                if let Some(gone) = self.undo.pop_front() {
                    self.undo_bytes = self.undo_bytes.saturating_sub(gone.bytes);
                }
            } else if self.redo.len() > keep_redo {
                let gone = self.redo.remove(0);
                self.redo_bytes = self.redo_bytes.saturating_sub(gone.bytes);
            } else {
                break;
            }
        }
        #[cfg(debug_assertions)]
        self.debug_check();
    }
    /// Byte counters must always equal the retained stacks; called in debug
    /// builds after every retention change so accounting drift fails fast.
    #[cfg(debug_assertions)]
    fn debug_check(&self) {
        debug_assert_eq!(
            self.undo_bytes,
            self.undo.iter().map(|s| s.bytes).sum::<usize>()
        );
        debug_assert_eq!(
            self.redo_bytes,
            self.redo.iter().map(|s| s.bytes).sum::<usize>()
        );
    }
    pub fn undo(&mut self) -> Result<()> {
        let Some(snap) = self.undo.pop_back() else {
            bail!("nothing to undo")
        };
        self.undo_bytes = self.undo_bytes.saturating_sub(snap.bytes);
        let bytes = snapshot_bytes(&self.doc);
        self.redo_bytes += bytes;
        self.redo.push(Snapshot {
            content_revision: std::mem::replace(&mut self.content_revision, snap.content_revision),
            doc: std::mem::replace(&mut self.doc, snap.doc),
            bytes,
        });
        self.enforce_budget(0, 1);
        self.revision += 1;
        self.last_action = "Undo".into();
        Ok(())
    }
    pub fn redo(&mut self) -> Result<()> {
        let Some(snap) = self.redo.pop() else {
            bail!("nothing to redo")
        };
        self.redo_bytes = self.redo_bytes.saturating_sub(snap.bytes);
        let bytes = snapshot_bytes(&self.doc);
        self.undo_bytes += bytes;
        self.undo.push_back(Snapshot {
            content_revision: std::mem::replace(&mut self.content_revision, snap.content_revision),
            doc: std::mem::replace(&mut self.doc, snap.doc),
            bytes,
        });
        self.enforce_budget(1, 0);
        self.revision += 1;
        self.last_action = "Redo".into();
        Ok(())
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({"name":self.doc.name,"width":self.doc.width,"height":self.doc.height,"revision":self.revision,"layers":self.doc.layers,"frames":self.doc.frames.iter().enumerate().map(|(i,f)|serde_json::json!({"index":i,"duration_ms":f.duration_ms})).collect::<Vec<_>>(),"palette":self.doc.palette,"tags":self.doc.tags,"undo":self.undo.len(),"redo":self.redo.len(),"undo_bytes":self.undo_bytes,"redo_bytes":self.redo_bytes,"last_action":self.last_action})
    }
}
