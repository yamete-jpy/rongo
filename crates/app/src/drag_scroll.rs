//! A drag that selects text scrolls its view: on past the edges, and by
//! the wheel. egui's scroll area does neither (it ignores the wheel while
//! anything is dragged), and its text field scrolls to the caret only when
//! a key moved it. The JSON view and the raw output, which select their
//! lines themselves (`LineSelection`), take `scroll`; every text field
//! taller than its view calls `text_field` once it is drawn.

use egui::style::ScrollAnimation;
use egui::text::CCursorRange;
use egui::text_edit::{TextEditOutput, TextEditState};
use egui::{Pos2, Rangef, Rect, Ui, Vec2, pos2, vec2};

/// How far the text moves on this frame under a selection dragged to `pos`
/// (positive: further down and right in the text). Past an edge of `view` it
/// scrolls on, faster the further past: at least 12 lines (`row_h` each) a
/// second, so that just under the view (the window often ends there) still
/// gets somewhere. The wheel is taken here too.
pub fn scroll(ui: &Ui, pos: Pos2, view: Rect, row_h: f32) -> Vec2 {
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let past = |p: f32, r: Rangef| if p < r.min { p - r.min } else { (p - r.max).max(0.0) };
    let speed = |d: f32| if d == 0.0 { 0.0 } else { d.signum() * (d.abs() * 20.0).clamp(row_h * 12.0, row_h * 400.0) };
    let mut by = vec2(speed(past(pos.x, view.x_range())), speed(past(pos.y, view.y_range()))) * dt;
    if ui.ctx().dragged_id().is_some() {
        by -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
    }
    by
}

/// After a multi-line text field is drawn (`out`) in `ui`, inside its scroll
/// area: while text is dragged over in it, scrolls it (`scroll`) and keeps
/// the selection's end on what is in view. egui puts it under the pointer,
/// on rows out of view, and leaves it where it was once the pointer is gone
/// from the window.
pub fn text_field(ui: &Ui, out: &TextEditOutput) {
    let resp = &out.response;
    let last = resp.id.with("dragged to");
    let here = resp.interact_pointer_pos();
    let pos = here.or_else(|| ui.data(|d| d.get_temp(last)));
    // Let go of, the text has moved since the frame before: its end once more.
    let (true, Some(pos)) = (resp.dragged() || resp.drag_stopped(), pos) else { return };
    let view = ui.clip_rect();
    let inside = pos2(pos.x.clamp(view.left(), view.right()), pos.y.clamp(view.top(), view.bottom() - 1.0));
    if here != Some(inside)
        && let Some(mut state) = TextEditState::load(ui.ctx(), resp.id)
        && let Some(range) = state.cursor.char_range()
    {
        let primary = out.galley.cursor_from_pos(inside - out.galley_pos);
        state.cursor.set_char_range(Some(CCursorRange { primary, ..range }));
        state.store(ui.ctx(), resp.id);
    }
    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<Pos2>(last));
        return;
    }
    ui.data_mut(|d| d.insert_temp(last, pos));
    let by = scroll(ui, pos, view, out.galley.rect.height() / out.galley.rows.len().max(1) as f32);
    if by != Vec2::ZERO {
        // At once: asked again each frame, an animation would never get
        // going. The scroll area stops at the text's ends itself.
        ui.scroll_with_delta_animation(-by, ScrollAnimation::none());
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, pos2};
    use rongo_core::bson::{Bson, doc};
    use rongo_core::{ConnId, Namespace};

    use crate::dialogs::{DocDialog, ViewDocDialog};
    use crate::editor::CodeEditor;
    use crate::test_support::{Draw, Screen, long, tool};
    use crate::tools::{ToolDialog, ToolKind};

    /// Every place a text taller than its view is selected in a text field
    /// (the JSON view and the raw output select their lines themselves:
    /// `LineSelection`, tested in `result_view::perf` and `tabs`).
    /// Each with the tab to open first, if it is on one.
    fn pages() -> Vec<(&'static str, Option<&'static str>, Draw)> {
        let ns = Namespace { db: "shop".into(), coll: "orders".into() };
        let conn = ConnId(uuid::Uuid::nil());
        let long_text = || rongo_core::format::doc_to_shell(&long(), rongo_core::format::Style::Editable);
        let mut view = ViewDocDialog::new(&long());
        let mut edit = DocDialog::edit(conn, ns.clone(), &long(), None);
        let mut script = CodeEditor::new(egui::Id::new("script"), (0..150).map(|i| format!("print({i})")).collect::<Vec<_>>().join("\n"));
        let validator = ToolKind::Validator { ns: ns.clone(), loading: None, text: long_text(), level: "strict".into(), action: "error".into() };
        let update = ToolDialog::bulk(conn, ns.clone(), None, false, vec![], doc! {}, Some(("a".into(), Bson::Document(long()))));
        vec![
            ("View Document", None, Box::new(move |ui| _ = view.show(ui.ctx()))),
            ("Edit Document", None, Box::new(move |ui| _ = edit.show(ui.ctx()))),
            ("IntelliShell's script", None, Box::new(move |ui| _ = script.ui(ui, &Vec::new, &|_| None))),
            ("Edit Value", None, tool(ToolDialog::value(conn, None, ns.clone(), Bson::Int32(1), "a".into(), &Bson::Document(long())))),
            ("Validator", None, tool(ToolDialog::new(conn, None, validator))),
            ("Delete Documents' query", None, tool(ToolDialog::bulk(conn, ns.clone(), None, true, vec![], long(), None))),
            ("Update Documents' update", Some("Update"), tool(update)),
            ("Add Index's partial filter", Some("Options"), tool(ToolDialog::index_as_new(conn, ns, vec![], &doc! { "name": "n", "key": { "a": 1 }, "partialFilterExpression": long() }))),
        ]
    }

    /// Held below the view, a drag scrolls it on to the end of the text and
    /// stops there, everything from where it began selected.
    #[test]
    fn a_drag_held_below_a_text_selects_to_its_end() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let start = s.shown();
            let from = start.near_top(80.0, 40.0);
            let anchor = start.at(from);
            let to = pos2(1_150.0, start.view.bottom() + 30.0);
            s.drag(from, to);
            let end = s.settles();
            assert!(end.top.y < start.top.y - 500.0, "{name}: scrolled by {} only", start.top.y - end.top.y);
            assert!(end.bottom() <= end.view.bottom() + 1.0, "{name}: the last row is in view");
            let all = end.galley.text().chars().count();
            assert_eq!(s.release_and_copy(to), end.text(anchor, all), "{name}");
        }
    }

    /// Upwards as well, from the end back to the beginning.
    #[test]
    fn a_drag_held_above_a_text_selects_to_its_beginning() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let view = s.shown().view;
            s.frame(vec![Event::PointerMoved(view.center())]);
            s.wheel(-9_000.0);
            let end = s.settles();
            assert!(end.bottom() <= end.view.bottom() + 1.0, "{name}: the wheel went to the end");
            let from = end.near_bottom(80.0, 40.0);
            let anchor = end.at(from);
            let to = pos2(end.view.left() + 1.0, end.view.top() - 30.0);
            s.drag(from, to);
            let start = s.settles();
            assert!(start.top.y >= start.view.top(), "{name}: the first row is in view");
            assert_eq!(s.release_and_copy(to), start.text(0, anchor), "{name}");
        }
    }

    /// The wheel scrolls in the middle of a drag, and the selection goes on
    /// to what is under the pointer then.
    #[test]
    fn the_wheel_scrolls_a_text_during_a_drag() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let start = s.shown();
            let from = start.near_top(80.0, 40.0);
            let anchor = start.at(from);
            let to = start.near_top(120.0, 70.0);
            s.drag(from, to);
            s.wheel(-600.0);
            let after = s.settles();
            assert!((start.top.y - after.top.y - 600.0).abs() < 2.0, "{name}: scrolled by {}", start.top.y - after.top.y);
            assert_eq!(s.release_and_copy(to), after.text(anchor, after.at(to)), "{name}");
        }
    }

    /// Let go of below the view, a drag has selected what is in view, not
    /// the rows under the pointer that nobody has seen.
    #[test]
    fn a_drag_let_go_below_a_text_selects_what_is_in_view() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let start = s.shown();
            let from = start.near_top(80.0, 40.0);
            let anchor = start.at(from);
            let to = pos2(from.x, start.view.bottom() + 100.0);
            s.drag(from, to);
            s.frames(10);
            s.button(to, false);
            let now = s.shown();
            assert!(now.bottom() > now.view.bottom() + 100.0, "{name}: not at the end yet");
            let last = now.at(pos2(to.x, now.view.bottom() - 1.0));
            s.copied = None;
            s.frame(vec![Event::Copy]);
            let copied = s.copied.take().unwrap_or_default().chars().count();
            // The view may move one step more once let go (here 33 points).
            let row = now.galley.rows.iter().map(|r| r.char_count_including_newline().0).max().unwrap_or(0);
            assert!((last - 3 * row..=last).contains(&(anchor + copied)), "{name}: up to character {}, the last in view is {last}", anchor + copied);
        }
    }

    /// The pointer gone from the window, the button still down: the view
    /// goes on scrolling, and the selection with it.
    #[test]
    fn a_drag_goes_on_when_the_pointer_leaves_the_window() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let start = s.shown();
            let from = start.near_top(80.0, 40.0);
            let anchor = start.at(from);
            let to = pos2(1_150.0, 905.0);
            s.drag(from, to);
            s.frame(vec![Event::PointerGone]);
            let end = s.settles();
            assert!(end.bottom() <= end.view.bottom() + 1.0, "{name}: scrolled to the end");
            let all = end.galley.text().chars().count();
            assert_eq!(s.release_and_copy(to), end.text(anchor, all), "{name}");
        }
    }

    /// A drag that stays inside the view scrolls nothing.
    #[test]
    fn a_drag_inside_a_text_leaves_it_still() {
        for (name, tab, draw) in pages() {
            let mut s = Screen::new(name, tab, draw);
            let start = s.shown();
            let (from, to) = (start.near_top(80.0, 20.0), start.near_bottom(120.0, 4.0));
            s.drag(from, to);
            s.frames(30);
            let now = s.shown();
            assert_eq!(now.top, start.top, "{name}");
            assert_eq!(s.release_and_copy(to), start.text(start.at(from), start.at(to)), "{name}");
        }
    }}
