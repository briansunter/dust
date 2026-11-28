use super::{style, *};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum InspectorTab {
    Paint,
    Selection,
    Project,
}

impl Studio {
    pub(super) fn inspector(&mut self, ctx: &egui::Context, snap: &mut Snap) {
        egui::SidePanel::right("inspector")
            .exact_width(256.0)
            .resizable(false)
            .frame(style::surface(style::PANEL, 12, 10))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (tab, title) in [
                        (InspectorTab::Paint, "Paint"),
                        (InspectorTab::Selection, "Selection"),
                        (InspectorTab::Project, "Project"),
                    ] {
                        ui.selectable_value(&mut self.tab, tab, title);
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt(("inspector", self.tab as u8))
                    .show(ui, |ui| match self.tab {
                        InspectorTab::Paint => {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                style::heading(ui, "Palette");
                                ui.label(style::meta(format!("{} colors", snap.doc.palette.len())));
                            });
                            self.palette_panel(ui, snap);
                            ui.add_space(10.0);
                            ui.separator();
                            self.layers_panel(ui, snap);
                        }
                        InspectorTab::Selection => self.selection_panel(ui, snap),
                        InspectorTab::Project => self.project_panel(ui, snap),
                    });
            });
    }
    fn palette_panel(&mut self, ui: &mut egui::Ui, snap: &mut Snap) {
        style::surface(style::BAR, 9, 7)
            .corner_radius(5)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size = Vec2::new(36.0, 33.0);
                        ui.color_edit_button_srgba_unmultiplied(&mut self.color)
                            .on_hover_text("Edit foreground color");
                    });
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(
                            egui::RichText::new("Foreground")
                                .size(11.0)
                                .color(style::MUTED),
                        );
                        ui.monospace(format!(
                            "#{:02X}{:02X}{:02X}",
                            self.color[0], self.color[1], self.color[2]
                        ));
                    });
                });
            });
        ui.add_space(6.0);
        let palette = &snap.doc.palette;
        egui::Grid::new("palette")
            .min_col_width(23.0)
            .spacing([5.0, 5.0])
            .show(ui, |ui| {
                for (i, c) in palette.iter().enumerate() {
                    let color = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
                    let (r, response) = ui.allocate_exact_size(Vec2::splat(23.0), Sense::click());
                    if c[3] < 255 {
                        ui.painter().rect_filled(r, 3.0, style::LINE);
                        for (a, b) in [(r.min, r.center()), (r.center(), r.max)] {
                            ui.painter()
                                .rect_filled(Rect::from_min_max(a, b), 0, style::TILE);
                        }
                    }
                    ui.painter().rect_filled(r, 3.0, color);
                    if Some(i) == self.palette_sel
                        || (self.palette_sel.is_none() && c == &self.color)
                    {
                        ui.painter().rect_stroke(
                            r.expand(2.0),
                            3.0,
                            Stroke::new(1.0_f32, ACCENT),
                            egui::StrokeKind::Outside,
                        );
                    }
                    let label = format!(
                        "Swatch {}  ·  #{:02X}{:02X}{:02X}{:02X}",
                        i + 1,
                        c[0],
                        c[1],
                        c[2],
                        c[3]
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            true,
                            Some(i) == self.palette_sel,
                            &label,
                        )
                    });
                    if response.on_hover_text(label).clicked() {
                        self.color = *c;
                        self.palette_sel = Some(i);
                    }
                    if i % 8 == 7 {
                        ui.end_row();
                    }
                }
            });
        ui.add_space(4.0);
        ui.menu_button("Manage palette", |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(palette.len() < 256, egui::Button::new("+ Swatch").small())
                    .clicked()
                {
                    let mut colors = palette.clone();
                    colors.push(self.color);
                    self.apply_one(snap.rev, Command::SetPalette { colors });
                }
                if ui
                    .add_enabled(
                        self.palette_sel.is_some(),
                        egui::Button::new("Update").small(),
                    )
                    .clicked()
                    && let Some(i) = self.palette_sel
                {
                    let mut colors = palette.clone();
                    colors[i] = self.color;
                    self.apply_one(snap.rev, Command::SetPalette { colors });
                }
                if ui
                    .add_enabled(
                        palette.len() > 1 && self.palette_sel.is_some(),
                        egui::Button::new("Delete").small(),
                    )
                    .clicked()
                    && let Some(i) = self.palette_sel
                {
                    let mut colors = palette.clone();
                    colors.remove(i);
                    self.palette_sel = None;
                    self.apply_one(snap.rev, Command::SetPalette { colors });
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.palette_sel.is_some(),
                        egui::Button::new("Replace in art").small(),
                    )
                    .clicked()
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
                    self.export("palette", self.frame, &snap.doc);
                }
            });
        });
    }
    fn layers_panel(&mut self, ui: &mut egui::Ui, snap: &mut Snap) {
        ui.horizontal(|ui| {
            style::heading(ui, "Layers");
            if ui.small_button("+ Layer").clicked() {
                let name = format!("Layer {}", snap.doc.layers.len() + 1);
                self.ui_add_layer(snap, name);
            }
        });
        let layers = snap.doc.layers.clone();
        for (i, l) in layers.iter().enumerate().rev() {
            ui.horizontal(|ui| {
                if style::visibility(ui, l.visible, &l.name).clicked() {
                    self.apply_one(
                        snap.rev,
                        Command::SetLayer {
                            layer: i,
                            name: None,
                            visible: Some(!l.visible),
                            locked: None,
                            opacity: None,
                        },
                    );
                }
                if ui
                    .add(
                        egui::Button::selectable(self.layer == i, &l.name)
                            .right_text(if l.locked { "Locked" } else { "" })
                            .truncate()
                            .min_size(Vec2::new(ui.available_width(), 25.0)),
                    )
                    .clicked()
                {
                    self.layer = i;
                    self.rename_layer = l.name.clone();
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
        ui.horizontal(|ui| {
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

            self.layer_ops_row(ui, snap);
        });
        ui.collapsing("Rename layer", |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.rename_layer).hint_text(&l.name));
            if ui
                .add_enabled(
                    !self.rename_layer.trim().is_empty(),
                    egui::Button::new("Rename"),
                )
                .clicked()
            {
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
    }
    fn selection_panel(&mut self, ui: &mut egui::Ui, snap: &mut Snap) {
        style::heading(ui, "Clipboard");
        ui.label(match &self.clipboard {
            Some(cb) => format!("{} x {} from {}, {}", cb.width, cb.height, cb.x, cb.y),
            None => "Copy pixels from the selection or layer.".into(),
        });
        ui.horizontal(|ui| {
            if ui.small_button("Copy").clicked() {
                self.copy(&snap.doc);
            }
            if ui.small_button("Cut").clicked() {
                self.cut(snap);
            }
            if ui
                .add_enabled(self.clipboard.is_some(), egui::Button::new("Paste").small())
                .clicked()
            {
                self.paste(snap.rev);
            }
        });
        ui.separator();
        style::heading(ui, "Transform");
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
                    if !self.error {
                        self.selection = Some(Region { x: r.x - 1, ..r });
                    }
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
                    if !self.error {
                        self.selection = Some(Region { x: r.x + 1, ..r });
                    }
                }
                if ui.small_button("Deselect").clicked() {
                    self.selection = None;
                }
            });
        }
    }
    fn project_panel(&mut self, ui: &mut egui::Ui, snap: &mut Snap) {
        let size = [snap.doc.width, snap.doc.height];
        if self.resize_source != size {
            self.resize_source = size;
            self.resize_size = size;
        }
        egui::CollapsingHeader::new("Canvas size")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.resize_size[0]).range(1..=4096));
                    ui.label("x");
                    ui.add(egui::DragValue::new(&mut self.resize_size[1]).range(1..=4096));
                });
                if ui.button("Resize canvas").clicked() {
                    self.apply_one(
                        snap.rev,
                        Command::Resize {
                            width: self.resize_size[0],
                            height: self.resize_size[1],
                            scale: false,
                        },
                    );
                }
                if ui.button("Scale nearest-neighbor").clicked() {
                    self.apply_one(
                        snap.rev,
                        Command::Resize {
                            width: self.resize_size[0],
                            height: self.resize_size[1],
                            scale: true,
                        },
                    );
                }
            });
        ui.collapsing("Animation tags", |ui| {
            for tag in &snap.doc.tags {
                ui.horizontal(|ui| {
                    ui.label(format!("{}  ·  {}–{}", tag.name, tag.from + 1, tag.to + 1));
                    if ui.small_button("Remove").clicked() {
                        let tags = snap
                            .doc
                            .tags
                            .iter()
                            .filter(|t| t.name != tag.name)
                            .cloned()
                            .collect();
                        self.apply_one(snap.rev, Command::SetTags { tags });
                    }
                });
            }
            ui.text_edit_singleline(&mut self.tag_name);
            ui.horizontal(|ui| {
                ui.label("Frames (1-based)");
                ui.add(egui::DragValue::new(&mut self.tag_from).range(1..=snap.doc.frames.len()));
                ui.add(egui::DragValue::new(&mut self.tag_to).range(1..=snap.doc.frames.len()));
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
            ui.label("Tags name positional ranges; moving a frame leaves ranges unchanged.");
        });
        egui::CollapsingHeader::new("Export settings")
            .open(std::mem::take(&mut self.open_export_settings).then_some(true))
            .show(ui, |ui| {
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
                    self.export("sheet", self.frame, &snap.doc);
                }
                if ui.button("Current frame PNG").clicked() {
                    self.export("png", self.frame, &snap.doc);
                }
                if ui.button("Animated GIF").clicked() {
                    self.export("gif", self.frame, &snap.doc);
                }
            });
    }
}
