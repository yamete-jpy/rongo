//! Helpers the app's tests share: a temporary folder and vault, a
//! Keychain in memory, a dialog on screen, a click outside it, a long
//! driver error, keys and typing in a harness, what a find bar says
//! and marks, and a page with a long text driven frame by frame (`Screen`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rongo_core::profile::SecretBackend;
use rongo_core::vault::{KdfParams, Vault};
use rongo_core::{CoreError, CoreResult};

/// The master password of every test vault.
pub const TEST_PASSWORD: &str = "test-password";

/// A folder of its own in the temporary folder, removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("rongo-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        TempDir(dir)
    }

    pub fn vault(&self) -> PathBuf {
        self.0.join("vault")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A vault of its own, quick to open (`KdfParams::TEST`), set with `TEST_PASSWORD`.
pub fn temp_vault() -> (TempDir, Arc<Vault>) {
    let t = TempDir::new();
    let v = Vault::create(t.vault(), TEST_PASSWORD, KdfParams::TEST, Default::default()).expect("a test vault");
    (t, Arc::new(v))
}

/// The account of the one Keychain item older versions kept every secret in.
pub const KEYCHAIN_VAULT: &str = "vault";

/// A Keychain in memory: the app's tests never touch the real one. With
/// `refuse`, every delete fails, as when macOS asked and the user said no.
#[derive(Default)]
pub struct Mem {
    items: Mutex<HashMap<String, String>>,
    refuse: bool,
}

impl Mem {
    /// One whose every delete fails.
    pub fn refusing() -> Self {
        Self { refuse: true, ..Self::default() }
    }

    pub fn put(&self, account: &str, value: &str) {
        self.items.lock().unwrap().insert(account.into(), value.into());
    }

    pub fn accounts(&self) -> Vec<String> {
        let mut names: Vec<String> = self.items.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }
}

impl SecretBackend for Mem {
    fn read(&self, account: &str) -> CoreResult<Option<String>> {
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn delete(&self, account: &str) -> CoreResult<()> {
        if self.refuse {
            return Err(CoreError::Other("keychain: the user said no".into()));
        }
        self.items.lock().unwrap().remove(account);
        Ok(())
    }
}

/// Tests: a click on a dialog's backdrop (the window's top-left corner,
/// outside any centred dialog), as press and release on separate frames.
pub fn click_outside<S>(h: &mut egui_kittest::Harness<'_, S>) {
    let at = egui::pos2(4.0, 4.0);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(1);
    h.event(button(true));
    h.run_steps(1);
    h.event(button(false));
    h.run_steps(2);
}

/// `state` on screen in a window of `size`, drawn by `draw` with the app's
/// theme, after `frames` frames: a dialog driven as the app drives it.
pub fn harness<S: 'static>(size: egui::Vec2, frames: usize, state: S, mut draw: impl FnMut(&egui::Context, &mut S) + 'static) -> egui_kittest::Harness<'static, S> {
    let mut h = egui_kittest::Harness::builder().with_size(size).build_ui_state(
        move |ui, s: &mut S| {
            crate::theme::install(ui.ctx());
            draw(ui.ctx(), s);
        },
        state,
    );
    h.run_steps(frames);
    h
}

/// Whether the widget labelled `label` is disabled.
pub fn disabled<S>(h: &egui_kittest::Harness<'_, S>, label: &str) -> bool {
    use egui_kittest::kittest::{NodeT, Queryable};
    h.get_by_label(label).accesskit_node().is_disabled()
}

/// What the driver says when no member of a three-node replica set
/// answers: one paragraph, several hundred characters.
pub fn long_driver_error() -> String {
    let server = |n| format!("{{ Address: node-{n}.cluster.example.net:27017, Type: Unknown, Error: Kind: I/O error: failed to lookup address information: nodename nor servname provided, or not known, labels: {{}} }}");
    format!(
        "timed out: Server selection timeout: No available servers. Topology: {{ Type: ReplicaSetNoPrimary, Set Name: rs0, Servers: [ {}, {}, {} ] }}, labels: {{}}",
        server(0),
        server(1),
        server(2)
    )
}

/// Every shape the last frame drew, `Shape::Vec`s opened, with the
/// clip it was drawn in.
pub fn flat_shapes<S>(h: &egui_kittest::Harness<'_, S>) -> Vec<(egui::Rect, egui::Shape)> {
    fn open(clip: egui::Rect, s: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Shape)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| open(clip, s, out)),
            s => out.push((clip, s.clone())),
        }
    }
    let mut out = Vec::new();
    for c in &h.output().shapes {
        open(c.clip_rect, &c.shape, &mut out);
    }
    out
}

/// What a find bar says: "n of m" or "No matches", if anything.
pub fn find_count<S>(h: &egui_kittest::Harness<'_, S>) -> Option<String> {
    flat_shapes(h).into_iter().find_map(|(_, s)| match s {
        egui::Shape::Text(t) if t.galley.text() == "No matches" || (t.galley.text().contains(" of ") && t.galley.text().starts_with(|c: char| c.is_ascii_digit())) => Some(t.galley.text().to_string()),
        _ => None,
    })
}

/// The find marks the last frame drew behind a text: the matches, then
/// the current one, each as (its rect, the clip it is drawn in).
pub type Marks = Vec<(egui::Rect, egui::Rect)>;
pub fn find_marks<S>(h: &egui_kittest::Harness<'_, S>) -> (Marks, Marks) {
    let (mut others, mut current) = (Vec::new(), Vec::new());
    for (clip, s) in flat_shapes(h) {
        if let egui::Shape::Rect(r) = s {
            if r.fill == crate::theme::FIND_MATCH {
                others.push((r.rect, clip));
            } else if r.fill == crate::theme::FIND_CURRENT {
                current.push((r.rect, clip));
            }
        }
    }
    (others, current)
}

/// `key` pressed with `modifiers`, then two frames.
pub fn press<S>(h: &mut egui_kittest::Harness<'_, S>, modifiers: egui::Modifiers, key: egui::Key) {
    h.key_press_modifiers(modifiers, key);
    h.run_steps(2);
}

/// Types `text` into the focused field.
pub fn type_in<S>(h: &mut egui_kittest::Harness<'_, S>, text: &str) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
}

// ---------------------------------------------------------------- a page driven frame by frame

use egui::{Event, Galley, Modifiers, PointerButton, Pos2, Rect, Ui, Vec2, pos2, vec2};
use rongo_core::bson::{Bson, Document};

use crate::tools::ToolDialog;

pub type Draw = Box<dyn FnMut(&mut Ui)>;

/// A document whose text is far taller than its view: 150 rows (some 60 where it is written on one line and wrapped).
pub fn long() -> Document {
    (0..148).map(|i| (format!("field_{i}"), Bson::from(format!("value {i}")))).collect()
}

pub fn tool(mut d: ToolDialog) -> Draw {
    Box::new(move |ui| _ = d.show(ui.ctx()))
}

/// A page in a window, driven a 60th of a second at a time, with a text
/// taller than its view on it (or several, the first such text).
pub struct Screen {
    name: &'static str,
    pub ctx: egui::Context,
    draw: Draw,
    now: f64,
    /// The window's size: 1200 × 900 unless changed.
    pub size: Vec2,
    pub copied: Option<String>,
    /// The pointer's look the last frame asked for.
    pub cursor: egui::CursorIcon,
}

/// The long text as a frame drew it.
pub struct Shown {
    pub view: Rect,
    pub top: Pos2,
    pub galley: Arc<Galley>,
}

impl Shown {
    pub fn bottom(&self) -> f32 {
        self.top.y + self.galley.rect.height()
    }

    /// On the text: so far from the left of the view, and from the top
    /// of the part of the text in view (in Add Index the tab scrolls,
    /// and other fields are above the text), or from its bottom.
    pub fn near_top(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.view.left() + x, self.view.top().max(self.top.y) + y)
    }

    pub fn near_bottom(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.view.left() + x, self.view.bottom().min(self.bottom()) - y)
    }

    /// The place in the text at a point on screen, in characters.
    pub fn at(&self, p: Pos2) -> usize {
        self.galley.cursor_from_pos(p - self.top).index.0
    }

    pub fn text(&self, a: usize, b: usize) -> String {
        self.galley.text().chars().skip(a).take(b - a).collect()
    }
}

impl Screen {
    pub fn new(name: &'static str, tab: Option<&'static str>, draw: Draw) -> Self {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut s = Self { name, ctx, draw, now: 10.0, size: vec2(1200.0, 900.0), copied: None, cursor: egui::CursorIcon::Default };
        // A dialog takes a moment to come to rest where it opens.
        s.frames(40);
        if let Some(tab) = tab {
            let tab = s.draw(vec![]).iter().find_map(|(_, p, g)| (g.text() == tab).then(|| *p + g.rect.center().to_vec2())).expect("the tab");
            s.frame(vec![Event::PointerMoved(tab)]);
            s.button(tab, true);
            s.button(tab, false);
            s.frames(40);
        }
        // Add Index's is low on its tab: scroll down to it, as a person would.
        if let Some(t) = s.frame(vec![])
            && t.view.bottom() - t.view.top().max(t.top.y) < 100.0
        {
            s.frame(vec![Event::PointerMoved(t.near_top(80.0, 10.0))]);
            s.wheel(-300.0);
        }
        s
    }

    pub fn draw(&mut self, events: Vec<Event>) -> Vec<(Rect, Pos2, Arc<Galley>)> {
        fn texts(clip: Rect, s: &egui::Shape, out: &mut Vec<(Rect, Pos2, Arc<Galley>)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(clip, s, out)),
                egui::Shape::Text(t) => out.push((clip, t.pos, t.galley.clone())),
                _ => {}
            }
        }
        self.now += 1.0 / 60.0;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), time: Some(self.now), events, ..Default::default() };
        let draw = &mut self.draw;
        let mut out = self.ctx.run_ui(input, |ui| draw(ui));
        out.textures_delta.clear();
        self.cursor = out.platform_output.cursor_icon;
        if let Some(t) = out.platform_output.commands.iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }) {
            self.copied = Some(t);
        }
        let mut all = Vec::new();
        out.shapes.iter().for_each(|c| texts(c.clip_rect, &c.shape, &mut all));
        all
    }

    pub fn frame(&mut self, events: Vec<Event>) -> Option<Shown> {
        self.draw(events).into_iter().find(|(_, _, g)| g.rows.len() > 40).map(|(view, top, galley)| Shown { view, top, galley })
    }

    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    pub fn shown(&mut self) -> Shown {
        let name = self.name;
        self.frame(vec![]).unwrap_or_else(|| panic!("{name}: the long text is drawn"))
    }

    pub fn button(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }

    /// Press at `from`, then move to `to`, the button still down.
    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        self.frame(vec![Event::PointerMoved(to)]);
    }

    pub fn wheel(&mut self, y: f32) {
        self.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, modifiers: Modifiers::NONE }]);
        self.frames(20);
    }

    /// The text stays where it is from here on: where that is.
    pub fn settles(&mut self) -> Shown {
        let mut last = self.shown();
        for _ in 0..1_200 {
            let next = self.shown();
            if next.top == last.top {
                let name = self.name;
                for _ in 0..30 {
                    assert_eq!(self.shown().top, next.top, "{name}: the text jumps");
                }
                return next;
            }
            last = next;
        }
        panic!("{}: still scrolling after 20 s", self.name);
    }

    /// Another page in its place, in the same window (egui's memory kept),
    /// come to rest.
    pub fn open(&mut self, draw: Draw) {
        self.draw = draw;
        self.frames(40);
    }

    /// Press at `from`, move by `by`, let go, and let the page come to rest.
    pub fn drag_by(&mut self, from: Pos2, by: Vec2) {
        self.drag(from, from + by / 2.0);
        self.frame(vec![Event::PointerMoved(from + by)]);
        self.button(from + by, false);
        self.frames(5);
    }

    /// Where the dialog (an `Area`'s id) was drawn on the last frame.
    pub fn area(&self, id: egui::Id) -> Rect {
        let name = self.name;
        self.ctx.memory(|m| m.area_rect(id)).unwrap_or_else(|| panic!("{name}: the dialog is drawn"))
    }

    pub fn release_and_copy(&mut self, at: Pos2) -> String {
        self.button(at, false);
        self.frames(2);
        self.copied = None;
        self.frame(vec![Event::Copy]);
        self.copied.take().unwrap_or_default()
    }
}
