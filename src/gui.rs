use crate::{
    engine::{Color, Command, Document, Editor, Region, Transform},
    io,
    protocol::{Session, Shared},
};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const ACCENT: Color32 = Color32::from_rgb(131, 201, 154);
/// Skip per-pixel filmstrip thumbnails above this cel size; draw a placeholder
/// box instead so large timelines never block the UI thread on repaint.
const THUMB_PIXELS: u32 = 256 * 256;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pencil,
    Eraser,
    Fill,
    Line,
    Rect,
    Ellipse,
    Select,
    Pick,
}
impl Tool {
    fn label(self) -> &'static str {
        match self {
            Self::Pencil => "Pencil       B",
            Self::Eraser => "Eraser       E",
            Self::Fill => "Fill             G",
            Self::Line => "Line            L",
            Self::Rect => "Rectangle  R",
            Self::Ellipse => "Ellipse        O",
            Self::Select => "Select        M",
            Self::Pick => "Pick color    I",
        }
    }
}
enum Pending {
    New,
    Open,
    Import,
    Close,
}
/// Immutable pixel snapshot: copying never aliases live cels, so pasting to a
/// different frame/layer cannot observe later edits to the source.
#[derive(Clone)]
struct Clipboard {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    pixels: Vec<Color>,
}
/// Cheap snapshot: `Document` clones share cel buffers through `Arc`, so this
/// never copies pixels and the session lock is held only for the clone plus
/// brief mutations. Compositing and painting happen lock-free.
struct Snap {
    doc: Document,
    rev: u64,
    dirty: bool,
}

pub struct Studio {
    shared: Shared,
    frame: usize,
    layer: usize,
    tool: Tool,
    color: [u8; 4],
    brush: u32,
    filled: bool,
    mirror_x: bool,
    mirror_y: bool,
    grid: bool,
    onion: bool,
    playing: bool,
    last_tick: Instant,
    zoom: f32,
    pan: Vec2,
    last_canvas_rect: Rect,
    texture: Option<egui::TextureHandle>,
    cache: (u64, usize, bool),
    thumb_rev: u64,
    thumbs: HashMap<usize, Vec<Color>>,
    points: Vec<[i32; 2]>,
    gesture_revision: u64,
    selection: Option<Region>,
    clipboard: Option<Clipboard>,
    palette_sel: Option<usize>,
    status: String,
    error: bool,
    console: String,
    show_console: bool,
    new_size: [u32; 2],
    new_name: String,
    show_new: bool,
    pending: Option<Pending>,
    allow_close: bool,
    export_columns: usize,
    export_padding: u32,
    rename_layer: String,
    tag_name: String,
    tag_from: usize,
    tag_to: usize,
    show_help: bool,
    /// Test-only dialog injection: when `Some`, `save(true)` and
    /// `perform(Pending::Open)` use the injected path instead of opening a
    /// native file dialog. Production never sets these (always `None`), so
    /// the release binary always shows the real dialog. Unit tests set them
    /// to exercise the real `save`/`request`/`perform` handlers headlessly.
    #[cfg(test)]
    test_save_as_pick: Option<std::path::PathBuf>,
    #[cfg(test)]
    test_open_pick: Option<std::path::PathBuf>,
}
impl Studio {
    pub fn new(shared: Shared) -> Self {
        Self {
            shared,
            frame: 0,
            layer: 0,
            tool: Tool::Pencil,
            color: [244, 215, 128, 255],
            brush: 1,
            filled: true,
            mirror_x: false,
            mirror_y: false,
            grid: false,
            onion: false,
            playing: false,
            last_tick: Instant::now(),
            zoom: 12.0,
            pan: Vec2::ZERO,
            last_canvas_rect: Rect::ZERO,
            texture: None,
            cache: (u64::MAX, 0, false),
            thumb_rev: u64::MAX,
            thumbs: HashMap::new(),
            points: vec![],
            gesture_revision: 0,
            selection: None,
            clipboard: None,
            palette_sel: None,
            status: "Ready - paint a pixel, or connect an agent with studio --mcp".into(),
            error: false,
            console: String::from(
                "[\n  {\"op\":\"rect\",\"frame\":0,\"layer\":0,\"rect\":{\"x\":4,\"y\":4,\"width\":8,\"height\":8},\"color\":[131,201,154,255],\"filled\":true}\n]",
            ),
            show_console: false,
            new_size: [32, 32],
            new_name: "Untitled".into(),
            show_new: false,
            pending: None,
            allow_close: false,
            export_columns: 4,
            export_padding: 0,
            rename_layer: String::new(),
            tag_name: "idle".into(),
            tag_from: 0,
            tag_to: 0,
            show_help: false,
            #[cfg(test)]
            test_save_as_pick: None,
            #[cfg(test)]
            test_open_pick: None,
        }
    }
    fn report(&mut self, result: anyhow::Result<()>, success: &str) {
        match result {
            Ok(()) => {
                self.status = success.into();
                self.error = false;
            }
            Err(e) => {
                self.status = e.to_string();
                self.error = true;
            }
        }
    }
    fn snapshot(&self) -> Snap {
        let shared = self.shared.clone();
        let s = shared.lock().unwrap();
        Snap {
            doc: s.editor.doc.clone(),
            rev: s.editor.revision,
            dirty: s.dirty(),
        }
    }
    /// Run a mutation holding the session lock only for the edit itself.
    /// `observed` is the document revision the UI acted on (the frame's
    /// snapshot, or the gesture-press revision for strokes). A concurrent
    /// agent edit that moved the revision meanwhile fails the click instead
    /// of applying stale frame/layer indices.
    fn mutate(
        &mut self,
        observed: u64,
        ok_msg: &str,
        f: impl FnOnce(&mut Session) -> anyhow::Result<()>,
    ) {
        let shared = self.shared.clone();
        let r = {
            let mut s = shared.lock().unwrap();
            if s.editor.revision != observed {
                Err(anyhow::anyhow!(
                    "revision conflict: interface acted on revision {observed}, document is at {}",
                    s.editor.revision
                ))
            } else {
                f(&mut s)
            }
        };
        self.report(r, ok_msg);
    }
    fn apply_one(&mut self, observed: u64, c: Command) {
        self.mutate(observed, "Edit applied", |s| {
            s.editor.apply(std::slice::from_ref(&c), Some(observed))
        });
    }
    /// Refresh the frame's snapshot after a structural mutation (layer or
    /// frame add/delete/merge, history jumps, console batches) and clamp
    /// the view indices to it. Rendering must never index a stale snapshot
    /// with indices derived from a newer document: that panicked the
    /// update loop (e.g. layer "+" then `snapshot.layers[new_index]`).
    fn resync(&mut self, snap: &mut Snap) {
        *snap = self.snapshot();
        self.frame = self.frame.min(snap.doc.frames.len() - 1);
        self.layer = self.layer.min(snap.doc.layers.len() - 1);
        self.palette_sel = None;
    }
    /// Structural toolbar actions: apply against the observed revision,
    /// then resync so the rest of the frame renders the new document.
    fn ui_add_layer(&mut self, snap: &mut Snap, name: String) {
        let rev = snap.rev;
        self.apply_one(rev, Command::AddLayer { name });
        self.resync(&mut *snap);
        self.layer = snap.doc.layers.len() - 1;
    }
    fn ui_delete_layer(&mut self, snap: &mut Snap) {
        let (rev, cur) = (snap.rev, self.layer);
        self.apply_one(rev, Command::DeleteLayer { layer: cur });
        self.resync(&mut *snap);
        self.layer = self.layer.min(snap.doc.layers.len() - 1);
    }
    fn ui_merge_down(&mut self, snap: &mut Snap) {
        let (rev, cur) = (snap.rev, self.layer);
        self.apply_one(rev, Command::MergeDown { layer: cur });
        self.resync(&mut *snap);
        self.layer = cur.saturating_sub(1).min(snap.doc.layers.len() - 1);
    }
    fn ui_add_frame(&mut self, snap: &mut Snap, copy: Option<usize>, duration_ms: u32) {
        let rev = snap.rev;
        self.apply_one(rev, Command::AddFrame { copy, duration_ms });
        self.resync(&mut *snap);
        self.frame = snap.doc.frames.len() - 1;
    }
    fn ui_delete_frame(&mut self, snap: &mut Snap) {
        let rev = snap.rev;
        let cur = self.frame;
        self.apply_one(rev, Command::DeleteFrame { frame: cur });
        self.resync(&mut *snap);
        self.frame = self.frame.min(snap.doc.frames.len() - 1);
    }
    fn ui_undo(&mut self, snap: &mut Snap) {
        let rev = snap.rev;
        self.mutate(rev, "Undone", |s| s.editor.undo());
        self.resync(&mut *snap);
    }
    fn ui_redo(&mut self, snap: &mut Snap) {
        let rev = snap.rev;
        self.mutate(rev, "Redone", |s| s.editor.redo());
        self.resync(&mut *snap);
    }
    /// Layer reorder row. Uses wrapping layout: the four buttons overflow
    /// the 250px inspector in one row and `Delete` clipped offscreen.
    fn layer_ops_row(&mut self, ui: &mut egui::Ui, snap: &mut Snap) {
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Up").clicked() && self.layer + 1 < snap.doc.layers.len() {
                let cur = self.layer;
                let rev = snap.rev;
                self.apply_one(
                    rev,
                    Command::MoveLayer {
                        layer: cur,
                        to: cur + 1,
                    },
                );
                self.layer += 1;
            }
            if ui.small_button("Down").clicked() && self.layer > 0 {
                let cur = self.layer;
                let rev = snap.rev;
                self.apply_one(
                    rev,
                    Command::MoveLayer {
                        layer: cur,
                        to: cur - 1,
                    },
                );
                self.layer -= 1;
            }
            if ui.small_button("Merge down").clicked() {
                self.ui_merge_down(&mut *snap);
            }
            if ui.small_button("Delete").clicked() {
                self.ui_delete_layer(&mut *snap);
            }
        });
    }
    /// Brush size row. The default slider rail enforces a 148px minimum
    /// that overflows the 154px toolbox (138px usable) and clips its value
    /// text, so the rail is narrowed inside a style scope.
    fn brush_row(&mut self, ui: &mut egui::Ui) {
        ui.label("Brush size");
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = 60.0;
            ui.add_sized([132.0, 18.0], egui::Slider::new(&mut self.brush, 1..=32));
        });
    }
    fn save(&mut self, save_as: bool) -> bool {
        let path = {
            let shared = self.shared.clone();
            let s = shared.lock().unwrap();
            if save_as || s.path.is_none() {
                #[cfg(test)]
                if let Some(pick) = self.test_save_as_pick.clone() {
                    drop(s);
                    // Test injection: exercise the real save handler with a
                    // predetermined path instead of opening a native dialog.
                    let r = {
                        let mut s = shared.lock().unwrap();
                        s.save(&pick)
                    };
                    let ok = r.is_ok();
                    self.report(r, "Project saved");
                    return ok;
                }
                let name = format!("{}.dust", s.editor.doc.name);
                drop(s);
                rfd::FileDialog::new()
                    .add_filter("Dust project", &["dust"])
                    .set_file_name(name)
                    .save_file()
            } else {
                s.path.clone()
            }
        };
        if let Some(p) = path {
            let shared = self.shared.clone();
            let r = {
                let mut s = shared.lock().unwrap();
                s.save(&p)
            };
            let ok = r.is_ok();
            self.report(r, "Project saved");
            ok
        } else {
            false
        }
    }
    fn request(&mut self, dirty: bool, p: Pending) {
        if dirty {
            self.pending = Some(p);
        } else {
            self.perform(p);
        }
    }
    fn perform(&mut self, p: Pending) {
        match p {
            Pending::New => self.show_new = true,
            Pending::Close => self.allow_close = true,
            Pending::Open => {
                #[cfg(test)]
                if let Some(pick) = self.test_open_pick.clone() {
                    // Test injection: real open handler with a predetermined
                    // file, no native dialog.
                    let shared = self.shared.clone();
                    let r = {
                        let mut s = shared.lock().unwrap();
                        s.open(&pick)
                    };
                    self.report(r, "Project opened");
                    self.reset_view();
                    return;
                }
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Dust project", &["dust"])
                    .pick_file()
                {
                    let shared = self.shared.clone();
                    let r = {
                        let mut s = shared.lock().unwrap();
                        s.open(&p)
                    };
                    self.report(r, "Project opened");
                    self.reset_view();
                }
            }
            Pending::Import => {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .pick_file()
                {
                    let shared = self.shared.clone();
                    let r = {
                        let mut s = shared.lock().unwrap();
                        io::import_png(&p, None).and_then(|d| s.replace(d))
                    };
                    self.report(r, "PNG imported");
                    self.reset_view();
                }
            }
        }
    }
    fn reset_view(&mut self) {
        self.frame = 0;
        self.layer = 0;
        self.selection = None;
        self.clipboard = None;
        self.palette_sel = None;
        self.pan = Vec2::ZERO;
        self.cache.0 = u64::MAX;
        self.thumb_rev = u64::MAX;
    }
    fn export(&mut self, kind: &str, frame: usize, doc_name: &str) {
        let ext = match kind {
            "gif" => "gif",
            "palette" => "gpl",
            _ => "png",
        };
        let name = format!("{doc_name}.{ext}");
        let pick = rfd::FileDialog::new()
            .add_filter(ext, &[ext])
            .set_file_name(name)
            .save_file();
        if let Some(p) = pick {
            let cols = self.export_columns;
            let pad = self.export_padding;
            let shared = self.shared.clone();
            let r = {
                let s = shared.lock().unwrap();
                let d = &s.editor.doc;
                match kind {
                    "gif" => io::export_gif(d, &p),
                    "sheet" => io::export_sheet(d, &p, cols, pad).map(|_| ()),
                    "palette" => io::atomic_write(&p, io::palette_gpl(&d.palette).as_bytes()),
                    _ => io::png(d, frame, 1).and_then(|b| io::atomic_write(&p, &b)),
                }
            };
            let msg = format!("Exported {}", p.display());
            self.report(r, &msg);
        }
    }
    fn region(&self, d: &Document) -> Region {
        self.selection.unwrap_or(Region {
            x: 0,
            y: 0,
            width: d.width,
            height: d.height,
        })
    }
    /// Append a pointer sample to an in-progress gesture, clamped to the
    /// canvas. Called both while dragging and on release, so a quick
    /// press-drag-release that never renders mid-gesture still records its
    /// final endpoint instead of collapsing to a 1x1 tap.
    fn push_point(points: &mut Vec<[i32; 2]>, w: i32, h: i32, p: [i32; 2]) {
        let p = [p[0].clamp(0, w - 1), p[1].clamp(0, h - 1)];
        if points.last() != Some(&p) {
            points.push(p);
        }
    }
    fn gesture(&self) -> Option<Command> {
        let &a = self.points.first()?;
        let &b = self.points.last()?;
        let rect = Region {
            x: a[0].min(b[0]),
            y: a[1].min(b[1]),
            width: (a[0] - b[0]).unsigned_abs() + 1,
            height: (a[1] - b[1]).unsigned_abs() + 1,
        };
        Some(match self.tool {
            Tool::Pencil | Tool::Eraser | Tool::Line => Command::Stroke {
                frame: self.frame,
                layer: self.layer,
                points: if self.tool == Tool::Line {
                    vec![a, b]
                } else {
                    self.points.clone()
                },
                color: if self.tool == Tool::Eraser {
                    [0; 4]
                } else {
                    self.color
                },
                size: self.brush,
                mirror_x: self.mirror_x,
                mirror_y: self.mirror_y,
            },
            Tool::Rect => Command::Rect {
                frame: self.frame,
                layer: self.layer,
                rect,
                color: self.color,
                filled: self.filled,
            },
            Tool::Ellipse => Command::Ellipse {
                frame: self.frame,
                layer: self.layer,
                rect,
                color: self.color,
                filled: self.filled,
            },
            _ => return None,
        })
    }
    /// Capture the current layer's exact pixels over the selection (or full
    /// canvas), clipped to the canvas. The snapshot is immutable: later edits
    /// to the source never affect the clipboard, and it pastes to any frame
    /// or layer via the `Paste` engine command with identical semantics to
    /// agent edits.
    fn copy(&mut self, doc: &Document) {
        let r = self.region(doc);
        let (w, h) = (doc.width as i32, doc.height as i32);
        let x0 = r.x.max(0);
        let y0 = r.y.max(0);
        let x1 = (r.x as i64 + r.width as i64).min(w as i64);
        let y1 = (r.y as i64 + r.height as i64).min(h as i64);
        if x1 <= x0 as i64 || y1 <= y0 as i64 {
            self.status = "Nothing to copy: selection is outside the canvas".into();
            self.error = true;
            return;
        }
        let Some(cel) = doc
            .frames
            .get(self.frame)
            .and_then(|f| f.cels.get(self.layer))
        else {
            self.status = "Nothing to copy: invalid frame/layer".into();
            self.error = true;
            return;
        };
        let (cw, ch) = ((x1 - x0 as i64) as u32, (y1 - y0 as i64) as u32);
        let mut pixels = Vec::with_capacity((cw * ch) as usize);
        for y in y0..y1 as i32 {
            for x in x0..x1 as i32 {
                pixels.push(cel[(y * w + x) as usize]);
            }
        }
        self.clipboard = Some(Clipboard {
            x: x0,
            y: y0,
            width: cw,
            height: ch,
            pixels,
        });
        self.status = format!(
            "Copied {cw} x {ch} from frame {} layer {}",
            self.frame + 1,
            self.layer + 1
        );
        self.error = false;
    }
    fn paste(&mut self, observed: u64) {
        let Some(cb) = self.clipboard.clone() else {
            self.status = "Clipboard is empty".into();
            self.error = true;
            return;
        };
        let (x, y) = self.selection.map(|r| (r.x, r.y)).unwrap_or((cb.x, cb.y));
        self.apply_one(
            observed,
            Command::Paste {
                frame: self.frame,
                layer: self.layer,
                x,
                y,
                width: cb.width,
                height: cb.height,
                pixels: cb.pixels,
            },
        );
    }
    /// Per-event shortcut dispatch via `consume_key` (not frame-end
    /// `i.modifiers` + `key_pressed`). `key_pressed`/`num_presses` ignore
    /// per-event modifiers, so a coalesced modifier release (frame-end
    /// `modifiers == NONE` with a `Key(Z, pressed, COMMAND)` event still in
    /// the queue) silently dropped Cmd/Ctrl+Z/C/X/V/S. `consume_key` matches
    /// each queued `Event::Key.modifiers` with `matches_logically` and
    /// consumes the event, so desynced frames still dispatch and a consumed
    /// event can never double-fire a later check in the same frame.
    /// Most-specific first: Redo (Cmd/Ctrl+Shift+Z, Cmd/Ctrl+Y) before Undo,
    /// SaveAs (Cmd/Ctrl+Shift+S) before Save, so the broader pattern never
    /// swallows the narrower one (extra Shift is ignored by the match).
    /// Unmodified tool/Space/Delete/arrows use `Modifiers::NONE`, which
    /// requires no Ctrl/Cmd on the event itself, so a Cmd-modified Key event
    /// can never trigger a tool merely because the frame-end snapshot is
    /// NONE. Text focus: Save/SaveAs/Open are global (TextEdit binds none
    /// of them); Undo/Redo/Copy/Cut/Paste and all tools stay gated on
    /// `!wants_keyboard_input()` so typing never mutates the canvas.
    fn consume_cmd(ctx: &egui::Context, key: egui::Key) -> bool {
        ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, key)
                || i.consume_key(egui::Modifiers::CTRL, key)
        })
    }
    fn consume_cmd_shift(ctx: &egui::Context, key: egui::Key) -> bool {
        ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, key)
                || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, key)
        })
    }
    fn consume_plain(ctx: &egui::Context, key: egui::Key) -> bool {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
    }
    fn shortcuts(&mut self, ctx: &egui::Context, snap: &mut Snap) {
        // Global (text-focus independent): SaveAs before Save, then Open.
        // Each uses per-event consume, so frame-end NONE desync still fires.
        if Self::consume_cmd_shift(ctx, egui::Key::S) {
            self.save(true);
        } else if Self::consume_cmd(ctx, egui::Key::S) {
            self.save(false);
        }
        if Self::consume_cmd(ctx, egui::Key::O) {
            self.request(snap.dirty, Pending::Open);
            // Refresh the snapshot: a clean Open replaced the document.
            *snap = self.snapshot();
            self.frame = self.frame.min(snap.doc.frames.len() - 1);
            self.layer = self.layer.min(snap.doc.layers.len() - 1);
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        // Mutations lock the session only inside the helpers below.
        enum Act {
            Undo,
            Redo,
            Copy,
            Paste,
            Cut,
            Tool(Tool),
            Play,
            Escape,
            Delete,
            Next,
            Prev,
        }
        // Gated (no text focus): redo before undo; consumed events cannot
        // double-fire. Cmd/Ctrl variants both accepted for cross-platform
        // synthetic delivery (winit sets `command` alongside `ctrl` on
        // Linux/Windows; macOS sets `command`+`mac_cmd`).
        let act =
            if Self::consume_cmd_shift(ctx, egui::Key::Z) || Self::consume_cmd(ctx, egui::Key::Y) {
                Some(Act::Redo)
            } else if Self::consume_cmd(ctx, egui::Key::Z) {
                Some(Act::Undo)
            } else if Self::consume_cmd(ctx, egui::Key::C) {
                Some(Act::Copy)
            } else if Self::consume_cmd(ctx, egui::Key::V) {
                Some(Act::Paste)
            } else if Self::consume_cmd(ctx, egui::Key::X) {
                Some(Act::Cut)
            } else {
                let mut found: Option<Act> = None;
                for (key, t) in [
                    (egui::Key::B, Tool::Pencil),
                    (egui::Key::E, Tool::Eraser),
                    (egui::Key::G, Tool::Fill),
                    (egui::Key::L, Tool::Line),
                    (egui::Key::R, Tool::Rect),
                    (egui::Key::O, Tool::Ellipse),
                    (egui::Key::M, Tool::Select),
                    (egui::Key::I, Tool::Pick),
                ] {
                    if Self::consume_plain(ctx, key) {
                        found = Some(Act::Tool(t));
                        break;
                    }
                }
                if found.is_none() {
                    if Self::consume_plain(ctx, egui::Key::Space) {
                        found = Some(Act::Play);
                    } else if Self::consume_plain(ctx, egui::Key::Escape) {
                        found = Some(Act::Escape);
                    } else if Self::consume_plain(ctx, egui::Key::Delete)
                        || Self::consume_plain(ctx, egui::Key::Backspace)
                    {
                        found = Some(Act::Delete);
                    } else if Self::consume_plain(ctx, egui::Key::ArrowRight) {
                        found = Some(Act::Next);
                    } else if Self::consume_plain(ctx, egui::Key::ArrowLeft) {
                        found = Some(Act::Prev);
                    }
                }
                found
            };
        match act {
            None => {}
            Some(Act::Undo) => self.ui_undo(&mut *snap),
            Some(Act::Redo) => self.ui_redo(&mut *snap),
            Some(Act::Copy) => self.copy(&snap.doc),
            Some(Act::Paste) => self.paste(snap.rev),
            Some(Act::Cut) => {
                self.copy(&snap.doc);
                if self.clipboard.is_some() {
                    self.apply_one(
                        snap.rev,
                        Command::Clear {
                            frame: self.frame,
                            layer: self.layer,
                            rect: self.selection,
                        },
                    );
                }
            }
            Some(Act::Tool(t)) => self.tool = t,
            Some(Act::Play) => {
                self.playing = !self.playing;
                self.last_tick = Instant::now();
            }
            Some(Act::Escape) => {
                self.selection = None;
                self.points.clear();
            }
            Some(Act::Delete) => self.apply_one(
                snap.rev,
                Command::Clear {
                    frame: self.frame,
                    layer: self.layer,
                    rect: self.selection,
                },
            ),
            Some(Act::Next) => self.frame = (self.frame + 1) % snap.doc.frames.len(),
            Some(Act::Prev) => {
                self.frame = (self.frame + snap.doc.frames.len() - 1) % snap.doc.frames.len()
            }
        }
    }
    fn canvas(&mut self, ui: &mut egui::Ui, snap: &Snap) {
        let d = &snap.doc;
        let available = ui.available_size();
        let (response, painter) = ui.allocate_painter(available, Sense::click_and_drag());
        if response.hovered() {
            ui.input(|i| {
                let delta = i.smooth_scroll_delta.y;
                if delta != 0.0 {
                    self.zoom = (self.zoom * (delta * 0.003).exp()).clamp(1.0, 64.0);
                }
                if i.pointer.middle_down() {
                    self.pan += i.pointer.delta();
                }
            });
        }
        let size = Vec2::new(d.width as f32, d.height as f32) * self.zoom;
        let origin = (response.rect.center() - size / 2.0 + self.pan).round();
        let canvas = Rect::from_min_size(origin, size);
        self.last_canvas_rect = canvas;
        let zoom = self.zoom;
        let to_px = |p: Pos2| {
            [
                ((p.x - origin.x) / zoom).floor() as i32,
                ((p.y - origin.y) / zoom).floor() as i32,
            ]
        };
        let mouse = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.hover_pos()));
        let point = mouse.map(to_px);
        let inside = point.is_some_and(|p| {
            p[0] >= 0 && p[1] >= 0 && p[0] < d.width as i32 && p[1] < d.height as i32
        });
        // True press origin: scan this frame's raw events for the primary
        // press. `pointer.press_origin()` is already cleared when press and
        // release land in the same frame, and the latest pointer position is
        // the release point — both misreported rapid drags as 1x1 taps at
        // the wrong end. Fallbacks cover multi-frame drags (press_origin)
        // and backends without press events (latest position).
        let press_px = ui.input(|i| {
            i.raw
                .events
                .iter()
                .find_map(|e| match e {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } => Some(*pos),
                    _ => None,
                })
                .or_else(|| i.pointer.press_origin())
                .or_else(|| i.pointer.latest_pos())
                .map(to_px)
        });
        let press_inside = press_px.is_some_and(|p| {
            p[0] >= 0 && p[1] >= 0 && p[0] < d.width as i32 && p[1] < d.height as i32
        });
        let down = ui.input(|i| i.pointer.primary_down());
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let released = ui.input(|i| i.pointer.primary_released());
        if pressed && response.hovered() && press_inside && !self.playing {
            let p = press_px.unwrap();
            self.gesture_revision = snap.rev;
            if self.tool == Tool::Pick {
                if let Ok(pixels) = d.composite(self.frame) {
                    self.color = pixels[(p[1] as u32 * d.width + p[0] as u32) as usize];
                }
            } else if self.tool == Tool::Fill {
                self.apply_one(
                    snap.rev,
                    Command::Fill {
                        frame: self.frame,
                        layer: self.layer,
                        x: p[0],
                        y: p[1],
                        color: self.color,
                    },
                );
            } else {
                self.points = vec![p];
            }
        }
        if (down || released)
            && !self.points.is_empty()
            && let Some(p) = point
        {
            Self::push_point(&mut self.points, d.width as i32, d.height as i32, p);
        }
        let mut preview = None;
        if !self.points.is_empty() {
            if self.tool == Tool::Select {
                let a = self.points[0];
                let b = *self.points.last().unwrap();
                self.selection = Some(Region {
                    x: a[0].min(b[0]),
                    y: a[1].min(b[1]),
                    width: (a[0] - b[0]).unsigned_abs() + 1,
                    height: (a[1] - b[1]).unsigned_abs() + 1,
                });
            } else if let Some(c) = self.gesture() {
                if released {
                    let rev = self.gesture_revision;
                    self.mutate(rev, "Stroke applied", |s| {
                        s.editor.apply(std::slice::from_ref(&c), Some(rev))
                    });
                } else if (d.width as u64) * (d.height as u64) <= 1024 * 1024 {
                    // Live preview on a throwaway copy; skipped for huge canvases.
                    let mut e = Editor::preview(d.clone());
                    if e.apply(std::slice::from_ref(&c), None).is_ok() {
                        preview = Some(e.doc);
                    }
                }
            }
            if released {
                self.points.clear();
            }
        }
        // Bound checkerboard geometry to the visible canvas, including at extreme zoom/pan.
        let clipped = canvas.intersect(response.rect);
        let checker = (self.zoom * 4.0).max(8.0);
        if clipped.is_positive() {
            let nx = (clipped.width() / checker).ceil() as i32;
            let ny = (clipped.height() / checker).ceil() as i32;
            for y in 0..=ny {
                for x in 0..=nx {
                    let r = Rect::from_min_size(
                        clipped.min + Vec2::new(x as f32, y as f32) * checker,
                        Vec2::splat(checker),
                    )
                    .intersect(clipped);
                    painter.rect_filled(
                        r,
                        0.0,
                        if (x + y) % 2 == 0 {
                            Color32::from_rgb(43, 46, 58)
                        } else {
                            Color32::from_rgb(49, 52, 64)
                        },
                    );
                }
            }
        }
        let key = (snap.rev, self.frame, self.onion);
        if self.cache != key || preview.is_some() || self.cache.0 == u64::MAX {
            let source = preview.as_ref().unwrap_or(d);
            if let Ok(mut pixels) = source.composite(self.frame) {
                if self.onion && self.frame > 0 {
                    let prev = source.composite(self.frame - 1).unwrap();
                    for (p, old) in pixels.iter_mut().zip(prev) {
                        if p[3] == 0 && old[3] > 0 {
                            *p = [131, 201, 154, 70];
                        }
                    }
                }
                let bytes: Vec<u8> = pixels.into_iter().flatten().collect();
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [source.width as usize, source.height as usize],
                    &bytes,
                );
                if let Some(t) = &mut self.texture {
                    t.set(image, egui::TextureOptions::NEAREST);
                } else {
                    self.texture = Some(ui.ctx().load_texture(
                        "sprite",
                        image,
                        egui::TextureOptions::NEAREST,
                    ));
                }
            }
            self.cache = if preview.is_some() {
                (u64::MAX, 0, false)
            } else {
                key
            };
        }
        if let Some(t) = &self.texture {
            painter.image(
                t.id(),
                canvas,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            canvas,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 85, 103)),
            egui::StrokeKind::Outside,
        );
        if self.grid && self.zoom >= 6.0 {
            for x in 1..d.width {
                let x = origin.x + x as f32 * self.zoom;
                if x >= response.rect.left() && x <= response.rect.right() {
                    painter.line_segment(
                        [Pos2::new(x, canvas.top()), Pos2::new(x, canvas.bottom())],
                        Stroke::new(0.5_f32, Color32::from_black_alpha(70)),
                    );
                }
            }
            for y in 1..d.height {
                let y = origin.y + y as f32 * self.zoom;
                if y >= response.rect.top() && y <= response.rect.bottom() {
                    painter.line_segment(
                        [Pos2::new(canvas.left(), y), Pos2::new(canvas.right(), y)],
                        Stroke::new(0.5_f32, Color32::from_black_alpha(70)),
                    );
                }
            }
        }
        if let Some(r) = self.selection {
            let selected = Rect::from_min_size(
                origin + Vec2::new(r.x as f32, r.y as f32) * self.zoom,
                Vec2::new(r.width as f32, r.height as f32) * self.zoom,
            );
            painter.rect_stroke(
                selected,
                0.0,
                Stroke::new(1.5_f32, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        if inside && response.hovered() {
            let p = point.unwrap();
            let cursor = Rect::from_min_size(
                origin + Vec2::new(p[0] as f32, p[1] as f32) * self.zoom,
                Vec2::splat(self.zoom),
            );
            painter.rect_stroke(
                cursor,
                0.0,
                Stroke::new(1.0_f32, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
            response
                .clone()
                .on_hover_cursor(egui::CursorIcon::Crosshair);
            painter.text(
                response.rect.left_bottom() + Vec2::new(16.0, -16.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{}, {}", p[0], p[1]),
                egui::FontId::monospace(12.0),
                Color32::GRAY,
            );
        }
        painter.text(
            response.rect.left_top() + Vec2::splat(16.0),
            egui::Align2::LEFT_TOP,
            format!(
                "{} x {}    /    {}%",
                d.width,
                d.height,
                (self.zoom * 100.0) as u32
            ),
            egui::FontId::monospace(12.0),
            Color32::from_rgb(130, 137, 155),
        );
    }
    /// Filmstrip cell: cached full composite per (revision, frame); large cels
    /// render as a placeholder so repaint cost stays bounded.
    fn thumb(&mut self, snap: &Snap, i: usize) -> Option<Vec<Color>> {
        if snap.rev != self.thumb_rev {
            self.thumbs.clear();
            self.thumb_rev = snap.rev;
        }
        if (snap.doc.width as u64) * (snap.doc.height as u64) > THUMB_PIXELS as u64 {
            return None;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.thumbs.entry(i) {
            slot.insert(snap.doc.composite(i).ok()?);
        }
        self.thumbs.get(&i).cloned()
    }
}

// Compact document summary for the console button; the snapshot already
// holds everything, so no session lock is needed here.
impl Snap {
    fn summary(&self) -> String {
        serde_json::json!({ "name": self.doc.name, "width": self.doc.width, "height": self.doc.height,
            "revision": self.rev, "layers": self.doc.layers.len(), "frames": self.doc.frames.len(),
            "tags": self.doc.tags })
        .to_string()
    }
}

impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut snap = self.snapshot();
        self.frame = self.frame.min(snap.doc.frames.len() - 1);
        self.layer = self.layer.min(snap.doc.layers.len() - 1);
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && snap.dirty {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        self.shortcuts(ctx, &mut snap);
        if self.playing {
            let delay = Duration::from_millis(snap.doc.frames[self.frame].duration_ms as u64);
            if self.last_tick.elapsed() >= delay {
                self.frame = (self.frame + 1) % snap.doc.frames.len();
                self.last_tick = Instant::now();
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        egui::TopBottomPanel::top("header")
            .exact_height(55.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("DUST")
                            .size(23.0)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.add_space(18.0);
                    ui.menu_button("File", |ui| {
                        if ui.button("New project").clicked() {
                            self.request(snap.dirty, Pending::New);
                            ui.close();
                        }
                        if ui.button("Open project...").clicked() {
                            self.request(snap.dirty, Pending::Open);
                            ui.close();
                        }
                        if ui.button("Import PNG...").clicked() {
                            self.request(snap.dirty, Pending::Import);
                            ui.close();
                        }
                        if ui.button("Save    CmdS / Ctrl+S").clicked() {
                            self.save(false);
                            ui.close();
                        }
                        if ui.button("Save as...").clicked() {
                            self.save(true);
                            ui.close();
                        }
                    });
                    if ui.button("Undo").clicked() {
                        self.ui_undo(&mut snap);
                    }
                    if ui.button("Redo").clicked() {
                        self.ui_redo(&mut snap);
                    }
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "{}{}",
                            snap.doc.name,
                            if snap.dirty { " *" } else { "" }
                        ))
                        .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Export").clicked() {
                            self.export("sheet", self.frame, &snap.doc.name);
                        }
                        if ui
                            .selectable_label(self.show_console, "{ } Commands")
                            .clicked()
                        {
                            self.show_console = !self.show_console;
                        }
                        if ui.button("?").clicked() {
                            self.show_help = !self.show_help;
                        }
                    });
                });
            });
        egui::TopBottomPanel::bottom("status")
            .exact_height(28.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        if self.error {
                            Color32::from_rgb(240, 120, 130)
                        } else {
                            ACCENT
                        },
                        if self.error { "!" } else { "*" },
                    );
                    ui.label(&self.status);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.monospace(format!("rev {}", snap.rev));
                    });
                });
            });
        egui::TopBottomPanel::bottom("timeline")
            .resizable(true)
            .default_height(155.0)
            .min_height(120.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("ANIMATION").strong().color(ACCENT));
                    ui.separator();
                    if ui
                        .button(if self.playing { "Pause ||" } else { "Play >" })
                        .clicked()
                    {
                        self.playing = !self.playing;
                        self.last_tick = Instant::now();
                    }
                    if ui.button("+ Frame").clicked() {
                        self.ui_add_frame(&mut snap, None, 100);
                    }
                    if ui.button("Duplicate").clicked() {
                        let (src, dur) = (self.frame, snap.doc.frames[self.frame].duration_ms);
                        self.ui_add_frame(&mut snap, Some(src), dur);
                    }
                    if ui.button("Delete frame").clicked() {
                        self.ui_delete_frame(&mut snap);
                    }
                    // Frame reorder: content moves, positional tag ranges stay put.
                    if ui.button("< Move").clicked() && self.frame > 0 {
                        let from = self.frame;
                        self.apply_one(
                            snap.rev,
                            Command::MoveFrame {
                                frame: from,
                                to: from - 1,
                            },
                        );
                        self.frame -= 1;
                    }
                    if ui.button("Move >").clicked() && self.frame + 1 < snap.doc.frames.len() {
                        let from = self.frame;
                        self.apply_one(
                            snap.rev,
                            Command::MoveFrame {
                                frame: from,
                                to: from + 1,
                            },
                        );
                        self.frame += 1;
                    }
                    ui.checkbox(&mut self.onion, "Onion skin");
                    let mut duration = snap.doc.frames[self.frame].duration_ms;
                    if ui
                        .add(
                            egui::DragValue::new(&mut duration)
                                .range(10..=60000)
                                .suffix(" ms"),
                        )
                        .changed()
                    {
                        self.apply_one(
                            snap.rev,
                            Command::SetDuration {
                                frame: self.frame,
                                duration_ms: duration,
                            },
                        );
                    }
                });
                ui.add_space(8.0);
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for i in 0..snap.doc.frames.len() {
                            let (rect, response) =
                                ui.allocate_exact_size(Vec2::new(70.0, 65.0), Sense::click());
                            ui.painter().rect_filled(
                                rect,
                                5.0,
                                if i == self.frame {
                                    Color32::from_rgb(49, 70, 66)
                                } else {
                                    Color32::from_rgb(35, 39, 50)
                                },
                            );
                            ui.painter().rect_stroke(
                                rect,
                                5.0,
                                Stroke::new(
                                    1.0_f32,
                                    if i == self.frame {
                                        ACCENT
                                    } else {
                                        Color32::from_rgb(56, 60, 73)
                                    },
                                ),
                                egui::StrokeKind::Inside,
                            );
                            let d = &snap.doc;
                            let zoom = (40.0 / d.width.max(d.height) as f32).min(3.0);
                            if let Some(pixels) = self.thumb(&snap, i) {
                                for y in 0..d.height {
                                    for x in 0..d.width {
                                        let c = pixels[(y * d.width + x) as usize];
                                        if c[3] > 0 {
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(
                                                    rect.center_top()
                                                        + Vec2::new(
                                                            -(d.width as f32) * zoom / 2.0
                                                                + x as f32 * zoom,
                                                            5.0 + y as f32 * zoom,
                                                        ),
                                                    Vec2::splat(zoom),
                                                ),
                                                0.0,
                                                Color32::from_rgba_unmultiplied(
                                                    c[0], c[1], c[2], c[3],
                                                ),
                                            );
                                        }
                                    }
                                }
                            }
                            ui.painter().text(
                                rect.center_bottom() - Vec2::new(0.0, 5.0),
                                egui::Align2::CENTER_BOTTOM,
                                format!("{:02}", i + 1),
                                egui::FontId::monospace(11.0),
                                Color32::LIGHT_GRAY,
                            );
                            if response.clicked() {
                                self.frame = i;
                                self.playing = false;
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    for t in snap.doc.tags.clone() {
                        ui.colored_label(
                            ACCENT,
                            format!("{}  {}-{}", t.name, t.from + 1, t.to + 1),
                        );
                        if ui.small_button("x").clicked() {
                            let mut tags = snap.doc.tags.clone();
                            tags.retain(|x| x.name != t.name);
                            self.apply_one(snap.rev, Command::SetTags { tags });
                        }
                    }
                });
            });
        egui::SidePanel::left("tools")
            .exact_width(154.0)
            .show(ctx, |ui| {
                ui.add_space(14.0);
                ui.label(egui::RichText::new("TOOLBOX").small().color(Color32::GRAY));
                ui.add_space(9.0);
                for t in [
                    Tool::Pencil,
                    Tool::Eraser,
                    Tool::Fill,
                    Tool::Line,
                    Tool::Rect,
                    Tool::Ellipse,
                    Tool::Select,
                    Tool::Pick,
                ] {
                    if ui
                        .add_sized(
                            [132.0, 31.0],
                            egui::Button::new(t.label()).selected(t == self.tool),
                        )
                        .clicked()
                    {
                        self.tool = t;
                    }
                }
                ui.add_space(12.0);
                ui.separator();
                self.brush_row(ui);
                ui.checkbox(&mut self.filled, "Filled shapes");
                ui.add_space(8.0);
                ui.label("Symmetry");
                ui.checkbox(&mut self.mirror_x, "Horizontal");
                ui.checkbox(&mut self.mirror_y, "Vertical");
                ui.separator();
                ui.checkbox(&mut self.grid, "Pixel grid");
                if ui.button("Fit canvas").clicked() {
                    self.zoom = ((ctx.available_rect().width() - 450.0) / snap.doc.width as f32)
                        .min((ctx.available_rect().height() - 100.0) / snap.doc.height as f32)
                        .floor()
                        .clamp(1.0, 32.0);
                    self.pan = Vec2::ZERO;
                }
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("Scroll to zoom\nMiddle drag to pan\nSpace to play")
                        .small()
                        .color(Color32::GRAY),
                );
            });
        egui::SidePanel::right("inspector")
            .exact_width(250.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("COLOR & PALETTE")
                            .small()
                            .color(Color32::GRAY),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.color_edit_button_srgba_unmultiplied(&mut self.color);
                        ui.monospace(format!(
                            "#{:02X}{:02X}{:02X}",
                            self.color[0], self.color[1], self.color[2]
                        ));
                    });
                    ui.add(egui::Slider::new(&mut self.color[3], 0..=255).text("Alpha"));
                    ui.add_space(6.0);
                    let palette = snap.doc.palette.clone();
                    // 8 columns of 23px swatches + 5px gaps = 219px, inside
                    // the 250px inspector. The grid's default 40px minimum
                    // column width clipped the rightmost swatches.
                    egui::Grid::new("palette")
                        .min_col_width(23.0)
                        .spacing([5.0, 5.0])
                        .show(ui, |ui| {
                            for (i, c) in palette.iter().enumerate() {
                                let color = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
                                let (r, response) =
                                    ui.allocate_exact_size(Vec2::splat(23.0), Sense::click());
                                ui.painter().rect_filled(r, 3.0, color);
                                if Some(i) == self.palette_sel || c == &self.color {
                                    ui.painter().rect_stroke(
                                        r.expand(2.0),
                                        3.0,
                                        Stroke::new(1.0_f32, ACCENT),
                                        egui::StrokeKind::Outside,
                                    );
                                }
                                if response.clicked() {
                                    self.color = *c;
                                    self.palette_sel = Some(i);
                                }
                                if i % 8 == 7 {
                                    ui.end_row();
                                }
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("+ Swatch").clicked() {
                            let mut colors = palette.clone();
                            colors.push(self.color);
                            self.apply_one(snap.rev, Command::SetPalette { colors });
                        }
                        if ui.small_button("Set").clicked()
                            && let Some(i) = self.palette_sel
                        {
                            let mut colors = palette.clone();
                            colors[i] = self.color;
                            self.apply_one(snap.rev, Command::SetPalette { colors });
                        }
                        if ui.small_button("Delete").clicked()
                            && let Some(i) = self.palette_sel
                        {
                            let mut colors = palette.clone();
                            colors.remove(i);
                            self.palette_sel = None;
                            self.apply_one(snap.rev, Command::SetPalette { colors });
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("Replace in art").clicked()
                            && let Some(i) = self.palette_sel
                        {
                            let from = palette[i];
                            self.apply_one(
                                snap.rev,
                                Command::ReplaceColor {
                                    from,
                                    to: self.color,
                                },
                            );
                        }
                        if ui.small_button("From canvas").clicked() {
                            let mut colors: Vec<Color> = vec![];
                            'scan: for f in &snap.doc.frames {
                                for cel in &f.cels {
                                    for p in cel.iter() {
                                        if !colors.contains(p) {
                                            colors.push(*p);
                                            if colors.len() == 256 {
                                                break 'scan;
                                            }
                                        }
                                    }
                                }
                            }
                            self.apply_one(snap.rev, Command::SetPalette { colors });
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("Import GPL...").clicked()
                            && let Some(p) = rfd::FileDialog::new().pick_file()
                        {
                            let r = std::fs::read_to_string(&p)
                                .map_err(anyhow::Error::from)
                                .and_then(|t| io::parse_gpl(&t))
                                .map(|colors| Command::SetPalette { colors });
                            match r {
                                Ok(cmd) => self.apply_one(snap.rev, cmd),
                                Err(e) => self.report(Err(e), ""),
                            }
                        }
                        if ui.small_button("Export GPL").clicked() {
                            self.export("palette", self.frame, &snap.doc.name);
                        }
                    });
                    ui.add_space(14.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("LAYERS").small().color(Color32::GRAY));
                        if ui.small_button("+").clicked() {
                            let name = format!("Layer {}", snap.doc.layers.len() + 1);
                            self.ui_add_layer(&mut snap, name);
                        }
                    });
                    let layers = snap.doc.layers.clone();
                    for (i, l) in layers.iter().enumerate().rev() {
                        ui.horizontal(|ui| {
                            let mut visible = l.visible;
                            if ui.checkbox(&mut visible, "").changed() {
                                self.apply_one(
                                    snap.rev,
                                    Command::SetLayer {
                                        layer: i,
                                        name: None,
                                        visible: Some(visible),
                                        locked: None,
                                        opacity: None,
                                    },
                                );
                            }
                            if ui.selectable_label(self.layer == i, &l.name).clicked() {
                                self.layer = i;
                                self.rename_layer = l.name.clone();
                            }
                            if l.locked {
                                ui.label("[locked]");
                            }
                        });
                    }
                    let l = snap.doc.layers[self.layer].clone();
                    let mut opacity = l.opacity;
                    if ui
                        .add(egui::Slider::new(&mut opacity, 0..=255).text("Opacity"))
                        .changed()
                    {
                        self.apply_one(
                            snap.rev,
                            Command::SetLayer {
                                layer: self.layer,
                                name: None,
                                visible: None,
                                locked: None,
                                opacity: Some(opacity),
                            },
                        );
                    }
                    let mut locked = l.locked;
                    if ui.checkbox(&mut locked, "Lock layer").changed() {
                        self.apply_one(
                            snap.rev,
                            Command::SetLayer {
                                layer: self.layer,
                                name: None,
                                visible: None,
                                locked: Some(locked),
                                opacity: None,
                            },
                        );
                    }
                    self.layer_ops_row(ui, &mut snap);
                    ui.collapsing("Layer name", |ui| {
                        ui.text_edit_singleline(&mut self.rename_layer);
                        if ui.button("Rename").clicked() {
                            let name = self.rename_layer.clone();
                            self.apply_one(
                                snap.rev,
                                Command::SetLayer {
                                    layer: self.layer,
                                    name: Some(name),
                                    visible: None,
                                    locked: None,
                                    opacity: None,
                                },
                            );
                        }
                    });
                    ui.add_space(10.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new("CLIPBOARD")
                            .small()
                            .color(Color32::GRAY),
                    );
                    ui.label(match &self.clipboard {
                        Some(cb) => format!("{} x {} from {}, {}", cb.width, cb.height, cb.x, cb.y),
                        None => "Empty - select, then Copy".into(),
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("Copy").clicked() {
                            self.copy(&snap.doc);
                        }
                        if ui.small_button("Cut").clicked() {
                            self.copy(&snap.doc);
                            if self.clipboard.is_some() {
                                self.apply_one(
                                    snap.rev,
                                    Command::Clear {
                                        frame: self.frame,
                                        layer: self.layer,
                                        rect: self.selection,
                                    },
                                );
                            }
                        }
                        if ui.small_button("Paste").clicked() {
                            self.paste(snap.rev);
                        }
                    });
                    ui.label(
                        egui::RichText::new("TRANSFORM")
                            .small()
                            .color(Color32::GRAY),
                    );
                    let region = self.region(&snap.doc);
                    ui.horizontal(|ui| {
                        for (label, kind) in [
                            ("Flip H", Transform::FlipX),
                            ("Flip V", Transform::FlipY),
                            ("90deg", Transform::Rotate90),
                        ] {
                            if ui.button(label).clicked() {
                                self.apply_one(
                                    snap.rev,
                                    Command::Transform {
                                        frame: self.frame,
                                        layer: self.layer,
                                        rect: region,
                                        kind,
                                    },
                                );
                            }
                        }
                    });
                    if let Some(r) = self.selection {
                        ui.label(format!(
                            "Selection {} x {} at {}, {}",
                            r.width, r.height, r.x, r.y
                        ));
                        ui.horizontal(|ui| {
                            if ui.small_button("<").clicked() {
                                self.apply_one(
                                    snap.rev,
                                    Command::Blit {
                                        frame: self.frame,
                                        layer: self.layer,
                                        rect: r,
                                        x: r.x - 1,
                                        y: r.y,
                                        cut: true,
                                    },
                                );
                                self.selection = Some(Region { x: r.x - 1, ..r });
                            }
                            if ui.small_button(">").clicked() {
                                self.apply_one(
                                    snap.rev,
                                    Command::Blit {
                                        frame: self.frame,
                                        layer: self.layer,
                                        rect: r,
                                        x: r.x + 1,
                                        y: r.y,
                                        cut: true,
                                    },
                                );
                                self.selection = Some(Region { x: r.x + 1, ..r });
                            }
                            if ui.small_button("Deselect").clicked() {
                                self.selection = None;
                            }
                        });
                    }
                    ui.collapsing("Canvas size", |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.new_size[0]).range(1..=4096));
                            ui.label("x");
                            ui.add(egui::DragValue::new(&mut self.new_size[1]).range(1..=4096));
                        });
                        if ui.button("Resize canvas").clicked() {
                            self.apply_one(
                                snap.rev,
                                Command::Resize {
                                    width: self.new_size[0],
                                    height: self.new_size[1],
                                    scale: false,
                                },
                            );
                        }
                        if ui.button("Scale nearest-neighbor").clicked() {
                            self.apply_one(
                                snap.rev,
                                Command::Resize {
                                    width: self.new_size[0],
                                    height: self.new_size[1],
                                    scale: true,
                                },
                            );
                        }
                    });
                    ui.collapsing("Animation tags", |ui| {
                        ui.text_edit_singleline(&mut self.tag_name);
                        ui.horizontal(|ui| {
                            ui.label("Frames (1-based)");
                            ui.add(
                                egui::DragValue::new(&mut self.tag_from)
                                    .range(1..=snap.doc.frames.len()),
                            );
                            ui.add(
                                egui::DragValue::new(&mut self.tag_to)
                                    .range(1..=snap.doc.frames.len()),
                            );
                        });
                        if ui.button("Add / update tag").clicked() {
                            let mut tags = snap.doc.tags.clone();
                            tags.retain(|t| t.name != self.tag_name);
                            tags.push(crate::engine::Tag {
                                name: self.tag_name.clone(),
                                from: self.tag_from.saturating_sub(1),
                                to: self.tag_to.saturating_sub(1),
                            });
                            self.apply_one(snap.rev, Command::SetTags { tags });
                        }
                        ui.label(
                            "Tags name positional ranges; moving a frame leaves ranges unchanged.",
                        );
                    });
                    ui.collapsing("Export settings", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.export_columns)
                                .range(1..=1024)
                                .prefix("Columns "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut self.export_padding)
                                .range(0..=64)
                                .prefix("Padding "),
                        );
                        if ui.button("Sprite sheet + JSON").clicked() {
                            self.export("sheet", self.frame, &snap.doc.name);
                        }
                        if ui.button("Current frame PNG").clicked() {
                            self.export("png", self.frame, &snap.doc.name);
                        }
                        if ui.button("Animated GIF").clicked() {
                            self.export("gif", self.frame, &snap.doc.name);
                        }
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::from_rgb(24, 27, 36)))
            .show(ctx, |ui| self.canvas(ui, &snap));
        if self.show_console {
            egui::Window::new("Agent command console")
                .default_width(630.0)
                .show(ctx, |ui| {
                    ui.label("Paste an array of edit commands. One batch = one undo step.");
                    ui.label(format!(
                        "Current revision: {} - frame {} - layer {} (zero-based)",
                        snap.rev, self.frame, self.layer
                    ));
                    ui.add(
                        egui::TextEdit::multiline(&mut self.console)
                            .code_editor()
                            .desired_rows(14)
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Apply atomic batch").clicked() {
                            // Human-pasted batch: validated against the
                            // revision shown in this window, like toolbar
                            // commands, so stale indices fail loudly.
                            let observed = snap.rev;
                            let r = serde_json::from_str::<Vec<Command>>(&self.console)
                                .map_err(anyhow::Error::from)
                                .and_then(|cmds| {
                                    let shared = self.shared.clone();
                                    let mut s = shared.lock().unwrap();
                                    if s.editor.revision != observed {
                                        return Err(anyhow::anyhow!(
                                            "revision conflict: console acted on revision {observed}, document is at {}",
                                            s.editor.revision
                                        ));
                                    }
                                    s.editor.apply(&cmds, Some(observed))
                                });
                            self.report(r, "Agent batch applied");
                            // Batches may restructure layers/frames.
                            self.resync(&mut snap);
                        }
                        if ui.button("Copy document info").clicked() {
                            ctx.copy_text(snap.summary());
                        }
                        if ui.button("Close").clicked() {
                            self.show_console = false;
                        }
                    });
                });
        }
        if self.show_new {
            egui::Window::new("New project")
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut self.new_name);
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut self.new_size[0]).range(1..=4096));
                        ui.label("x");
                        ui.add(egui::DragValue::new(&mut self.new_size[1]).range(1..=4096));
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Create").clicked() {
                            let name = self.new_name.clone();
                            let size = self.new_size;
                            self.mutate(snap.rev, "Created project", |s| {
                                Document::new(name.clone(), size[0], size[1])
                                    .and_then(|d| s.replace(d))
                            });
                            self.show_new = false;
                            self.reset_view();
                        }
                        if ui.button("Cancel").clicked() {
                            self.show_new = false;
                        }
                    });
                });
        }
        let mut action = None;
        if self.pending.is_some() {
            egui::Window::new("Save your changes?")
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("This project has unsaved edits.");
                    ui.horizontal(|ui| {
                        if ui.button("Save and continue").clicked() && self.save(false) {
                            action = self.pending.take();
                        }
                        if ui.button("Discard and continue").clicked() {
                            action = self.pending.take();
                        }
                        if ui.button("Cancel").clicked() {
                            self.pending = None;
                        }
                    });
                });
        }
        if self.show_help {
            egui::Window::new("Welcome to Dust").open(&mut self.show_help).show(ctx, |ui| {
                ui.heading("A pixel studio with an agent API");
                ui.label("B pencil - E eraser - G fill - L line - R rectangle - O ellipse\nM selection - I eyedropper - Delete clear - Escape deselect\nCmd/Ctrl+Z undo - Shift+Cmd/Ctrl+Z redo - Cmd/Ctrl+S save - Cmd/Ctrl+X cut\nScroll zoom - Middle drag pan - Space play - Arrows frame");
                ui.separator();
                ui.label("Connect an MCP client to: dust --workspace /path studio --mcp\nThe agent and this window share one live document.\nUse the Commands panel to paste and apply JSON batches.");
            });
        }
        if let Some(p) = action {
            self.perform(p);
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

pub fn run(shared: Shared) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Dust - Pixel Studio")
            .with_inner_size([1280.0, 850.0])
            .with_min_inner_size([960.0, 650.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Dust",
        options,
        Box::new(move |cc| {
            let mut style = (*cc.egui_ctx.style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.panel_fill = Color32::from_rgb(30, 33, 43);
            style.visuals.window_fill = Color32::from_rgb(30, 33, 43);
            style.visuals.selection.bg_fill = Color32::from_rgb(55, 84, 72);
            style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
            style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(42, 46, 59);
            style.spacing.item_spacing = Vec2::new(8.0, 7.0);
            style.spacing.button_padding = Vec2::new(10.0, 6.0);
            cc.egui_ctx.set_style(style);
            // Pin dark explicitly: following the OS theme turned panels
            // light on some systems despite the dark spec.
            cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
            Ok(Box::new(Studio::new(shared)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    pub(super) fn harness(width: u32, height: u32) -> (Studio, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().unwrap();
        let doc = Document::new("t".into(), width, height).unwrap();
        let session = Session::new(dir.path(), doc).unwrap();
        (Studio::new(Arc::new(Mutex::new(session))), dir)
    }

    fn add_layer(studio: &mut Studio, snap: &mut Snap, name: &str) {
        studio.ui_add_layer(snap, name.into());
    }

    #[test]
    fn copy_then_add_layer_stays_indexable() {
        // Exact repro of the native crash: select, Copy, Layers "+".
        // The stale snapshot had 1 layer while the view pointed at index 1.
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        studio.selection = Some(Region {
            x: 1,
            y: 1,
            width: 3,
            height: 3,
        });
        let doc = snap.doc.clone();
        studio.copy(&doc);
        assert!(studio.clipboard.is_some());
        add_layer(&mut studio, &mut snap, "L2");
        assert_eq!(snap.doc.layers.len(), 2);
        // Must not panic: indices always match the rendered snapshot.
        let _ = snap.doc.layers[studio.layer].clone();
        assert_eq!(studio.layer, 1);
    }

    #[test]
    fn delete_layer_clamps_view_index() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        add_layer(&mut studio, &mut snap, "L2");
        studio.layer = 1;
        studio.ui_delete_layer(&mut snap);
        assert_eq!(snap.doc.layers.len(), 1);
        let _ = snap.doc.layers[studio.layer].clone();
        assert_eq!(studio.layer, 0);
    }

    #[test]
    fn failed_delete_keeps_valid_view() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        studio.ui_delete_layer(&mut snap); // only layer: engine rejects
        assert!(studio.status.contains("cannot delete"));
        let _ = snap.doc.layers[studio.layer].clone();
    }

    #[test]
    fn duplicate_frame_then_duration_index_is_valid() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        studio.ui_add_frame(&mut snap, Some(0), 100);
        assert_eq!(snap.doc.frames.len(), 2);
        assert_eq!(studio.frame, 1);
        // The timeline reads the duration for this index every frame.
        let _ = snap.doc.frames[studio.frame].duration_ms;
    }

    #[test]
    fn delete_frame_clamps_view_index() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        studio.ui_add_frame(&mut snap, None, 100);
        studio.frame = 1;
        studio.ui_delete_frame(&mut snap);
        assert_eq!(snap.doc.frames.len(), 1);
        let _ = snap.doc.frames[studio.frame].duration_ms;
        assert_eq!(studio.frame, 0);
    }

    #[test]
    fn merge_down_updates_view() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        add_layer(&mut studio, &mut snap, "L2");
        studio.layer = 1;
        studio.ui_merge_down(&mut snap);
        assert_eq!(snap.doc.layers.len(), 1);
        let _ = snap.doc.layers[studio.layer].clone();
        assert_eq!(studio.layer, 0);
    }

    #[test]
    fn undo_redo_after_structural_change_resyncs() {
        let (mut studio, _dir) = harness(8, 8);
        let mut snap = studio.snapshot();
        add_layer(&mut studio, &mut snap, "L2");
        studio.ui_undo(&mut snap);
        assert_eq!(snap.doc.layers.len(), 1);
        let _ = snap.doc.layers[studio.layer].clone();
        studio.ui_redo(&mut snap);
        assert_eq!(snap.doc.layers.len(), 2);
        let _ = snap.doc.layers[studio.layer].clone();
    }

    #[test]
    fn gesture_records_release_endpoint() {
        // A quick press-drag-release with no mid-gesture render must keep
        // the final pointer position instead of collapsing to a 1x1 tap.
        let mut points = vec![[8, 8]];
        Studio::push_point(&mut points, 32, 32, [15, 15]);
        assert_eq!(points, vec![[8, 8], [15, 15]]);
        // Endpoints clamp to the canvas and duplicates are ignored.
        Studio::push_point(&mut points, 8, 8, [99, 99]);
        assert_eq!(points.last(), Some(&[7, 7]));
        Studio::push_point(&mut points, 8, 8, [7, 7]);
        assert_eq!(points.len(), 3);
    }

    #[test]
    fn dirty_close_request_defers_and_cancel_preserves() {
        let (mut studio, _dir) = harness(8, 8);
        // Make dirty via an agent edit.
        let rev = studio.shared.lock().unwrap().editor.revision;
        studio
            .shared
            .lock()
            .unwrap()
            .editor
            .apply(
                &[crate::engine::Command::Stroke {
                    frame: 0,
                    layer: 0,
                    points: vec![[1, 1]],
                    color: [9, 9, 9, 255],
                    size: 1,
                    mirror_x: false,
                    mirror_y: false,
                }],
                Some(rev),
            )
            .unwrap();
        assert!(studio.snapshot().dirty);
        studio.request(true, Pending::Close);
        assert!(!studio.allow_close);
        assert!(matches!(studio.pending, Some(Pending::Close)));
        // Cancel branch: pending cleared, still not allowed to close.
        studio.pending = None;
        assert!(!studio.allow_close);
        assert!(studio.pending.is_none());
    }

    #[test]
    fn clean_close_allows_immediately() {
        let (mut studio, dir) = harness(8, 8);
        let clean_path = dir.path().join("clean.dust");
        studio.shared.lock().unwrap().save(&clean_path).unwrap();
        assert!(!studio.snapshot().dirty);
        studio.request(false, Pending::Close);
        assert!(studio.allow_close);
        assert!(studio.pending.is_none());
    }

    #[test]
    fn discard_close_allows() {
        let (mut studio, _dir) = harness(8, 8);
        studio.pending = Some(Pending::Close);
        // Discard branch: take pending and perform it.
        let action = studio.pending.take();
        if let Some(p) = action {
            studio.perform(p);
        }
        assert!(studio.allow_close);
        assert!(studio.pending.is_none());
    }

    #[test]
    fn save_failure_keeps_close_pending() {
        let (mut studio, dir) = harness(8, 8);
        // Point the session at a directory so save(false) must fail.
        let dir_path = dir.path().to_path_buf();
        {
            let mut s = studio.shared.lock().unwrap();
            s.path = Some(dir_path);
        }
        // Dirty it.
        let rev = studio.shared.lock().unwrap().editor.revision;
        studio
            .shared
            .lock()
            .unwrap()
            .editor
            .apply(
                &[crate::engine::Command::Stroke {
                    frame: 0,
                    layer: 0,
                    points: vec![[2, 2]],
                    color: [9, 9, 9, 255],
                    size: 1,
                    mirror_x: false,
                    mirror_y: false,
                }],
                Some(rev),
            )
            .unwrap();
        studio.pending = Some(Pending::Close);
        assert!(!studio.save(false), "save to a directory must fail");
        // Save-and-continue branch requires save ok; failure keeps pending.
        assert!(!studio.allow_close);
        assert!(matches!(studio.pending, Some(Pending::Close)));
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    fn screen(w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(w, h))
    }

    fn frame(
        screen: egui::Rect,
        modifiers: egui::Modifiers,
        events: Vec<egui::Event>,
    ) -> egui::RawInput {
        // Real backends report held modifiers both on RawInput and on each
        // key event; input dispatch reads `i.modifiers`, so set both.
        egui::RawInput {
            screen_rect: Some(screen),
            focused: true,
            modifiers,
            events,
            ..Default::default()
        }
    }

    fn press(p: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn release(p: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    const CMD: egui::Modifiers = egui::Modifiers {
        alt: false,
        ctrl: false,
        shift: false,
        mac_cmd: true,
        command: true,
    };

    fn layout_canvas(studio: &mut Studio, ctx: &egui::Context, screen: egui::Rect, snap: &Snap) {
        let _ = ctx.run(frame(screen, egui::Modifiers::NONE, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.canvas(ui, snap));
        });
    }

    /// Pixel-center screen position for the last laid-out canvas.
    fn at(studio: &Studio, px: i32, py: i32) -> egui::Pos2 {
        studio.last_canvas_rect.min
            + egui::Vec2::new(
                px as f32 * studio.zoom + studio.zoom / 2.0,
                py as f32 * studio.zoom + studio.zoom / 2.0,
            )
    }

    #[test]
    fn one_frame_drag_uses_press_origin() {
        // Native repro: press at pixel (8,8), move to (15,15), release —
        // all inside ONE egui frame. Must select 8,8..15,15, not 1x1.
        let (mut studio, _dir) = super::tests::harness(32, 32);
        studio.tool = Tool::Select;
        let snap = studio.snapshot();
        let ctx = egui::Context::default();
        let screen = screen(1280.0, 850.0);
        layout_canvas(&mut studio, &ctx, screen, &snap);
        assert!(studio.last_canvas_rect.is_positive());
        let (a, b) = (at(&studio, 8, 8), at(&studio, 15, 15));
        let _ = ctx.run(
            frame(
                screen,
                egui::Modifiers::NONE,
                vec![press(a), egui::Event::PointerMoved(b), release(b)],
            ),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| studio.canvas(ui, &snap));
            },
        );
        assert_eq!(
            studio.selection,
            Some(Region {
                x: 8,
                y: 8,
                width: 8,
                height: 8
            })
        );
    }

    #[test]
    fn one_frame_line_uses_press_origin_and_release_endpoint() {
        // Same-frame press at (2,2) and release at (5,5) with no move
        // events must still paint a line through both endpoints.
        let (mut studio, _dir) = super::tests::harness(32, 32);
        studio.tool = Tool::Line;
        studio.color = [200, 10, 10, 255];
        let snap = studio.snapshot();
        let ctx = egui::Context::default();
        let screen = screen(1280.0, 850.0);
        layout_canvas(&mut studio, &ctx, screen, &snap);
        let (a, b) = (at(&studio, 2, 2), at(&studio, 5, 5));
        let _ = ctx.run(
            frame(screen, egui::Modifiers::NONE, vec![press(a), release(b)]),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| studio.canvas(ui, &snap));
            },
        );
        assert!(studio.points.is_empty());
        let s = studio.shared.lock().unwrap();
        let cel = &s.editor.doc.frames[0].cels[0];
        assert_eq!(cel[2 * 32 + 2], [200, 10, 10, 255]);
        assert_eq!(cel[5 * 32 + 5], [200, 10, 10, 255]);
    }

    fn dirty_harness() -> (Studio, tempfile::TempDir, std::path::PathBuf) {
        let (studio, dir) = super::tests::harness(16, 16);
        let path = dir.path().join("t.dust");
        studio.shared.lock().unwrap().save(&path).unwrap();
        {
            let mut s = studio.shared.lock().unwrap();
            let rev = s.editor.revision;
            s.editor
                .apply(
                    &[Command::Stroke {
                        frame: 0,
                        layer: 0,
                        points: vec![[1, 1]],
                        color: [1, 1, 1, 255],
                        size: 1,
                        mirror_x: false,
                        mirror_y: false,
                    }],
                    Some(rev),
                )
                .unwrap();
        }
        (studio, dir, path)
    }

    #[test]
    fn save_shortcut_dispatches_with_existing_path() {
        let (mut studio, _dir, _path) = dirty_harness();
        let mut snap = studio.snapshot();
        assert!(snap.dirty);
        let ctx = egui::Context::default();
        let _ = ctx.run(
            frame(screen(1280.0, 850.0), CMD, vec![key(egui::Key::S, CMD)]),
            |ctx| {
                studio.shortcuts(ctx, &mut snap);
            },
        );
        assert!(!studio.error, "{}", studio.status);
        assert!(!studio.snapshot().dirty);
    }

    #[test]
    fn save_shortcut_works_with_text_focus_but_tools_do_not() {
        let (mut studio, _dir, _path) = dirty_harness();
        let ctx = egui::Context::default();
        let screen = screen(1280.0, 850.0);
        let id = egui::Id::new("focus-probe");
        let mut text = String::new();
        let _ = ctx.run(frame(screen, egui::Modifiers::NONE, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
            });
            ctx.memory_mut(|m| m.request_focus(id));
        });
        assert!(ctx.wants_keyboard_input());
        // Cmd+S and Space in one frame, mirroring update() order.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                screen,
                CMD,
                vec![
                    key(egui::Key::S, CMD),
                    key(egui::Key::Space, egui::Modifiers::NONE),
                ],
            ),
            |ctx| {
                studio.shortcuts(ctx, &mut snap);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                });
            },
        );
        assert!(
            !studio.snapshot().dirty,
            "global save must dispatch under text focus"
        );
        assert!(
            !studio.playing,
            "Space must not toggle playback while typing"
        );
    }

    const CTRL_ONLY: egui::Modifiers = egui::Modifiers {
        alt: false,
        ctrl: true,
        shift: false,
        mac_cmd: false,
        command: false,
    };
    const CMD_SHIFT: egui::Modifiers = egui::Modifiers {
        alt: false,
        ctrl: false,
        shift: true,
        mac_cmd: true,
        command: true,
    };
    const CTRL_SHIFT: egui::Modifiers = egui::Modifiers {
        alt: false,
        ctrl: true,
        shift: true,
        mac_cmd: false,
        command: false,
    };

    fn paint_pixel(studio: &mut Studio, x: i32, y: i32, color: [u8; 4]) {
        let rev = studio.shared.lock().unwrap().editor.revision;
        studio
            .shared
            .lock()
            .unwrap()
            .editor
            .apply(
                &[crate::engine::Command::Stroke {
                    frame: 0,
                    layer: 0,
                    points: vec![[x, y]],
                    color,
                    size: 1,
                    mirror_x: false,
                    mirror_y: false,
                }],
                Some(rev),
            )
            .unwrap();
    }

    fn pixel_at(studio: &Studio, x: i32, y: i32) -> [u8; 4] {
        let s = studio.shared.lock().unwrap();
        let cel = &s.editor.doc.frames[0].cels[0];
        let w = s.editor.doc.width as i32;
        cel[(y * w + x) as usize]
    }

    #[test]
    fn undo_redo_desync_frame_none_still_dispatches() {
        // Failing-before repro: frame-end modifiers NONE with a per-event
        // Cmd+Z (coalesced Ctrl release / winit focus-clear). Old split
        // `i.modifiers.command + key_pressed` missed this; consume_key hits.
        let (mut studio, _dir) = super::tests::harness(8, 8);
        paint_pixel(&mut studio, 2, 3, [200, 10, 10, 255]);
        assert_eq!(pixel_at(&studio, 2, 3), [200, 10, 10, 255]);
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        // Desynced undo (Cmd).
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::Z, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(studio.status, "Undone");
        assert_eq!(pixel_at(&studio, 2, 3), [0, 0, 0, 0]);
        // Desynced redo via Cmd+Shift+Z (most-specific first, single consume).
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::Z, CMD_SHIFT)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(studio.status, "Redone");
        assert_eq!(pixel_at(&studio, 2, 3), [200, 10, 10, 255]);
        // Normal held-modifier frame still works (no regression).
        let mut snap = studio.snapshot();
        let _ = ctx.run(frame(scr, CMD, vec![key(egui::Key::Z, CMD)]), |ctx| {
            studio.shortcuts(ctx, &mut snap)
        });
        assert_eq!(pixel_at(&studio, 2, 3), [0, 0, 0, 0]);
    }

    #[test]
    fn redo_ctrl_y_and_ctrl_undo_desync() {
        let (mut studio, _dir) = super::tests::harness(8, 8);
        paint_pixel(&mut studio, 1, 1, [9, 9, 200, 255]);
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        // Pure-Ctrl undo with frame-end NONE (Linux/automation style).
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::Z, CTRL_ONLY)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert_eq!(pixel_at(&studio, 1, 1), [0, 0, 0, 0]);
        // Ctrl+Y redo (Windows convention) with frame-end NONE.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::Y, CTRL_ONLY)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(pixel_at(&studio, 1, 1), [9, 9, 200, 255]);
        // Redo must not also trigger undo: exactly one status, pixel back.
        assert_eq!(studio.status, "Redone");
    }

    #[test]
    fn copy_cut_paste_desync_pixels_and_immutable_clipboard() {
        let (mut studio, _dir) = super::tests::harness(8, 8);
        paint_pixel(&mut studio, 2, 2, [200, 10, 10, 255]);
        studio.selection = Some(crate::engine::Region {
            x: 2,
            y: 2,
            width: 1,
            height: 1,
        });
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        // Desynced Cmd+C.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::C, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        let cb = studio.clipboard.clone().expect("clipboard must be set");
        assert_eq!(cb.pixels, vec![[200, 10, 10, 255]]);
        // Mutate the source: clipboard must stay immutable.
        paint_pixel(&mut studio, 2, 2, [10, 200, 10, 255]);
        assert_eq!(
            studio.clipboard.clone().unwrap().pixels,
            vec![[200, 10, 10, 255]]
        );
        // Paste at a new origin via desynced Cmd+V.
        studio.selection = Some(crate::engine::Region {
            x: 5,
            y: 5,
            width: 1,
            height: 1,
        });
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::V, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(pixel_at(&studio, 5, 5), [200, 10, 10, 255]);
        // Cut via desynced Cmd+X clears the source cell.
        studio.selection = Some(crate::engine::Region {
            x: 5,
            y: 5,
            width: 1,
            height: 1,
        });
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::X, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert_eq!(pixel_at(&studio, 5, 5), [0, 0, 0, 0]);
        assert!(studio.clipboard.is_some());
    }

    #[test]
    fn save_desync_global_even_with_text_focus() {
        let (mut studio, _dir, _path) = dirty_harness();
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        let id = egui::Id::new("focus-probe-save-desync");
        let mut text = String::new();
        let _ = ctx.run(frame(scr, egui::Modifiers::NONE, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
            });
            ctx.memory_mut(|m| m.request_focus(id));
        });
        assert!(ctx.wants_keyboard_input());
        // Frame-end NONE + Cmd+S event: must save despite desync + focus.
        let mut snap = studio.snapshot();
        assert!(snap.dirty);
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::S, CMD)]),
            |ctx| {
                studio.shortcuts(ctx, &mut snap);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                });
            },
        );
        assert!(!studio.error, "{}", studio.status);
        assert!(!studio.snapshot().dirty);
    }

    #[test]
    fn modified_keys_never_fire_plain_tools_or_space() {
        let (mut studio, _dir) = super::tests::harness(8, 8);
        studio.tool = Tool::Pencil;
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        // Cmd+E with frame-end NONE must NOT select Eraser.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::E, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(studio.tool == Tool::Pencil);
        // Cmd+Space with frame-end NONE must NOT toggle playback.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::Space, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.playing);
        // Plain unmodified keys still work in the same harness.
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::E, egui::Modifiers::NONE)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(studio.tool == Tool::Eraser);
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::Space, egui::Modifiers::NONE)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(studio.playing);
    }

    #[test]
    fn open_and_saveas_route_without_dialog_hang() {
        // SaveAs via desynced Cmd+Shift+S with an injected path.
        let (mut studio, dir, _path) = dirty_harness();
        let save_as = dir.path().join("as.dust");
        studio.test_save_as_pick = Some(save_as.clone());
        let ctx = egui::Context::default();
        let scr = screen(1280.0, 850.0);
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::S, CMD_SHIFT)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert!(save_as.exists(), "injected SaveAs path must be written");
        // Open a different project via desynced Cmd+O with injected pick.
        let other_path = dir.path().join("other.dust");
        {
            let other = crate::engine::Document::new("other".into(), 8, 8).unwrap();
            crate::io::save(&other_path, &other, 0, None).unwrap();
        }
        // Clean first so Open performs immediately (dirty prompt covered below).
        assert!(!studio.snapshot().dirty);
        studio.test_open_pick = Some(other_path.clone());
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(scr, egui::Modifiers::NONE, vec![key(egui::Key::O, CMD)]),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(studio.shared.lock().unwrap().editor.doc.name, "other");
        // Dirty Open defers to pending (dirty prompt preserved, no dialog).
        paint_pixel(&mut studio, 0, 0, [5, 5, 5, 255]);
        assert!(studio.snapshot().dirty);
        studio.test_open_pick = Some(other_path);
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::O, CTRL_ONLY)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(matches!(studio.pending, Some(Pending::Open)));
        // Ctrl+Shift+S SaveAs variant also routes without hang.
        let save_as2 = dir.path().join("as2.dust");
        studio.test_save_as_pick = Some(save_as2.clone());
        let mut snap = studio.snapshot();
        let _ = ctx.run(
            frame(
                scr,
                egui::Modifiers::NONE,
                vec![key(egui::Key::S, CTRL_SHIFT)],
            ),
            |ctx| studio.shortcuts(ctx, &mut snap),
        );
        assert!(save_as2.exists());
    }

    #[test]
    fn layer_ops_row_fits_narrow_inspector() {
        // At the declared 960px minimum the Up/Down/Merge/Delete row must
        // wrap inside the 250px inspector instead of clipping Delete.
        let (mut studio, _dir) = super::tests::harness(8, 8);
        let mut snap = studio.snapshot();
        studio.ui_add_layer(&mut snap, "L2".to_string());
        let ctx = egui::Context::default();
        let (mut avail, mut used) = (0.0, 0.0);
        let _ = ctx.run(
            frame(screen(960.0, 650.0), egui::Modifiers::NONE, vec![]),
            |ctx| {
                egui::SidePanel::right("t-inspector")
                    .exact_width(250.0)
                    .show(ctx, |ui| {
                        avail = ui.available_width();
                        studio.layer_ops_row(ui, &mut snap);
                        used = ui.min_rect().width();
                    });
            },
        );
        assert!(
            used <= avail + 0.5,
            "layer row overflows: used {used} > avail {avail}"
        );
    }

    #[test]
    fn brush_row_fits_narrow_toolbox() {
        let (mut studio, _dir) = super::tests::harness(8, 8);
        let ctx = egui::Context::default();
        let (mut avail, mut used) = (0.0, 0.0);
        let _ = ctx.run(
            frame(screen(960.0, 650.0), egui::Modifiers::NONE, vec![]),
            |ctx| {
                egui::SidePanel::left("t-tools")
                    .exact_width(154.0)
                    .show(ctx, |ui| {
                        avail = ui.available_width();
                        studio.brush_row(ui);
                        used = ui.min_rect().width();
                    });
            },
        );
        assert!(
            used <= avail + 0.5,
            "brush row overflows: used {used} > avail {avail}"
        );
    }
}
