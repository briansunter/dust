use super::Tool;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Stroke, Vec2,
};

pub(super) const ACCENT: Color32 = Color32::from_rgb(146, 231, 193);
pub(super) const INK: Color32 = Color32::from_rgb(16, 27, 26);
pub(super) const STAGE: Color32 = Color32::from_rgb(18, 22, 29);
pub(super) const PANEL: Color32 = Color32::from_rgb(30, 35, 43);
pub(super) const BAR: Color32 = Color32::from_rgb(25, 30, 37);
pub(super) const TILE: Color32 = Color32::from_rgb(43, 50, 60);
pub(super) const LINE: Color32 = Color32::from_rgb(62, 71, 82);
pub(super) const MUTED: Color32 = Color32::from_rgb(169, 181, 193);
pub(super) const TEXT: Color32 = Color32::from_rgb(232, 237, 240);
pub(super) const SELECTED: Color32 = Color32::from_rgb(44, 74, 67);

pub(super) fn install(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut s = (*ctx.style()).clone();
    let v = &mut s.visuals;
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = STAGE;
    v.faint_bg_color = BAR;
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    for (widget, fill, fg) in [
        (&mut v.widgets.inactive, TILE, TEXT),
        (
            &mut v.widgets.hovered,
            Color32::from_rgb(58, 68, 78),
            Color32::WHITE,
        ),
        (&mut v.widgets.active, SELECTED, ACCENT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.5_f32, fg);
        widget.corner_radius = CornerRadius::same(4);
    }
    s.spacing.item_spacing = Vec2::new(7.0, 6.0);
    s.spacing.button_padding = Vec2::new(9.0, 5.0);
    s.spacing.interact_size.y = 23.0;
    for (kind, size) in [
        (egui::TextStyle::Body, 13.0),
        (egui::TextStyle::Button, 13.0),
        (egui::TextStyle::Heading, 19.0),
    ] {
        s.text_styles.insert(kind, FontId::proportional(size));
    }
    ctx.set_style(s);
}

pub(super) fn surface(color: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(color)
        .inner_margin(egui::Margin::symmetric(x, y))
}

pub(super) fn heading(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
}

pub(super) fn meta(text: impl Into<String>) -> RichText {
    RichText::new(text).size(11.0).monospace().color(MUTED)
}

pub(super) fn brand(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 6.0, ACCENT);
    for (y, bits) in [0b11110, 0b11011, 0b11001, 0b11011, 0b11110]
        .iter()
        .enumerate()
    {
        for x in 0..5 {
            if bits & (16 >> x) != 0 {
                let min = r.min + Vec2::new(6.5 + x as f32 * 3.0, 6.5 + y as f32 * 3.0);
                p.rect_filled(Rect::from_min_size(min, Vec2::splat(3.0)), 0.0, INK);
            }
        }
    }
    ui.label(RichText::new("Dust").size(24.0).strong().color(TEXT));
}

// Paths in an 18-point icon box. Paint directly so the rail is identical
// across platforms and independent of the installed symbol fonts.
fn tool_icon(p: &egui::Painter, center: Pos2, tool: Tool, color: Color32) {
    let pos = |x, y| center + Vec2::new(x - 9.0_f32, y - 9.0_f32);
    let stroke = Stroke::new(1.7_f32, color);
    let path = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| pos(x, y)).collect(),
            stroke,
        ));
    };
    let outline = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(pos(x, y), Vec2::new(w, h)),
            1,
            stroke,
            egui::StrokeKind::Inside,
        );
    };
    match tool {
        Tool::Pencil | Tool::Pick => {
            path(&[
                (2., 16.),
                (3., 11.),
                (12., 2.),
                (16., 6.),
                (7., 15.),
                (2., 16.),
            ]);
            if tool == Tool::Pencil {
                path(&[(10., 4.), (14., 8.)]);
            } else {
                path(&[(8., 4.), (15., 11.)]);
            }
        }
        Tool::Eraser => {
            path(&[
                (2., 11.),
                (11., 2.),
                (17., 8.),
                (9., 16.),
                (7., 16.),
                (2., 11.),
            ]);
            path(&[(6., 7.), (12., 13.)]);
            path(&[(8., 16.), (17., 16.)]);
        }
        Tool::Fill => {
            path(&[
                (2., 9.),
                (9., 2.),
                (16., 9.),
                (9., 16.),
                (2., 9.),
                (15., 9.),
            ]);
            path(&[(5., 1.), (10., 6.)]);
            p.circle_filled(pos(16., 14.), 1.5, color);
        }
        Tool::Line => {
            path(&[(3., 15.), (15., 3.)]);
            for (x, y) in [(2., 13.), (13., 2.)] {
                p.rect_filled(Rect::from_min_size(pos(x, y), Vec2::splat(3.0)), 0, color);
            }
        }
        Tool::Rect => outline(1.5, 3.5, 15., 11.),
        Tool::Ellipse => {
            p.add(egui::Shape::ellipse_stroke(
                center,
                Vec2::new(7.5, 5.5),
                stroke,
            ));
        }
        Tool::Select => {
            for (x, y, dx, dy) in [
                (2., 2., 1., 1.),
                (16., 2., -1., 1.),
                (2., 16., 1., -1.),
                (16., 16., -1., -1.),
            ] {
                path(&[(x + 4. * dx, y), (x, y), (x, y + 4. * dy)]);
            }
        }
    }
}

pub(super) fn tool_button(ui: &mut egui::Ui, tool: Tool, active: bool) -> egui::Response {
    let (r, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 43.0), egui::Sense::click());
    let (name, key) = tool.info();
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, name)
    });
    let p = ui.painter();
    if active || resp.hovered() || resp.has_focus() {
        p.rect_filled(r, 5, if active { SELECTED } else { TILE });
    }
    if active {
        let mark =
            Rect::from_center_size(r.left_center() + Vec2::new(1.0, 0.0), Vec2::new(2.0, 20.0));
        p.rect_filled(mark, 1, ACCENT);
    }
    let fg = if active { ACCENT } else { TEXT };
    tool_icon(p, r.center_top() + Vec2::new(0., 14.), tool, fg);
    p.text(
        r.center_bottom() - Vec2::new(0., 4.),
        Align2::CENTER_BOTTOM,
        name,
        FontId::proportional(11.0),
        fg,
    );
    resp.on_hover_text(format!("{name}  ·  {key}"))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn visibility(ui: &mut egui::Ui, visible: bool, name: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            true,
            visible,
            format!("Show {name}"),
        )
    });
    let p = ui.painter();
    if resp.hovered() || resp.has_focus() {
        p.rect_filled(r, 4, TILE);
    }
    let c = r.center();
    let stroke = Stroke::new(1.3_f32, MUTED);
    let pts = [
        (-8., 0.),
        (-5., -3.),
        (-2., -4.5),
        (2., -4.5),
        (5., -3.),
        (8., 0.),
        (5., 3.),
        (2., 4.5),
        (-2., 4.5),
        (-5., 3.),
        (-8., 0.),
    ];
    p.add(egui::Shape::line(
        pts.map(|(x, y)| c + Vec2::new(x, y)).to_vec(),
        stroke,
    ));
    if visible {
        p.circle_filled(c, 2.3, TEXT);
    } else {
        p.line_segment([c + Vec2::new(-7., 6.), c + Vec2::new(7., -6.)], stroke);
    }
    resp.on_hover_text(format!("{} {name}", if visible { "Hide" } else { "Show" }))
}
