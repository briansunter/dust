use super::{style::*, *};
use egui::{Button, RichText};

impl Studio {
    pub(super) fn workspace(&mut self, ctx: &egui::Context, snap: &mut Snap) {
        egui::TopBottomPanel::top("header")
            .exact_height(54.0)
            .frame(surface(BAR, 14, 0))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    brand(ui);
                    ui.add_space(7.0);
                    ui.separator();
                    ui.menu_button("File", |ui| {
                        for (name, op) in [
                            ("New project…", Pending::New),
                            ("Open project…", Pending::Open),
                            ("Import PNG…", Pending::Import),
                            ("Open example · Afterglow", Pending::Example),
                        ] {
                            if ui.button(name).clicked() {
                                ui.close();
                                self.request(snap, op);
                            }
                        }
                        ui.separator();
                        for (name, save_as) in [("Save", false), ("Save as…", true)] {
                            if ui.button(name).clicked() {
                                ui.close();
                                self.save(save_as);
                            }
                        }
                    });
                    ui.menu_button("Edit", |ui| {
                        if ui.add_enabled(snap.can_undo, Button::new("Undo")).clicked() {
                            self.ui_undo(snap);
                            ui.close();
                        }
                        if ui.add_enabled(snap.can_redo, Button::new("Redo")).clicked() {
                            self.ui_redo(snap);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Copy").clicked() {
                            self.copy(&snap.doc);
                            ui.close();
                        }
                        if ui.button("Cut").clicked() {
                            self.cut(snap);
                            ui.close();
                        }
                        if ui
                            .add_enabled(self.clipboard.is_some(), Button::new("Paste"))
                            .clicked()
                        {
                            self.paste(snap.rev);
                            ui.close();
                        }
                        if ui.button("Selection & transforms").clicked() {
                            self.tab = InspectorTab::Selection;
                            ui.close();
                        }
                    });
                    ui.separator();
                    let width = (ui.available_width() - 450.0).clamp(66.0, 360.0);
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        ui.add(
                            egui::Label::new(RichText::new(&snap.doc.name).strong())
                                .truncate()
                                .selectable(false),
                        )
                    })
                    .inner
                    .on_hover_text(&snap.doc.name);

                    if snap.dirty {
                        ui.label(RichText::new("Edited").small().color(ACCENT));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let export = egui::containers::menu::MenuButton::from_button(
                            Button::new(RichText::new("Export").color(INK).strong())
                                .fill(ACCENT)
                                .min_size(Vec2::new(76.0, 29.0)),
                        );
                        export.ui(ui, |ui| {
                            for (label, kind) in [
                                ("Current frame PNG", "png"),
                                ("Sprite sheet + JSON", "sheet"),
                                ("Animated GIF", "gif"),
                                ("Palette GPL", "palette"),
                            ] {
                                if ui.button(label).clicked() {
                                    ui.close();
                                    self.export(kind, self.frame, &snap.doc);
                                }
                            }
                            ui.separator();
                            if ui.button("Export settings…").clicked() {
                                self.tab = InspectorTab::Project;
                                self.open_export_settings = true;
                                ui.close();
                            }
                        });
                        if ui.button("Save").clicked() {
                            self.save(false);
                        }
                        ui.separator();
                        if ui.button("Help").clicked() {
                            self.show_help = !self.show_help;
                        }
                        if ui.selectable_label(self.show_console, "Commands").clicked() {
                            self.show_console = !self.show_console;
                        }
                        ui.separator();
                        if ui
                            .add_enabled(snap.can_redo, Button::new("Redo").frame(false))
                            .clicked()
                        {
                            self.ui_redo(snap);
                        }
                        if ui
                            .add_enabled(snap.can_undo, Button::new("Undo").frame(false))
                            .clicked()
                        {
                            self.ui_undo(snap);
                        }
                    });
                })
            });
        egui::TopBottomPanel::bottom("status")
            .exact_height(29.0)
            .frame(surface(BAR, 12, 0))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let color = if self.error {
                        Color32::from_rgb(255, 148, 143)
                    } else {
                        ACCENT
                    };
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.0, color);
                    let width = (ui.available_width() - 255.0).max(80.0);
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.status).size(12.0).color(if self.error {
                                    color
                                } else {
                                    MUTED
                                }),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.status);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(meta(format!("rev {}", snap.rev)));
                        ui.separator();
                        ui.label(meta(format!("{} × {} px", snap.doc.width, snap.doc.height)));
                    });
                });
            });
        egui::SidePanel::left("tools")
            .resizable(false)
            .exact_width(74.0)
            .frame(surface(BAR, 5, 9))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for tool in [
                        Tool::Pencil,
                        Tool::Eraser,
                        Tool::Fill,
                        Tool::Pick,
                        Tool::Line,
                        Tool::Rect,
                        Tool::Ellipse,
                        Tool::Select,
                    ] {
                        if matches!(tool, Tool::Line | Tool::Select) {
                            ui.separator();
                        }
                        if tool_button(ui, tool, self.tool == tool).clicked() {
                            self.select_tool(tool);
                        }
                    }
                });
            });
        self.inspector(ctx, snap);
        self.timeline(ctx, snap);
        egui::TopBottomPanel::top("canvas-options")
            .exact_height(42.0)
            .frame(surface(PANEL, 10, 0))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(self.tool.info().0).strong());
                    if self.tool.uses_brush() {
                        ui.separator();
                        self.brush_row(ui);
                        ui.menu_button(
                            if self.mirror_x || self.mirror_y {
                                "Mirror •"
                            } else {
                                "Mirror"
                            },
                            |ui| {
                                ui.checkbox(&mut self.mirror_x, "Horizontal");
                                ui.checkbox(&mut self.mirror_y, "Vertical");
                            },
                        );
                    } else if matches!(self.tool, Tool::Rect | Tool::Ellipse) {
                        ui.checkbox(&mut self.filled, "Filled shapes");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .selectable_label(self.grid, "Grid")
                            .on_hover_text("Show pixel grid at 600% zoom or higher")
                            .clicked()
                        {
                            self.grid = !self.grid;
                        }
                        if ui
                            .button("Fit")
                            .on_hover_text("Fit canvas in view")
                            .clicked()
                        {
                            self.fit_view = true;
                        }
                        if ui.button("+").on_hover_text("Zoom in").clicked() {
                            self.step_zoom(2.0);
                        }
                        ui.label(meta(format!("{:.0}%", self.zoom * 100.0)));
                        if ui.button("−").on_hover_text("Zoom out").clicked() {
                            self.step_zoom(0.5);
                        }
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(STAGE))
            .show(ctx, |ui| self.canvas(ui, snap));
    }

    pub(super) fn select_tool(&mut self, tool: Tool) {
        self.tool = tool;
        if tool == Tool::Select {
            self.tab = InspectorTab::Selection;
        } else if self.tab == InspectorTab::Selection {
            self.tab = InspectorTab::Paint;
        }
    }

    pub(super) fn step_zoom(&mut self, factor: f32) {
        let next = (self.zoom * factor).clamp(1.0 / 64.0, 64.0);
        self.pan *= next / self.zoom;
        self.zoom = next;
        self.fit_view = false;
    }
}
