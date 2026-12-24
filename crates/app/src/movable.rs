//! Dialogs that move and resize: View Document, the document editor, and
//! the tool dialogs with a code field (Edit Value, Update and Delete
//! Documents, Validator). Dragged by the heading, a dialog moves; by its
//! right or bottom edge or the corner between them, it resizes, and the
//! part of it that grows (`fill`: its text) takes the difference. They are
//! still modals: the window behind is dimmed and takes no clicks, and Esc
//! and a click outside close them as before. Its size is remembered for
//! each kind of dialog in egui's persisted memory (eframe saves it with
//! the window's size and place); where it is belongs to the dialog open
//! now, which starts in the middle of the window.

use egui::{Align2, Area, Context, CursorIcon, Id, Label, LayerId, Modal, ModalResponse, Order, Pos2, Rect, RichText, Sense, UiKind, Vec2, vec2};

/// How far into a dialog from its right and bottom edges a press resizes
/// it: its frame's margin, so that nothing in it is under a grip. Outside
/// the dialog a press is outside it, as before: a click there closes it.
const GRIP: f32 = 6.0;

/// How far up the right edge and along the bottom one the corner reaches.
const CORNER: f32 = 16.0;

/// Room kept between a dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The least a dialog may be: so wide, its fill so tall.
const LEAST: Vec2 = vec2(420.0, 100.0);

/// The place of a dialog that moves and resizes, kept by the dialog.
#[derive(Default)]
pub struct Movable {
    /// Its top-left corner, once moved or resized; till then it is centred.
    pos: Option<Pos2>,
    /// Where it was on the last frame, the size its content was given, and
    /// its heading's row (with the margin above it).
    last: Option<(Rect, Vec2, Rect)>,
    /// The press that is moving or resizing it.
    grab: Option<Grab>,
}

/// A press on a dialog's heading or edges, and the dialog as it was then.
#[derive(Clone, Copy)]
struct Grab {
    grip: Grip,
    from: Pos2,
    rect: Rect,
    size: Vec2,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    Heading,
    Right,
    Bottom,
    Corner,
}

impl Grip {
    /// What the pointer at `p` would grab of a dialog drawn in `rect` with
    /// its heading in `heading`.
    fn at(p: Pos2, rect: Rect, heading: Rect) -> Option<Self> {
        let near = |edge: f32, at: f32, by: f32| (edge - by..=edge).contains(&at);
        let (right, bottom) = (near(rect.right(), p.x, GRIP), near(rect.bottom(), p.y, GRIP));
        let corner = (right && near(rect.bottom(), p.y, CORNER)) || (bottom && near(rect.right(), p.x, CORNER));
        match () {
            _ if !rect.contains(p) => None,
            _ if corner => Some(Self::Corner),
            _ if right => Some(Self::Right),
            _ if bottom => Some(Self::Bottom),
            _ if heading.contains(p) => Some(Self::Heading),
            _ => None,
        }
    }

    fn icon(self) -> Option<CursorIcon> {
        match self {
            Self::Heading => None,
            Self::Right => Some(CursorIcon::ResizeHorizontal),
            Self::Bottom => Some(CursorIcon::ResizeVertical),
            Self::Corner => Some(CursorIcon::ResizeNwSe),
        }
    }
}

impl Movable {
    /// The dialog `id` with `title` as its heading, then what `add` puts in
    /// it, given the height of its fill (to be used whole: `fill` below).
    /// `key` names the kind of dialog its size is remembered for, `default`
    /// that size (the width and the fill's height) until it is resized.
    ///
    /// The heading and the edges are seen to from the pointer itself, not
    /// with widgets: egui gives a press to the modal's own frame, which
    /// senses clicks and drags so that none reach the window behind.
    pub fn show<R>(&mut self, ctx: &Context, id: Id, key: &str, title: impl Into<RichText>, default: Vec2, add: impl FnOnce(&mut egui::Ui, f32) -> R) -> ModalResponse<R> {
        let key = Id::new(("dialog size", key));
        let window = ctx.content_rect();
        // All that is not the content's width and fill: from the last frame.
        let around = self.last.map_or(Vec2::ZERO, |(rect, size, _)| rect.size() - size);
        let most = (window.size() - around - Vec2::splat(2.0 * AROUND)).max(LEAST);
        let stored = ctx.data_mut(|d| d.get_persisted::<Vec2>(key));
        let mut size = stored.unwrap_or(default).clamp(LEAST, most);
        let look = self.follow_pointer(ctx, id, &mut size, most);
        if self.grab.is_some_and(|g| g.grip != Grip::Heading) {
            ctx.data_mut(|d| d.insert_persisted(key, size));
        }
        let area = Area::new(id).kind(UiKind::Modal).sense(Sense::hover()).order(Order::Foreground).interactable(true);
        let area = match self.pos {
            Some(pos) => area.fixed_pos(pos).constrain_to(window.shrink(AROUND)),
            None => area.anchor(Align2::CENTER_CENTER, Vec2::ZERO),
        };
        let mut heading = Rect::NOTHING;
        let modal = Modal::new(id).area(area).show(ctx, |ui| {
            ui.set_width(size.x);
            heading = ui.add(Label::new(title.into().heading()).selectable(false)).rect;
            add(ui, size.y)
        });
        let rect = modal.response.rect;
        // Set after the content, which could ask for its own over the edges.
        if let Some(look) = look {
            ctx.set_cursor_icon(look);
        }
        // The corner's grip: three short diagonals, as egui's resizable windows have.
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, id));
        let stroke = egui::Stroke::new(1.0, ctx.global_style().visuals.weak_text_color());
        let at = rect.right_bottom() - Vec2::splat(3.0);
        for w in [3.0, 7.0, 11.0] {
            painter.line_segment([at - vec2(w, 0.0), at - vec2(0.0, w)], stroke);
        }
        self.last = Some((rect, size, Rect::from_min_max(rect.min, Pos2::new(rect.right(), heading.bottom()))));
        modal
    }

    /// Takes a press on the heading or an edge, and moves or resizes the
    /// dialog (`size`, the content's, at most `most`) as the pointer goes
    /// till it is let go; then the pointer's look, over an edge or while
    /// resizing.
    fn follow_pointer(&mut self, ctx: &Context, id: Id, size: &mut Vec2, most: Vec2) -> Option<CursorIcon> {
        let (rect, _, heading) = self.last?;
        let on_top = ctx.memory(|m| m.top_modal_layer()) == Some(LayerId::new(Order::Foreground, id));
        let (pressed, down, from, now) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.interact_pos()));
        if pressed
            && on_top
            && let Some(from) = from
            && let Some(grip) = Grip::at(from, rect, heading)
        {
            self.grab = Some(Grab { grip, from, rect, size: *size });
        }
        if !down {
            self.grab = None;
        }
        let hovered = now.and_then(|p| Grip::at(p, rect, heading)).filter(|_| on_top);
        let look = self.grab.map(|g| g.grip).or(hovered).and_then(Grip::icon);
        let (Some(g), Some(now)) = (self.grab, now) else { return look };
        let by = now - g.from;
        let (min, axes) = match g.grip {
            Grip::Heading => (g.rect.min + by, Vec2::ZERO),
            Grip::Right => (g.rect.min, vec2(1.0, 0.0)),
            Grip::Bottom => (g.rect.min, vec2(0.0, 1.0)),
            Grip::Corner => (g.rect.min, Vec2::splat(1.0)),
        };
        self.pos = Some(min);
        if axes != Vec2::ZERO {
            *size = (g.size + by * axes).clamp(LEAST, most);
        }
        ctx.request_repaint();
        look
    }
}

/// A scroll area exactly `height` tall and as wide as there is room, for a
/// dialog's fill.
pub fn fill(height: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, false])
}

#[cfg(test)]
mod tests {
    use egui::{CursorIcon, Event, Id, Pos2, Rect, vec2};
    use rongo_core::bson::Bson;
    use rongo_core::{ConnId, Namespace};

    use crate::dialogs::{DocDialog, ViewDocDialog};
    use crate::test_support::{Draw, Screen, long, tool};
    use crate::tools::{ToolDialog, ToolKind};

    /// A dialog's name, the id of its area, and a new one of it.
    type Dialog = (&'static str, &'static str, fn() -> Draw);

    /// The dialogs that move and resize, each new each time it is asked
    /// for, with the id of its area.
    fn dialogs() -> Vec<Dialog> {
        fn ns() -> Namespace {
            Namespace { db: "shop".into(), coll: "orders".into() }
        }
        const CONN: ConnId = ConnId(uuid::Uuid::nil());
        vec![
            ("View Document", "view-doc", || {
                let mut d = ViewDocDialog::new(&long());
                Box::new(move |ui| _ = d.show(ui.ctx()))
            }),
            ("Edit Document", "doc-dialog", || {
                let mut d = DocDialog::edit(CONN, ns(), &long(), None);
                Box::new(move |ui| _ = d.show(ui.ctx()))
            }),
            ("Edit Value", "tool-dialog", || tool(ToolDialog::value(CONN, None, ns(), Bson::Int32(1), "a".into(), &Bson::Document(long())))),
            ("Validator", "tool-dialog", || {
                let text = rongo_core::format::doc_to_shell(&long(), rongo_core::format::Style::Editable);
                tool(ToolDialog::new(CONN, None, ToolKind::Validator { ns: ns(), loading: None, text, level: "strict".into(), action: "error".into() }))
            }),
            ("Delete Documents", "tool-dialog", || tool(ToolDialog::bulk(CONN, ns(), None, true, vec![], long(), None))),
            ("Update Documents", "tool-dialog", || tool(ToolDialog::bulk(CONN, ns(), None, false, vec![], long(), None))),
        ]
    }

    /// On the dialog's heading row, right of its text.
    fn heading(a: Rect) -> Pos2 {
        Pos2::new(a.center().x + 150.0, a.top() + 16.0)
    }

    fn close(a: Rect, b: Rect) -> bool {
        (a.min - b.min).length() < 1.0 && (a.max - b.max).length() < 1.0
    }

    /// Dragged by its heading, a dialog moves with the pointer, and its
    /// text with it, the same size.
    #[test]
    fn a_dialog_moves_by_its_heading() {
        for (name, id, dialog) in dialogs() {
            let mut s = Screen::new(name, None, dialog());
            let (before, text) = (s.area(Id::new(id)), s.shown());
            s.drag_by(heading(before), vec2(-150.0, -80.0));
            let after = s.area(Id::new(id));
            assert!(close(after, before.translate(vec2(-150.0, -80.0))), "{name}: from {before:?} to {after:?}");
            assert_eq!(s.shown().top, text.top + vec2(-150.0, -80.0), "{name}: the text moved with it");
        }
    }

    /// Its bottom-right corner resizes a dialog both ways, its right and
    /// bottom edges one way each; the top-left stays, and the text takes
    /// what it gains.
    #[test]
    fn a_dialog_resizes_by_its_corner_and_edges() {
        for (name, id, dialog) in dialogs() {
            let mut s = Screen::new(name, None, dialog());
            let (a, text) = (s.area(Id::new(id)), s.shown());
            s.drag_by(a.right_bottom() - vec2(3.0, 3.0), vec2(120.0, 100.0));
            let b = s.area(Id::new(id));
            assert!(close(b, Rect::from_min_size(a.min, a.size() + vec2(120.0, 100.0))), "{name}: the corner: from {a:?} to {b:?}");
            assert!((s.shown().view.height() - text.view.height() - 100.0).abs() < 1.0, "{name}: the text is 100 taller");
            s.drag_by(Pos2::new(b.right() - 2.0, b.center().y), vec2(-60.0, 0.0));
            let c = s.area(Id::new(id));
            assert!(close(c, Rect::from_min_size(b.min, b.size() - vec2(60.0, 0.0))), "{name}: the right edge: from {b:?} to {c:?}");
            s.drag_by(Pos2::new(c.center().x, c.bottom() - 2.0), vec2(0.0, -40.0));
            let d = s.area(Id::new(id));
            assert!(close(d, Rect::from_min_size(c.min, c.size() - vec2(0.0, 40.0))), "{name}: the bottom edge: from {c:?} to {d:?}");
        }
    }

    /// Opened again, a dialog has the size it was given, in the middle of
    /// the window again.
    #[test]
    fn a_dialog_opens_at_the_size_it_was_given() {
        for (name, id, dialog) in dialogs() {
            let mut s = Screen::new(name, None, dialog());
            let a = s.area(Id::new(id));
            s.drag_by(heading(a), vec2(-100.0, -50.0));
            s.drag_by(s.area(Id::new(id)).right_bottom() - vec2(3.0, 3.0), vec2(80.0, 60.0));
            s.open(Box::new(|_| {}));
            s.open(dialog());
            let b = s.area(Id::new(id));
            assert!((b.size() - a.size() - vec2(80.0, 60.0)).length() < 1.0, "{name}: {a:?}, then {b:?}");
            assert!((b.center() - Pos2::new(600.0, 450.0)).length() < 1.0, "{name}: in the middle: {b:?}");
        }
    }

    /// Never larger than the window, also once the window shrinks, and
    /// never smaller than enough for its text to be of use.
    #[test]
    fn a_dialog_stays_inside_the_window_and_of_use() {
        for (name, id, dialog) in dialogs() {
            let mut s = Screen::new(name, None, dialog());
            s.drag_by(s.area(Id::new(id)).right_bottom() - vec2(3.0, 3.0), vec2(2_000.0, 2_000.0));
            let window = Rect::from_min_size(Pos2::ZERO, s.size);
            assert!(window.contains_rect(s.area(Id::new(id))), "{name}: {:?}", s.area(Id::new(id)));
            s.size = vec2(960.0, 600.0);
            s.frames(10);
            let small = Rect::from_min_size(Pos2::ZERO, s.size);
            assert!(small.contains_rect(s.area(Id::new(id))), "{name}, the window made smaller: {:?}", s.area(Id::new(id)));
            s.drag_by(s.area(Id::new(id)).right_bottom() - vec2(3.0, 3.0), vec2(-2_000.0, -2_000.0));
            let least = s.area(Id::new(id));
            assert!(least.width() >= 420.0, "{name}: {least:?}");
            assert!(s.shown().view.height() >= 100.0, "{name}: the text is {} tall", s.shown().view.height());
        }
    }

    /// The corner reaches a way up the right edge and along the bottom one,
    /// and the heading's row takes in the margin above it.
    #[test]
    fn a_dialog_is_grabbed_where_a_person_would() {
        for (name, id, dialog) in dialogs() {
            let mut s = Screen::new(name, None, dialog());
            let a = s.area(Id::new(id));
            s.drag_by(a.right_bottom() - vec2(2.0, 14.0), vec2(50.0, 40.0));
            let b = s.area(Id::new(id));
            assert!(close(b, Rect::from_min_size(a.min, a.size() + vec2(50.0, 40.0))), "{name}: up the right edge: from {a:?} to {b:?}");
            s.drag_by(b.right_bottom() - vec2(14.0, 2.0), vec2(-50.0, -40.0));
            let c = s.area(Id::new(id));
            assert!(close(c, Rect::from_min_size(b.min, a.size())), "{name}: along the bottom: from {b:?} to {c:?}");
            s.drag_by(Pos2::new(c.center().x, c.top() + 2.0), vec2(-100.0, -60.0));
            let d = s.area(Id::new(id));
            assert!(close(d, c.translate(vec2(-100.0, -60.0))), "{name}: above the heading: from {c:?} to {d:?}");
        }
    }

    /// Over an edge or the corner the pointer shows which way it resizes,
    /// and keeps that look while it does, also over the text.
    #[test]
    fn the_pointer_shows_what_an_edge_does() {
        let (name, id, dialog) = dialogs()[0];
        let mut s = Screen::new(name, None, dialog());
        let a = s.area(Id::new(id));
        for (at, look) in [
            (Pos2::new(a.right() - 2.0, a.center().y), CursorIcon::ResizeHorizontal),
            (Pos2::new(a.center().x, a.bottom() - 2.0), CursorIcon::ResizeVertical),
            (a.right_bottom() - vec2(3.0, 3.0), CursorIcon::ResizeNwSe),
        ] {
            s.frame(vec![Event::PointerMoved(at)]);
            assert_eq!(s.cursor, look, "{at:?}");
        }
        let text = s.shown().view.center();
        s.drag(Pos2::new(a.right() - 2.0, text.y), text);
        assert_eq!(s.cursor, CursorIcon::ResizeHorizontal, "while it resizes");
    }

    /// Under another dialog (a question, or the unlock dialog when another
    /// window locked the vault) a dialog stays as it is.
    #[test]
    fn a_dialog_under_another_stays_put() {
        let mut d = ViewDocDialog::new(&long());
        let mut s = Screen::new("View under a question", None, Box::new(move |ui| {
            _ = d.show(ui.ctx());
            egui::Modal::new(Id::new("over")).show(ui.ctx(), |ui| ui.label("A question"));
        }));
        let a = s.area(Id::new("view-doc"));
        s.drag_by(heading(a), vec2(-150.0, -80.0));
        s.drag_by(a.right_bottom() - vec2(3.0, 3.0), vec2(120.0, 100.0));
        assert!(close(s.area(Id::new("view-doc")), a), "{:?}", s.area(Id::new("view-doc")));
    }

    /// The other dialogs keep their own size.
    #[test]
    fn a_dialog_without_a_long_text_keeps_its_size() {
        let mut s = Screen::new("Import", None, tool(ToolDialog::import(ConnId(uuid::Uuid::nil()), "shop".into(), "orders".into())));
        let a = s.area(Id::new("tool-dialog"));
        s.drag_by(a.right_bottom() - vec2(3.0, 3.0), vec2(120.0, 100.0));
        s.drag_by(heading(a), vec2(-150.0, -80.0));
        assert!(close(s.area(Id::new("tool-dialog")), a), "{a:?}");
    }
}
