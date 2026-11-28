use super::{style::*, *};
use egui::{Align2, Button, FontId, RichText};

impl Studio {
    pub(super) fn timeline(&mut self, ctx: &egui::Context, snap: &mut Snap) {
        egui::TopBottomPanel::bottom("animation-strip")
            .resizable(true)
            .default_height(142.0)
            .height_range(124.0..=230.0)
            .frame(surface(BAR, 12, 7))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    heading(ui, "Timeline");
                    ui.label(meta(format!(
                        "{} / {}",
                        self.frame + 1,
                        snap.doc.frames.len()
                    )));
                    ui.separator();
                    if ui
                        .selectable_label(
                            self.playing,
                            if self.playing {
                                "Ⅱ  Pause"
                            } else {
                                "▶  Play"
                            },
                        )
                        .on_hover_text("Play or pause  ·  Space")
                        .clicked()
                    {
                        self.playing = !self.playing;
                        self.last_tick = Instant::now();
                    }
                    if ui
                        .button("+ Frame")
                        .on_hover_text("Add a blank frame")
                        .clicked()
                    {
                        self.ui_add_frame(snap, None, 100);
                    }
                    ui.menu_button("Frame", |ui| {
                        let count = snap.doc.frames.len();
                        if ui.button("Duplicate frame").clicked() {
                            let duration = snap.doc.frames[self.frame].duration_ms;
                            self.ui_add_frame(snap, Some(self.frame), duration);
                            ui.close();
                        }
                        for (label, dest) in [
                            ("Move earlier", self.frame.checked_sub(1)),
                            (
                                "Move later",
                                (self.frame + 1 < count).then_some(self.frame + 1),
                            ),
                        ] {
                            if ui.add_enabled(dest.is_some(), Button::new(label)).clicked()
                                && let Some(to) = dest
                            {
                                self.apply_one(
                                    snap.rev,
                                    Command::MoveFrame {
                                        frame: self.frame,
                                        to,
                                    },
                                );
                                if !self.error {
                                    self.frame = to;
                                    self.resync(snap);
                                }
                                ui.close();
                            }
                        }
                        if ui
                            .add_enabled(count > 1, Button::new("Delete frame"))
                            .clicked()
                        {
                            self.ui_delete_frame(snap);
                            ui.close();
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.onion, "Onion skin")
                            .on_hover_text("Show the previous frame through transparent pixels");
                        let mut duration = snap.doc.frames[self.frame].duration_ms;
                        if ui
                            .add(
                                egui::DragValue::new(&mut duration)
                                    .range(10..=60000)
                                    .suffix(" ms"),
                            )
                            .on_hover_text("Duration of the selected frame")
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
                });
                ui.add_space(3.0);
                egui::ScrollArea::horizontal()
                    .id_salt("frame-strip")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (i, frame) in snap.doc.frames.iter().enumerate() {
                                let (r, resp) =
                                    ui.allocate_exact_size(Vec2::new(88.0, 72.0), Sense::click());
                                let active = i == self.frame;
                                if active && self.timeline_frame != Some(i) {
                                    resp.scroll_to_me(None);
                                }
                                resp.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::SelectableLabel,
                                        true,
                                        active,
                                        format!(
                                            "Frame {}, {} milliseconds",
                                            i + 1,
                                            frame.duration_ms
                                        ),
                                    )
                                });
                                if !ui.is_rect_visible(r) {
                                    continue;
                                }
                                let p = ui.painter();
                                let fill = if active {
                                    SELECTED
                                } else if resp.hovered() {
                                    TILE
                                } else {
                                    PANEL
                                };
                                p.rect_filled(r, 5, fill);
                                p.rect_stroke(
                                    r,
                                    5,
                                    Stroke::new(
                                        1.0_f32,
                                        if active || resp.has_focus() {
                                            ACCENT
                                        } else {
                                            LINE
                                        },
                                    ),
                                    egui::StrokeKind::Inside,
                                );
                                let d = &snap.doc;
                                let zoom = 39.0 / d.width.max(d.height) as f32;
                                let size = Vec2::new(d.width as f32, d.height as f32) * zoom;
                                let preview = Rect::from_center_size(
                                    r.center_top() + Vec2::new(0., 25.),
                                    size,
                                );
                                p.rect_filled(preview, 0, STAGE);
                                p.image(
                                    self.thumbnail(ctx, snap, i),
                                    preview,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                                    Color32::WHITE,
                                );
                                let base = r.bottom() - 5.0;
                                p.text(
                                    Pos2::new(r.left() + 6.0, base),
                                    Align2::LEFT_BOTTOM,
                                    format!("{:02}", i + 1),
                                    FontId::monospace(11.),
                                    if active { ACCENT } else { TEXT },
                                );
                                p.text(
                                    Pos2::new(r.right() - 6.0, base),
                                    Align2::RIGHT_BOTTOM,
                                    format!("{}ms", frame.duration_ms),
                                    FontId::proportional(10.),
                                    MUTED,
                                );
                                if resp
                                    .on_hover_text(format!(
                                        "Frame {}  ·  {} ms",
                                        i + 1,
                                        frame.duration_ms
                                    ))
                                    .clicked()
                                {
                                    self.frame = i;
                                    self.playing = false;
                                }
                            }
                        });
                    });
                self.timeline_frame = Some(self.frame);
                let tags: Vec<_> = snap
                    .doc
                    .tags
                    .iter()
                    .filter(|t| (t.from..=t.to).contains(&self.frame))
                    .map(|t| t.name.as_str())
                    .collect();
                if !tags.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(tags.join("  ·  ")).small().color(ACCENT))
                            .truncate(),
                    );
                }
            });
    }
}
