use super::{Pending, Snap, Studio, Tool};
use eframe::egui::{Context, Event, Key};

enum Action {
    Save(bool),
    Open,
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    Tool(Tool),
    Play,
    Deselect,
    Clear,
    Next,
    Previous,
}

impl Studio {
    /// Translate native clipboard events and per-event key modifiers in arrival order.
    /// Text fields retain their own editing shortcuts.
    fn shortcut(&mut self, event: &Event, text_focus: bool) -> Option<Action> {
        let Event::Key {
            key,
            pressed,
            modifiers,
            ..
        } = event
        else {
            return match event {
                Event::Copy if !text_focus => Some(Action::Copy),
                Event::Cut if !text_focus => Some(Action::Cut),
                Event::Paste(_) if !text_focus => {
                    self.paste_dispatched = true;
                    Some(Action::Paste)
                }
                _ => None,
            };
        };
        let command = modifiers.command || modifiers.ctrl;
        if !pressed {
            // winit consumes the V press even when the OS clipboard has no text
            // and emits no Paste event. The release can still paste Dust pixels.
            if *key == Key::V {
                let dispatched = std::mem::take(&mut self.paste_dispatched);
                if !text_focus && !dispatched && command {
                    return Some(Action::Paste);
                }
            }
            return None;
        }
        if command && !modifiers.alt {
            return match key {
                Key::S => Some(Action::Save(modifiers.shift)),
                Key::O => Some(Action::Open),
                _ if text_focus => None,
                Key::Z if modifiers.shift => Some(Action::Redo),
                Key::Z => Some(Action::Undo),
                Key::Y => Some(Action::Redo),
                Key::C => Some(Action::Copy),
                Key::X => Some(Action::Cut),
                Key::V => {
                    self.paste_dispatched = true;
                    Some(Action::Paste)
                }
                _ => None,
            };
        }
        if text_focus || !modifiers.is_none() {
            return None;
        }
        Some(match key {
            Key::B => Action::Tool(Tool::Pencil),
            Key::E => Action::Tool(Tool::Eraser),
            Key::G => Action::Tool(Tool::Fill),
            Key::L => Action::Tool(Tool::Line),
            Key::R => Action::Tool(Tool::Rect),
            Key::O => Action::Tool(Tool::Ellipse),
            Key::M => Action::Tool(Tool::Select),
            Key::I => Action::Tool(Tool::Pick),
            Key::Space => Action::Play,
            Key::Escape => Action::Deselect,
            Key::Delete | Key::Backspace => Action::Clear,
            Key::ArrowRight => Action::Next,
            Key::ArrowLeft => Action::Previous,
            _ => return None,
        })
    }

    pub(super) fn shortcuts(&mut self, ctx: &Context, snap: &mut Snap) {
        let text_focus = ctx.wants_keyboard_input();
        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                if let Some(action) = self.shortcut(event, text_focus) {
                    actions.push(action);
                    false
                } else {
                    true
                }
            })
        });
        for action in actions {
            match action {
                Action::Save(save_as) => {
                    self.save(save_as);
                }
                Action::Open => self.request(snap, Pending::Open),
                Action::Undo => self.ui_undo(snap),
                Action::Redo => self.ui_redo(snap),
                Action::Copy => self.copy(&snap.doc),
                Action::Cut => self.cut(snap),
                Action::Paste => self.paste(snap.rev),
                Action::Tool(tool) => self.select_tool(tool),
                Action::Play => {
                    self.playing = !self.playing;
                    self.last_tick = std::time::Instant::now();
                }
                Action::Deselect => {
                    self.selection = None;
                    self.points.clear();
                }
                Action::Clear => self.clear(snap.rev),
                Action::Next => self.frame = (self.frame + 1) % snap.doc.frames.len(),
                Action::Previous => {
                    self.frame = (self.frame + snap.doc.frames.len() - 1) % snap.doc.frames.len()
                }
            }
            *snap = self.snapshot();
            self.frame = self.frame.min(snap.doc.frames.len() - 1);
            self.layer = self.layer.min(snap.doc.layers.len() - 1);
            if self.pending.is_some() {
                break;
            }
        }
    }
}
