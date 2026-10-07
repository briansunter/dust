use crate::{
    asset::{self, ComposeArgs, PatchArgs, PreviewOpts, PreviewRender},
    engine::{Command, Document, Editor, Region},
    io::{self, FileStamp},
};
use anyhow::{Result, bail, ensure};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub struct Session {
    pub editor: Editor,
    pub root: PathBuf,
    pub path: Option<PathBuf>,
    pub stamp: Option<FileStamp>,
    pub saved_revision: Option<u64>,
}
pub type Shared = Arc<Mutex<Session>>;
impl Session {
    pub fn new(root: &Path, doc: Document) -> Result<Self> {
        Ok(Self {
            editor: Editor::new(doc)?,
            root: root.canonicalize()?,
            path: None,
            stamp: None,
            saved_revision: None,
        })
    }
    pub fn dirty(&self) -> bool {
        self.saved_revision != Some(self.editor.revision)
    }
    pub fn open(&mut self, path: &Path) -> Result<()> {
        let (doc, stamp) = io::load(path)?;
        self.replace(doc)?;
        self.path = Some(path.to_path_buf());
        self.stamp = Some(stamp);
        self.saved_revision = Some(self.editor.revision);
        Ok(())
    }
    pub fn replace(&mut self, doc: Document) -> Result<()> {
        doc.validate()?;
        let revision = self.editor.revision + 1;
        self.editor = Editor::new(doc)?;
        self.editor.revision = revision;
        self.path = None;
        self.stamp = None;
        self.saved_revision = None;
        Ok(())
    }
    pub fn save(&mut self, path: &Path) -> Result<()> {
        let expected = if self.path.as_deref() == Some(path) {
            self.stamp.as_ref()
        } else {
            None
        };
        let stamp = io::save(path, &self.editor.doc, self.editor.revision, expected)?;
        self.path = Some(path.to_owned());
        self.stamp = Some(stamp);
        self.saved_revision = Some(self.editor.revision);
        Ok(())
    }
    pub fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        match name {
            "document_new" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Untitled");
                let w = number(&args, "width")?;
                let h = number(&args, "height")?;
                self.replace(Document::new(
                    name.into(),
                    u32::try_from(w)?,
                    u32::try_from(h)?,
                )?)?;
            }
            "document_info" => {}
            "document_open" => {
                let p = io::workspace_path(&self.root, string(&args, "path")?)?;
                self.open(&p)?;
            }
            "document_save" => {
                let p = io::workspace_path(&self.root, string(&args, "path")?)?;
                self.save(&p)?;
            }
            "edit" => {
                let commands: Vec<Command> = serde_json::from_value(
                    args.get("commands")
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("commands required"))?,
                )?;
                let expected = args
                    .get("expected_revision")
                    .ok_or_else(|| {
                        anyhow::anyhow!("expected_revision is required; read document_info first")
                    })?
                    .as_u64()
                    .ok_or_else(|| anyhow::anyhow!("expected_revision must be an integer"))?;
                self.editor.apply(&commands, Some(expected))?;
            }
            "undo" => self.editor.undo()?,
            "redo" => self.editor.redo()?,
            "pixels" => {
                let f = number(&args, "frame")? as usize;
                let d = &self.editor.doc;
                let r: Region = if let Some(v) = args.get("rect") {
                    serde_json::from_value(v.clone())?
                } else {
                    Region {
                        x: 0,
                        y: 0,
                        width: d.width,
                        height: d.height,
                    }
                };
                ensure!(
                    r.width > 0 && r.height > 0 && r.width as u64 * r.height as u64 <= 65536,
                    "pixel reads limited to 65536 pixels; use a region or preview"
                );
                ensure!(
                    r.x >= 0
                        && r.y >= 0
                        && r.x as u64 + r.width as u64 <= d.width as u64
                        && r.y as u64 + r.height as u64 <= d.height as u64,
                    "region outside canvas"
                );
                let pixels = if let Some(l) = args.get("layer") {
                    d.frames
                        .get(f)
                        .and_then(|f| f.cels.get(l.as_u64()? as usize))
                        .ok_or_else(|| anyhow::anyhow!("invalid frame/layer"))?
                        .as_ref()
                        .clone()
                } else {
                    d.composite(f)?
                };
                let rows: Vec<_> = (0..r.height)
                    .map(|y| {
                        let start = ((r.y as u32 + y) * d.width + r.x as u32) as usize;
                        pixels[start..start + r.width as usize].to_vec()
                    })
                    .collect();
                return Ok(json!({"revision":self.editor.revision,"rect":r,"rows":rows}));
            }
            "preview" => {
                // Compatible extension: legacy {frame, scale} still works.
                // Contact-sheet mode: {contact_sheet:true, columns, scale,
                // padding, tag/range/frames}.
                if args
                    .get("contact_sheet")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let opts: PreviewOpts = serde_json::from_value(args.clone())?;
                    let render = asset::render_preview(&self.editor.doc, &opts)?;
                    match render.png {
                        Some(bytes) => {
                            return Ok(json!({
                                "mimeType": "image/png",
                                "data": base64::engine::general_purpose::STANDARD.encode(&bytes),
                                "revision": self.editor.revision,
                                "columns": render.columns,
                                "scale": render.scale,
                                "frames": render.frames,
                                "width": render.width,
                                "height": render.height,
                            }));
                        }
                        None => {
                            return Ok(json!({
                                "revision": self.editor.revision,
                                "preview_omitted": render.omitted,
                                "columns": render.columns,
                                "scale": render.scale,
                                "frames": render.frames,
                            }));
                        }
                    }
                }
                // Legacy single-frame path also accepts tag/range/frames selection
                // for efficient animation inspection: {tag, range, frames} picks
                // the frame to render (first of the selection).
                let frame = resolve_preview_frame(&self.editor.doc, &args)?;
                let scale = args.get("scale").and_then(Value::as_u64).unwrap_or(4);
                let bytes = io::png(&self.editor.doc, frame, u32::try_from(scale)?)?;
                return Ok(
                    json!({"mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(bytes),"revision":self.editor.revision}),
                );
            }
            "import_png" => {
                let p = io::workspace_path(&self.root, string(&args, "path")?)?;
                let cell = args
                    .get("cell")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()?;
                self.replace(io::import_png(&p, cell)?)?;
            }
            "export" => {
                let p = io::workspace_path(&self.root, string(&args, "path")?)?;
                let fail_if_exists = args
                    .get("fail_if_exists")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let overwrite = args
                    .get("overwrite")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                // Preflight overwrite guards before any IO.
                let target_exists = |q: &std::path::Path| q.exists();
                let d = &self.editor.doc;
                match string(&args, "format")? {
                    "png" => {
                        let frame = resolve_export_png_frame(d, &args)?;
                        let layers = resolve_export_layers(d, &args)?;
                        let scale = args
                            .get("scale")
                            .and_then(Value::as_u64)
                            .map(u32::try_from)
                            .transpose()?
                            .unwrap_or(1);
                        ensure!((1..=32).contains(&scale), "scale must be 1..32");
                        if fail_if_exists && target_exists(&p) {
                            bail!("export target exists: {}", p.display());
                        }
                        if !overwrite && target_exists(&p) {
                            bail!("export target exists and overwrite:false: {}", p.display());
                        }
                        io::export_png_filtered(d, &p, frame, layers.as_deref(), scale)?;
                    }
                    "sheet" => {
                        let metadata = p.with_extension("json");
                        ensure!(
                            !io::is_json_sheet_target(&p),
                            "sheet PNG path must not use a .json extension: PNG and JSON targets would alias"
                        );
                        ensure!(
                            !io::sheet_targets_alias(&p, &metadata),
                            "sheet PNG path must not alias its JSON metadata: PNG and JSON targets would alias"
                        );
                        let rel = metadata.strip_prefix(&self.root)?.to_string_lossy();
                        io::workspace_path(&self.root, &rel)?;
                        let order = resolve_export_order(d, &args)?;
                        let layers = resolve_export_layers(d, &args)?;
                        let scale = args
                            .get("scale")
                            .and_then(Value::as_u64)
                            .map(u32::try_from)
                            .transpose()?
                            .unwrap_or(1);
                        ensure!((1..=32).contains(&scale), "scale must be 1..32");
                        if fail_if_exists && (target_exists(&p) || target_exists(&metadata)) {
                            bail!("export target exists: {}", p.display());
                        }
                        if !overwrite && (target_exists(&p) || target_exists(&metadata)) {
                            bail!("export target exists and overwrite:false: {}", p.display());
                        }
                        io::export_sheet_filtered(
                            d,
                            &p,
                            order,
                            args.get("columns")
                                .and_then(Value::as_u64)
                                .unwrap_or(d.frames.len() as u64)
                                as usize,
                            u32::try_from(
                                args.get("padding").and_then(Value::as_u64).unwrap_or(0),
                            )?,
                            layers.as_deref(),
                            scale,
                        )?;
                    }
                    "gif" => {
                        let order = resolve_export_order(d, &args)?;
                        let layers = resolve_export_layers(d, &args)?;
                        let scale = args
                            .get("scale")
                            .and_then(Value::as_u64)
                            .map(u32::try_from)
                            .transpose()?
                            .unwrap_or(1);
                        ensure!((1..=32).contains(&scale), "scale must be 1..32");
                        if fail_if_exists && target_exists(&p) {
                            bail!("export target exists: {}", p.display());
                        }
                        if !overwrite && target_exists(&p) {
                            bail!("export target exists and overwrite:false: {}", p.display());
                        }
                        io::export_gif_filtered(d, &p, order, layers.as_deref(), scale)?;
                    }
                    "palette" => {
                        if fail_if_exists && target_exists(&p) {
                            bail!("export target exists: {}", p.display());
                        }
                        if !overwrite && target_exists(&p) {
                            bail!("export target exists and overwrite:false: {}", p.display());
                        }
                        io::atomic_write(&p, io::palette_gpl(&d.palette).as_bytes())?
                    }
                    other => bail!("unknown export format {other}"),
                }
                return Ok(json!({"path":p,"revision":self.editor.revision}));
            }
            "command_schema" => return Ok(serde_json::to_value(schemars::schema_for!(Command))?),
            "asset_schema" => return Ok(asset::asset_schemas()),
            "asset_compose" => {
                return self.call_asset_compose(args);
            }
            "asset_patch" => {
                return self.call_asset_patch(args);
            }
            _ => bail!("unknown tool {name}"),
        }
        Ok(self.editor.summary())
    }
}
impl Session {
    fn call_asset_compose(&mut self, args: Value) -> Result<Value> {
        let parsed: ComposeArgs = serde_json::from_value(args)?;
        ensure!(
            parsed.expected_revision == self.editor.revision,
            "revision conflict: expected {}, current {}",
            parsed.expected_revision,
            self.editor.revision
        );
        let dry = parsed.dry_run.unwrap_or(false);
        // Malformed preview options reject BEFORE any mutation.
        if let Some(pv) = &parsed.preview {
            asset::validate_preview(pv)?;
        }
        let before_hash = asset::composite_hash(&self.editor.doc);
        let before_rev = self.editor.revision;
        let before_path = self.path.clone();
        let before_saved = self.saved_revision;
        let outcome = asset::build_compose(&parsed)?;
        // Render preview scratch BEFORE commit.
        let render: Option<PreviewRender> = if let Some(pv) = &parsed.preview {
            Some(asset::render_preview(&outcome.doc, pv)?)
        } else {
            None
        };
        let new_hash = asset::composite_hash(&outcome.doc);
        if dry {
            // Exact same candidate, nothing changes (history/dirty/path).
            ensure!(
                self.editor.revision == before_rev
                    && self.path == before_path
                    && self.saved_revision == before_saved
                    && asset::composite_hash(&self.editor.doc) == before_hash,
                "dry_run mutated session"
            );
            let (preview_json, _png) = preview_envelope(render.as_ref(), before_rev);
            return Ok(json!({
                "revision": before_rev,
                "dry_run": true,
                "predicted_revision": before_rev + 1,
                "hash": before_hash,
                "candidate_hash": new_hash,
                "stats": {"frames": outcome.doc.frames.len(), "layers": outcome.doc.layers.len(),
                    "cels_written": outcome.cels_written, "pixels_set": outcome.pixels_set,
                    "palette_size": outcome.doc.palette.len()},
                "diff": {"frames_added": outcome.doc.frames.len(),
                    "layers_added": outcome.doc.layers.iter().map(|l| &l.name).collect::<Vec<_>>(),
                    "durations_changed": outcome.doc.frames.len(),
                    "tags_set": outcome.doc.tags.iter().map(|t| &t.name).collect::<Vec<_>>()},
                "plan": {"predicted_revision": before_rev + 1, "frames": outcome.doc.frames.len(),
                    "layers": outcome.doc.layers.len(), "cels_written": outcome.cels_written,
                    "pixels_set": outcome.pixels_set, "warnings": []},
                "preview": preview_json,
            }));
        }
        self.editor.commit(outcome.doc, "asset_compose".into());
        // Compose replaces the in-memory doc: clear save path (unsaved changes).
        self.path = None;
        self.stamp = None;
        self.saved_revision = None;
        let rev = self.editor.revision;
        let doc = &self.editor.doc;
        let (preview_json, _png) = preview_envelope(render.as_ref(), rev);
        // Stats: raw cel pixels_set (non-transparent writes), distinct from composites.
        Ok(json!({
            "revision": rev,
            "dry_run": false,
            "hash": asset::composite_hash(doc),
            "stats": {"frames": doc.frames.len(), "layers": doc.layers.len(),
                "cels_written": outcome.cels_written, "pixels_set": outcome.pixels_set,
                "palette_size": doc.palette.len()},
            "diff": {"frames_added": doc.frames.len(),
                "layers_added": doc.layers.iter().map(|l| &l.name).collect::<Vec<_>>(),
                "durations_changed": doc.frames.len(),
                "tags_set": doc.tags.iter().map(|t| &t.name).collect::<Vec<_>>()},
            "plan": null,
            "preview": preview_json,
        }))
    }

    fn call_asset_patch(&mut self, args: Value) -> Result<Value> {
        let parsed: PatchArgs = serde_json::from_value(args)?;
        ensure!(
            parsed.expected_revision == self.editor.revision,
            "revision conflict: expected {}, current {}",
            parsed.expected_revision,
            self.editor.revision
        );
        let dry = parsed.dry_run.unwrap_or(false);
        if let Some(pv) = &parsed.preview {
            asset::validate_preview(pv)?;
        }
        let before_hash = asset::composite_hash(&self.editor.doc);
        let before_rev = self.editor.revision;
        let undo_len = self.editor.summary()["undo"].as_u64().unwrap_or(0);
        let mut candidate = self.editor.doc.clone();
        let root = self.root.clone();
        let outcome = asset::apply_ops_to_doc(&mut candidate, &parsed.ops, &root)?;
        candidate.validate()?;
        let render: Option<PreviewRender> = if let Some(pv) = &parsed.preview {
            Some(asset::render_preview(&candidate, pv)?)
        } else {
            None
        };
        let new_hash = asset::composite_hash(&candidate);
        if dry {
            ensure!(
                self.editor.revision == before_rev
                    && asset::composite_hash(&self.editor.doc) == before_hash,
                "dry_run mutated session"
            );
            let (preview_json, _png) = preview_envelope(render.as_ref(), before_rev);
            return Ok(json!({
                "revision": before_rev,
                "dry_run": true,
                "predicted_revision": before_rev + 1,
                "hash": before_hash,
                "candidate_hash": new_hash,
                "stats": {"frames": candidate.frames.len(), "layers": candidate.layers.len(),
                    "cels_written": outcome.cels_written, "pixels_set": outcome.pixels_set,
                    "palette_size": candidate.palette.len(),
                    "durations_changed": outcome.durations_changed,
                    "frames_added": outcome.frames_added},
                "diff": {"frames_added": outcome.frames_added,
                    "layers_added": outcome.layers_added,
                    "durations_changed": outcome.durations_changed,
                    "tags_set": candidate.tags.iter().map(|t| &t.name).collect::<Vec<_>>()},
                "plan": {"predicted_revision": before_rev + 1,
                    "resolved_ops": parsed.ops.len(),
                    "cels_written": outcome.cels_written,
                    "pixels_set": outcome.pixels_set, "warnings": []},
                "preview": preview_json,
            }));
        }
        let label = format!("asset_patch({} ops)", parsed.ops.len());
        self.editor.commit(candidate, label);
        let rev = self.editor.revision;
        debug_assert_eq!(
            self.editor.summary()["undo"].as_u64().unwrap_or(0),
            undo_len + 1
        );
        let doc = &self.editor.doc;
        let (preview_json, _png) = preview_envelope(render.as_ref(), rev);
        Ok(json!({
            "revision": rev,
            "dry_run": false,
            "hash": asset::composite_hash(doc),
            "stats": {"frames": doc.frames.len(), "layers": doc.layers.len(),
                "cels_written": outcome.cels_written, "pixels_set": outcome.pixels_set,
                "palette_size": doc.palette.len(),
                "durations_changed": outcome.durations_changed,
                "frames_added": outcome.frames_added},
            "diff": {"frames_added": outcome.frames_added,
                "layers_added": outcome.layers_added,
                "durations_changed": outcome.durations_changed,
                "tags_set": doc.tags.iter().map(|t| &t.name).collect::<Vec<_>>()},
            "plan": null,
            "preview": preview_json,
        }))
    }
}

fn preview_envelope(render: Option<&PreviewRender>, revision: u64) -> (Value, Option<Vec<u8>>) {
    match render {
        None => (Value::Null, None),
        Some(r) => match &r.png {
            Some(bytes) => (
                json!({
                    "mode": "contact_sheet",
                    "columns": r.columns, "scale": r.scale,
                    "frames": r.frames, "width": r.width, "height": r.height,
                    "revision": revision,
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                }),
                Some(bytes.clone()),
            ),
            None => (
                json!({
                    "mode": "contact_sheet",
                    "columns": r.columns, "scale": r.scale,
                    "frames": r.frames, "width": r.width, "height": r.height,
                    "revision": revision,
                    "preview_omitted": r.omitted,
                }),
                None,
            ),
        },
    }
}

fn parse_layer_ref(v: &Value) -> Result<asset::LayerRef> {
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("invalid layer selector: {e}"))
}

fn parse_frame_ref(v: &Value) -> Result<asset::FrameRef> {
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("invalid frame selector: {e}"))
}

fn resolve_preview_frame(doc: &Document, args: &Value) -> Result<usize> {
    if let Some(v) = args.get("frame") {
        if v.is_number() || v.is_object() {
            return asset::resolve_frame(doc, &parse_frame_ref(v)?);
        }
        bail!("frame must be an integer or tag selector");
    }
    if let Some(t) = args.get("tag").and_then(Value::as_str) {
        return asset::resolve_frame(doc, &parse_frame_ref(&json!({"tag": t}))?);
    }
    if let Some(r) = args.get("range") {
        let range: [usize; 2] = serde_json::from_value(r.clone())?;
        ensure!(range[0] <= range[1], "range requires from<=to");
        ensure!(range[0] < doc.frames.len(), "preview range out of bounds");
        return Ok(range[0]);
    }
    if let Some(list) = args.get("frames").and_then(Value::as_array) {
        ensure!(!list.is_empty(), "frames must not be empty");
        return asset::resolve_frame(doc, &parse_frame_ref(&list[0])?);
    }
    Ok(0)
}

fn resolve_export_png_frame(doc: &Document, args: &Value) -> Result<usize> {
    let has_frame = args.get("frame").is_some();
    let has_tag = args.get("tag").and_then(Value::as_str).is_some();
    if has_frame && has_tag {
        bail!("export png: frame and tag are mutually exclusive");
    }
    if has_tag {
        let t = args.get("tag").and_then(Value::as_str).unwrap();
        return asset::resolve_frame(doc, &parse_frame_ref(&json!({"tag": t}))?);
    }
    match args.get("frame") {
        None => Ok(0),
        Some(v) => asset::resolve_frame(doc, &parse_frame_ref(v)?),
    }
}

fn resolve_export_order(doc: &Document, args: &Value) -> Result<Vec<usize>> {
    let has_tag = args.get("tag").and_then(Value::as_str).is_some();
    let has_range = args.get("frame_range").is_some();
    let has_list = args.get("frames").is_some();
    let count = [has_tag, has_range, has_list]
        .iter()
        .filter(|x| **x)
        .count();
    ensure!(
        count <= 1,
        "export selects at most one of tag/frame_range/frames"
    );
    if has_tag {
        let t = args.get("tag").and_then(Value::as_str).unwrap();
        return asset::resolve_frames(doc, &serde_json::from_value(json!({"tag": t}))?);
    }
    if has_range {
        let r: [usize; 2] = serde_json::from_value(args.get("frame_range").cloned().unwrap())?;
        ensure!(r[0] <= r[1], "frame_range requires from<=to");
        ensure!(r[1] < doc.frames.len(), "frame_range out of bounds");
        return Ok((r[0]..=r[1]).collect());
    }
    if has_list {
        let list = args.get("frames").and_then(Value::as_array).unwrap();
        ensure!(!list.is_empty(), "frames must not be empty");
        ensure!(list.len() <= 1024, "frames exceed 1024 entries");
        let mut out = Vec::with_capacity(list.len());
        for v in list {
            out.push(asset::resolve_frame(doc, &parse_frame_ref(v)?)?);
        }
        return Ok(out);
    }
    Ok((0..doc.frames.len()).collect())
}

fn resolve_export_layers(doc: &Document, args: &Value) -> Result<Option<Vec<usize>>> {
    match args.get("layers") {
        None => Ok(None),
        Some(v) => {
            let list = v
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("layers must be an array"))?;
            ensure!(!list.is_empty(), "layers must not be empty");
            ensure!(list.len() <= 128, "layers exceed 128 entries");
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                out.push(asset::resolve_layer(&doc.layers, &parse_layer_ref(item)?)?);
            }
            Ok(Some(out))
        }
    }
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("{key} must be a string"))
}
fn number(v: &Value, key: &str) -> Result<u64> {
    v.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow::anyhow!("{key} must be a nonnegative integer"))
}
fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
pub fn tools_list() -> Value {
    let command = serde_json::to_value(schemars::schema_for!(Command)).unwrap();
    let mut edit = object(
        json!({"commands":{"type":"array","minItems":1,"maxItems":4096,"items":{"$ref":"#/definitions/Command"}},"expected_revision":{"type":"integer","minimum":0}}),
        &["commands", "expected_revision"],
    );
    let mut defs = command
        .get("definitions")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut cmd = command;
    cmd.as_object_mut().unwrap().remove("definitions");
    cmd.as_object_mut().unwrap().remove("$schema");
    defs.insert("Command".into(), cmd);
    edit["definitions"] = Value::Object(defs);
    let int = json!({"type":"integer","minimum":0});
    let path =
        json!({"type":"string","description":"Path relative to the explicit workspace root"});
    let specs = vec![
        (
            "document_new",
            "Create a blank RGBA sprite; replaces the current in-memory project.",
            object(
                json!({"name":{"type":"string"},"width":{"type":"integer","minimum":1,"maximum":4096},"height":{"type":"integer","minimum":1,"maximum":4096}}),
                &["width", "height"],
            ),
            false,
        ),
        (
            "document_info",
            "Compact document state, zero-based frame/layer indices, palette and revision.",
            object(json!({}), &[]),
            true,
        ),
        (
            "edit",
            "Apply commands atomically as one undo step. Use expected_revision from document_info. Coordinates are integer pixels, origin top-left; colors are [r,g,b,a]. Stamp accepts character rows. Shapes clip to canvas; transformations require in-bounds regions.",
            edit,
            false,
        ),
        (
            "pixels",
            "Read exact RGBA rows of a frame or layer. Maximum 65536 pixels per call.",
            object(
                json!({"frame":int,"layer":int,"rect":{"type":"object","properties":{"x":{"type":"integer"},"y":{"type":"integer"},"width":int,"height":int},"required":["x","y","width","height"]}}),
                &["frame"],
            ),
            true,
        ),
        (
            "preview",
            "Return a nearest-neighbor PNG image of a composited frame, or a contact sheet with contact_sheet:true (columns<=16, scale 1..8, side<=2048, PNG<=2MiB; overbudget omits image with preview_omitted reason). Optional tag/range/frames selects frames.",
            object(
                json!({"frame":{},"scale":{"type":"integer","minimum":1,"maximum":32},"contact_sheet":{"type":"boolean"},"columns":{"type":"integer","minimum":1,"maximum":16},"padding":{"type":"integer","minimum":0,"maximum":64},"tag":{"type":"string"},"range":{"type":"array","items":{"type":"integer","minimum":0},"minItems":2,"maxItems":2},"frames":{"type":"array"}}),
                &[],
            ),
            true,
        ),
        (
            "document_open",
            "Open a .dust project, replacing current state.",
            object(json!({"path":path}), &["path"]),
            false,
        ),
        (
            "document_save",
            "Atomically save .dust; rejects changes to the currently opened file by another writer.",
            object(json!({"path":path}), &["path"]),
            false,
        ),
        (
            "import_png",
            "Import PNG, optionally slicing a sheet into [width,height] cells in row-major order.",
            object(
                json!({"path":path,"cell":{"type":"array","items":{"type":"integer","minimum":1},"minItems":2,"maxItems":2}}),
                &["path"],
            ),
            false,
        ),
        (
            "export",
            "Export png, sheet (PNG plus same-stem JSON), gif, or palette (GPL). Existing export files are replaced unless fail_if_exists/overwrite:false. Sheet/GIF accept tag|frame_range|frames subset, layers subset, nearest-neighbor scale. GPL omits alpha by format design.",
            object(
                json!({"path":path,"format":{"type":"string","enum":["png","sheet","gif","palette"]},"frame":{},"columns":{"type":"integer","minimum":1},"padding":{"type":"integer","minimum":0,"maximum":64},"tag":{"type":"string"},"frame_range":{"type":"array","items":{"type":"integer","minimum":0},"minItems":2,"maxItems":2},"frames":{"type":"array"},"layers":{"type":"array"},"scale":{"type":"integer","minimum":1,"maximum":32},"fail_if_exists":{"type":"boolean"},"overwrite":{"type":"boolean"}}),
                &["path", "format"],
            ),
            false,
        ),
        (
            "undo",
            "Undo one atomic transaction.",
            object(json!({}), &[]),
            false,
        ),
        (
            "redo",
            "Redo one transaction.",
            object(json!({}), &[]),
            false,
        ),
        (
            "command_schema",
            "Full JSON schema for edit commands.",
            object(json!({}), &[]),
            true,
        ),
        (
            "asset_compose",
            "Create a whole multilayer multi-frame asset in ONE atomic call (one revision, one undo). Requires expected_revision + replace:true. Compact cels: indexed base62 rows (0-9a-zA-Z=0..61, ./_ transparent WRITE) or symbol rows with legend mapping ANY char to ANY palette index (' ' skips). Missing cels transparent. dry_run validates without commit. Optional contact_sheet preview (columns<=16, scale 1..8) returns MCP image + metadata. See asset_schema + examples/walk-cycle.jsonl.",
            object(
                json!({"name":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"palette":{"type":"array"},"layers":{"type":"array"},"frames":{"type":"array"},"tags":{"type":"array"},"expected_revision":{"type":"integer","minimum":0},"replace":{"type":"boolean"},"dry_run":{"type":"boolean"},"preview":{"type":"object"}}),
                &[
                    "name",
                    "width",
                    "height",
                    "palette",
                    "layers",
                    "frames",
                    "expected_revision",
                    "replace",
                ],
            ),
            false,
        ),
        (
            "asset_patch",
            "Bulk atomic update (one revision, one undo): retime, clone_frames with repeat/reverse/durations/new tag, stamp/set compact cels, transform/move cels, layer/tag/palette metadata, simultaneous RGBA remap, palette extract, workspace GPL import, raw edit escape. Selectors: layer index|{name}, frame index|{tag,offset|position}, frame sets index|[..]|{tag}|{range}|{all:true}. Ops resolve against the CURRENT candidate in order; later ops see earlier clones/renames/tags. Locked layers + limits enforced. dry_run + contact_sheet preview supported.",
            object(
                json!({"expected_revision":{"type":"integer","minimum":0},"ops":{"type":"array","minItems":1,"maxItems":256},"dry_run":{"type":"boolean"},"preview":{"type":"object"}}),
                &["expected_revision", "ops"],
            ),
            false,
        ),
        (
            "asset_schema",
            "JSON schemas for asset_compose/asset_patch selectors and preview; discovery for compact cel DSL. Pure read-only.",
            object(json!({}), &[]),
            true,
        ),
    ];
    json!({"tools":specs.into_iter().map(|(name,description,input_schema,read)|json!({"name":name,"description":description,"inputSchema":input_schema,"annotations":{"readOnlyHint":read,"destructiveHint":!read,"openWorldHint":false}})).collect::<Vec<_>>()})
}
pub fn rpc(session: &Shared, request: Value) -> Option<Value> {
    let id = request.get("id").cloned()?;
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let result: Result<Value> = (|| {
        Ok(match method {
            "initialize" => {
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"dust","version":env!("CARGO_PKG_VERSION")},"instructions":"Dust is a deterministic pixel editor. Call document_info, then edit with expected_revision. Use a single batch of strokes/shapes/stamps for speed. GUI and server share state when started with studio --mcp. All file paths are relative to the configured workspace."})
            }
            "ping" => json!({}),
            "tools/list" => tools_list(),
            "tools/call" => {
                let p = &request["params"];
                let name = string(p, "name")?;
                let args = p.get("arguments").cloned().unwrap_or(json!({}));
                let result = session
                    .lock()
                    .map_err(|_| anyhow::anyhow!("session lock poisoned"))?
                    .call(name, args);
                match result {
                    Ok(v) => {
                        if name == "preview" {
                            // Contact-sheet omission returns JSON only (no image).
                            if v.get("data").and_then(Value::as_str).is_some() {
                                json!({"content":[{"type":"image","mimeType":"image/png","data":v["data"]}],"structuredContent":v,"isError":false})
                            } else {
                                json!({"content":[{"type":"text","text":serde_json::to_string(&v)?}],"structuredContent":v,"isError":false})
                            }
                        } else if (name == "asset_compose" || name == "asset_patch")
                            && v.get("preview")
                                .and_then(|p| p.get("data"))
                                .and_then(Value::as_str)
                                .is_some()
                        {
                            // Native MCP image + compact metadata; never ship
                            // enormous base64 inside structuredContent text.
                            let data = v["preview"]["data"].as_str().unwrap().to_string();
                            let mut redacted = v.clone();
                            if let Some(p) = redacted.get_mut("preview")
                                && let Some(o) = p.as_object_mut()
                            {
                                o.remove("data");
                            }
                            json!({"content":[{"type":"image","mimeType":"image/png","data":data},{"type":"text","text":serde_json::to_string(&redacted)?}],"structuredContent":redacted,"isError":false})
                        } else {
                            json!({"content":[{"type":"text","text":serde_json::to_string(&v)?}],"structuredContent":v,"isError":false})
                        }
                    }
                    Err(e) => {
                        json!({"content":[{"type":"text","text":e.to_string()}],"isError":true})
                    }
                }
            }
            _ => return Err(anyhow::anyhow!("unknown method")),
        })
    })();
    Some(match result {
        Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
        Err(e) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":if method=="tools/call"{-32602}else{-32601},"message":e.to_string()}})
        }
    })
}
pub fn serve(session: Shared, mcp: bool) -> Result<()> {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    loop {
        let mut bytes = vec![];
        let count =
            std::io::Read::take(&mut input, 8 * 1024 * 1024 + 1).read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        ensure!(count <= 8 * 1024 * 1024, "request exceeds 8 MiB");
        let reply = match serde_json::from_slice::<Value>(&bytes) {
            Ok(req) => {
                if mcp {
                    rpc(&session, req)
                } else {
                    let name = req.get("tool").and_then(Value::as_str).unwrap_or("");
                    let args = req.get("arguments").cloned().unwrap_or(json!({}));
                    Some(match session.lock().unwrap().call(name, args) {
                        Ok(v) => json!({"ok":true,"result":v}),
                        Err(e) => json!({"ok":false,"error":e.to_string()}),
                    })
                }
            }
            Err(e) => Some(if mcp {
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":e.to_string()}})
            } else {
                json!({"ok":false,"error":e.to_string()})
            }),
        };
        if let Some(v) = reply {
            serde_json::to_writer(&mut out, &v)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}
