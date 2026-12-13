//! The text selected in a `line_view`: the JSON view's, and the shell's raw output's.

use std::ops::Range;
use std::sync::Arc;

use egui::text::CCursor;
use egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
use egui::{Pos2, Sense, Ui, Vec2, vec2};

use super::json_text::TextLines;

/// A place in the text: a line, and a byte of it (where a character begins).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub(crate) struct Place {
    pub line: usize,
    pub byte: usize,
}

/// The text selected in a line view, in view or not. egui's own selection
/// of labels can't hold it: it lets go as soon as either end is scrolled
/// out of view (only the lines in view are laid out), and its scroll area
/// neither follows a drag past its edge nor takes the wheel during one.
#[derive(Default)]
pub(crate) struct LineSelection {
    /// Where it began and where it reaches, in either order. The same place
    /// twice after a click: nothing is selected, and ⇧click extends from it.
    ends: Option<(Place, Place)>,
    /// While the press that began it is down: where the pointer was last.
    /// (It may leave the window; the view goes on scrolling.)
    drag: Option<Pos2>,
}

impl LineSelection {
    /// From `a` to `b`, as a drag from one to the other leaves it.
    #[cfg(test)]
    pub(crate) fn between(a: Place, b: Place) -> Self {
        Self { ends: Some((a, b)), ..Default::default() }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Nothing is selected.
    pub(crate) fn is_empty(&self) -> bool {
        self.range().is_none()
    }

    /// The two ends in the text's order, when there is text between them.
    fn range(&self) -> Option<(Place, Place)> {
        let (a, b) = self.ends?;
        (a != b).then_some((a.min(b), a.max(b)))
    }

    /// The bytes of line `i` (`len` long) that are selected, and whether the
    /// selection goes on into the next line. `None` on a line it doesn't touch.
    pub(crate) fn in_line(&self, i: usize, len: usize) -> Option<(Range<usize>, bool)> {
        let (a, b) = self.range()?;
        if i < a.line || i > b.line {
            return None;
        }
        let from = if i == a.line { a.byte.min(len) } else { 0 };
        let to = if i == b.line { b.byte.min(len) } else { len };
        Some((from..to.max(from), i < b.line))
    }

    /// The selected text, its lines joined by `\n`; `None` when nothing is
    /// selected. Ends the text no longer reaches (they are cleared when the
    /// text changes; this only keeps a missed case from panicking) stop at
    /// its end.
    pub(crate) fn text(&self, lines: &TextLines) -> Option<String> {
        let (a, b) = self.range()?;
        let all = lines.text();
        // A place as a byte of the whole text.
        let at = |p: Place| {
            let Some(&line) = lines.starts.get(p.line) else { return all.len() };
            let end = lines.starts.get(p.line + 1).map_or(all.len(), |next| next - 1);
            all.floor_char_boundary((line + p.byte).min(end))
        };
        let (from, to) = (at(a), at(b));
        (from < to).then(|| all[from..to].to_owned())
    }

    /// The pointer's part, inside the scroll area: `ui` is the one the lines
    /// in view are laid out in, `first` the first of them, each `row_h`
    /// tall; `galley` lays a line out as it is drawn. A press begins a
    /// selection (⇧: moves its end), a drag moves its end, a double click
    /// takes the word and a triple click the line. It also scrolls the
    /// view: on, while a drag is held past an edge, and by the wheel during
    /// a drag (egui's scroll area ignores it while anything is dragged).
    pub(crate) fn pointer(&mut self, ui: &Ui, lines: &TextLines, first: usize, row_h: f32, galley: impl Fn(usize) -> Arc<egui::Galley>) {
        let view = ui.clip_rect();
        // One widget for the whole view, never one a line: egui keeps what
        // it knows of every widget that takes focus, so no FOCUSABLE either.
        let resp = ui.interact(view, ui.id().with("select"), Sense::CLICK | Sense::DRAG);
        if lines.len() == 0 {
            return;
        }
        let origin = ui.max_rect().left_top();
        // The place nearest to a point on screen, which is kept inside the
        // view: the lines outside it aren't laid out.
        let place = |pos: Pos2| {
            let x = pos.x.clamp(view.left(), view.right());
            let y = pos.y.clamp(view.top(), view.bottom() - 1.0);
            let line = first + ((y - origin.y) / row_h).floor().max(0.0) as usize;
            if line >= lines.len() {
                let last = lines.len() - 1;
                return Place { line: last, byte: lines.line(last).len() };
            }
            let chars = galley(line).cursor_from_pos(vec2(x - origin.x, row_h / 2.0)).index.0;
            Place { line, byte: byte_at(lines.line(line), chars) }
        };
        let (pressed, down, shift, latest) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift, i.pointer.latest_pos()));
        if (resp.hovered() || self.drag.is_some()) && ui.is_enabled() {
            ui.set_cursor_icon(egui::CursorIcon::Text);
        }
        if pressed
            && resp.is_pointer_button_down_on()
            && let Some(pos) = latest
        {
            let at = place(pos);
            self.ends = Some(match self.ends {
                Some((from, _)) if shift => (from, at),
                _ => (at, at),
            });
            self.drag = Some(pos);
            // A text field gives up the keys only to a click, and a drag
            // isn't one: without this ⌘C after a drag would still be the
            // find bar's (or the shell editor's), and copy nothing.
            if let Some(id) = ui.memory(|m| m.focused()) {
                ui.memory_mut(|m| m.surrender_focus(id));
            }
        }
        if !down {
            self.drag = None;
        }
        if let Some(last) = self.drag {
            let pos = latest.unwrap_or(last);
            self.drag = Some(pos);
            if let Some(ends) = &mut self.ends {
                ends.1 = place(pos);
            }
            // Past an edge the view scrolls on, faster the further past:
            // at least 12 lines a second, so that just under the view (the
            // window often ends there) still gets somewhere.
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            let past = |p: f32, r: egui::Rangef| if p < r.min { p - r.min } else { (p - r.max).max(0.0) };
            let speed = |d: f32| if d == 0.0 { 0.0 } else { d.signum() * (d.abs() * 20.0).clamp(row_h * 12.0, row_h * 400.0) };
            let mut scroll = vec2(speed(past(pos.x, view.x_range())), speed(past(pos.y, view.y_range()))) * dt;
            if ui.ctx().dragged_id().is_some() {
                scroll -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
            }
            // Asked of the scroll area this way, a view that follows its
            // end (the raw output) lets go of it, and the area stops at
            // its ends itself (it must not be animated: `line_view`).
            if scroll != Vec2::ZERO {
                ui.scroll_with_delta(-scroll);
            }
        }
        if let Some(pos) = latest.filter(|_| resp.double_clicked() || resp.triple_clicked()) {
            let Place { line, byte } = place(pos);
            let text = lines.line(line);
            let ends = if resp.triple_clicked() {
                (0, text.len())
            } else {
                // The word as egui's own text fields and labels take it.
                let at = CCursor::new(text[..byte].chars().count());
                (byte_at(text, ccursor_previous_word(text, at).index.0), byte_at(text, ccursor_next_word(text, at).index.0))
            };
            self.ends = Some((Place { line, byte: ends.0 }, Place { line, byte: ends.1 }));
        }
    }
}

/// The byte of `text` where its `chars`th character begins (its end, past the last).
fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(b, _)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines() -> TextLines {
        TextLines::from_lines(&["{", "    \"ชื่อ\" : \"ก\",", "", "    \"n\" : 1", "}"])
    }

    fn selection(a: (usize, usize), b: (usize, usize)) -> LineSelection {
        LineSelection::between(Place { line: a.0, byte: a.1 }, Place { line: b.0, byte: b.1 })
    }

    /// The text between the two ends, whichever of them came first: lines
    /// joined by `\n`, a blank line blank (it is drawn as a space).
    #[test]
    fn the_text_between_the_ends() {
        let lines = lines();
        assert_eq!(selection((1, 4), (3, 7)).text(&lines).as_deref(), Some("\"ชื่อ\" : \"ก\",\n\n    \"n\""));
        assert_eq!(selection((3, 7), (1, 4)).text(&lines).as_deref(), Some("\"ชื่อ\" : \"ก\",\n\n    \"n\""), "dragged upwards");
        assert_eq!(selection((3, 4), (3, 7)).text(&lines).as_deref(), Some("\"n\""), "inside one line");
        assert_eq!(selection((0, 0), (4, 1)).text(&lines).as_deref(), Some(lines.text()), "all of it");
        assert_eq!(selection((1, 27), (2, 0)).text(&lines).as_deref(), Some("\n"), "only the end of a line");
    }

    /// A click selects nothing (it is where a ⇧click extends from).
    #[test]
    fn a_click_selects_nothing() {
        let lines = lines();
        assert!(LineSelection::default().is_empty() && LineSelection::default().text(&lines).is_none());
        let clicked = selection((1, 4), (1, 4));
        assert!(clicked.is_empty() && clicked.text(&lines).is_none());
        assert_eq!(clicked.in_line(1, 27), None);
        assert!(!selection((1, 4), (1, 5)).is_empty());
    }

    /// Which bytes of each line are marked, and whether the mark goes on
    /// into the next line (a blank line then shows it).
    #[test]
    fn the_bytes_of_each_line() {
        let s = selection((3, 7), (1, 4));
        assert_eq!(s.in_line(0, 1), None);
        assert_eq!(s.in_line(1, 27), Some((4..27, true)));
        assert_eq!(s.in_line(2, 0), Some((0..0, true)));
        assert_eq!(s.in_line(3, 11), Some((0..7, false)));
        assert_eq!(s.in_line(4, 1), None);
        assert_eq!(selection((3, 4), (3, 7)).in_line(3, 11), Some((4..7, false)));
    }

    /// Ends the text no longer reaches (a shorter text, a place inside a
    /// character) never panic: they stop at the text's or the line's end,
    /// and at the character's beginning.
    #[test]
    fn ends_outside_the_text_stop_at_its_end() {
        let lines = lines();
        assert_eq!(selection((3, 4), (900, 5)).text(&lines).as_deref(), Some("\"n\" : 1\n}"));
        assert_eq!(selection((3, 4), (3, 500)).text(&lines).as_deref(), Some("\"n\" : 1"));
        assert_eq!(selection((700, 1), (900, 5)).text(&lines), None);
        assert_eq!(selection((1, 4), (1, 9)).text(&lines).as_deref(), Some("\"ช"), "byte 9 is inside ื");
        assert_eq!(selection((0, 0), (0, 1)).text(&TextLines::default()), None);
        assert_eq!(selection((3, 4), (3, 500)).in_line(3, 11), Some((4..11, false)));
    }

    #[test]
    fn a_character_number_as_a_byte() {
        assert_eq!((byte_at("กา b", 0), byte_at("กา b", 1), byte_at("กา b", 2), byte_at("กา b", 4), byte_at("กา b", 9)), (0, 3, 6, 8, 8));
    }
}
