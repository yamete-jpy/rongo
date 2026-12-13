//! A collection's header sort, which the app remembers: through Run, in a
//! new tab, in IntelliShell's results and (a saved connection's) after a
//! restart, in `view_state.json`.

use super::*;
use crate::tabs::ShellTab;
use crate::test_support::TempDir;
use crate::view_state::ViewState;
use rongo_core::mock::TEST_DB;

/// The demo's providers in the order they were put in, which is by `code`
/// (and by `rate`).
const CODES: [&str; 8] = ["ALPHA", "BRAVO", "CHARLIE", "DELTA", "ECHO", "FOXTROT", "GOLF", "HOTEL"];

fn providers() -> Namespace {
    Namespace::new(TEST_DB, "providers")
}

/// `CODES` from HOTEL to ALPHA: sorted by `code`, descending.
fn down() -> Vec<&'static str> {
    CODES.iter().rev().copied().collect()
}

fn by_code_down() -> Option<(String, i32)> {
    Some(("code".to_string(), -1))
}

/// One frame of the app with `events`.
fn run(ctx: &egui::Context, app: &mut RongoApp, events: Vec<egui::Event>) {
    let mut frame = eframe::Frame::_new_kittest();
    let input = egui::RawInput { events, ..frame_input() };
    let mut out = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
    out.textures_delta.clear();
}

fn codes_of(docs: Vec<Document>) -> Vec<String> {
    docs.iter().map(|d| d.get_str("code").unwrap_or("?").to_string()).collect()
}

/// The `code`s of the collection tab on screen, row by row, once its page is in.
fn codes(app: &RongoApp) -> Option<Vec<String>> {
    match &app.tabs[app.active_tab].kind {
        TabKind::Collection(c) => c.view.shown().map(codes_of),
        _ => None,
    }
}

/// Opens the providers' tab and waits for its page.
fn open_providers(ctx: &egui::Context, app: &mut RongoApp, cid: ConnId) {
    app.open_collection(cid, providers());
    step_until(ctx, app, "the providers' page is shown", |a| codes(a).is_some());
}

/// Two clicks on the header `code`: its rows then go from HOTEL to ALPHA.
fn sort_down(ctx: &egui::Context, app: &mut RongoApp) {
    for _ in 0..2 {
        click_text(ctx, app, "the header code", |t| t == "code");
    }
}

/// The right-click menu of the cell showing `cell`, its Column submenu
/// (opened by the pointer over it) and that submenu's `item`.
fn column_menu(ctx: &egui::Context, app: &mut RongoApp, cell: &str, item: &str) {
    click_text_with(ctx, app, "the cell", egui::PointerButton::Secondary, |t| t.contains(cell));
    let mut frame = eframe::Frame::_new_kittest();
    let mut out = ctx.run_ui(frame_input(), |ui| eframe::App::ui(app, ui, &mut frame));
    out.textures_delta.clear();
    let column = text_shapes(&out).find(|t| t.galley.text().ends_with("Column")).map(|t| t.galley.rect.translate(t.pos.to_vec2()).center()).expect("Column in the menu");
    for _ in 0..3 {
        run(ctx, app, vec![egui::Event::PointerMoved(column)]);
    }
    click_text(ctx, app, item, |t| t.ends_with(item));
}

/// Run in the collection tab's query bar, and its page.
fn click_run(ctx: &egui::Context, app: &mut RongoApp) {
    click_text(ctx, app, "Run", |t| t.ends_with("  Run"));
    step_until(ctx, app, "the page is in again", |a| codes(a).is_some());
}

/// One more provider, put in behind the app's back: a page that has it
/// was fetched after it.
fn add_mike(ctx: &egui::Context, app: &mut RongoApp, cid: ConnId) {
    step_until(ctx, app, "nothing is waited for", |a| a.requests.pending.is_empty());
    let added = ask_core(app, cid, Command::InsertMany { ns: providers(), docs: vec![doc! { "_id": 1, "code": "MIKE", "rate": 2.0 }] });
    assert!(!matches!(added, Event::Failed(_)), "{added:?}");
}

/// Where a test app keeps the sorts.
fn view_state_file(app: &RongoApp) -> std::path::PathBuf {
    app.settings_path.as_ref().expect("a test folder").with_file_name("view_state.json")
}

/// The sort the file has for the providers.
fn in_file(app: &RongoApp, cid: ConnId) -> Option<(String, i32)> {
    ViewState::load(Some(view_state_file(app))).sort(cid, &providers())
}

/// A header sort is the user's order for that collection: Run fetches the
/// page again and it lands in that order, and so does the first page of a
/// new tab on the collection.
#[test]
fn a_header_sort_survives_run_and_a_new_tab() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap(), CODES);
    sort_down(&ctx, &mut app);
    assert_eq!(codes(&app).unwrap(), down());
    assert_eq!(in_file(&app, cid), by_code_down(), "a saved connection's is in the file");

    add_mike(&ctx, &mut app, cid);
    click_run(&ctx, &mut app);
    let with_mike: Vec<&str> = ["MIKE"].into_iter().chain(down()).collect();
    assert_eq!(codes(&app).unwrap(), with_mike, "the new page, in the header's order");

    app.close_tab(app.active_tab);
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap(), with_mike, "a new tab starts in it");

    // The third click takes the sort off, for the next tab too.
    click_text(&ctx, &mut app, "the header code", |t| t == "code");
    assert_eq!(in_file(&app, cid), None);
    app.close_tab(app.active_tab);
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap()[..2], ["ALPHA", "BRAVO"], "the order the server sent");
}

/// The Sort field is the user's order too, and the later one: a Sort that
/// changed takes the header sort's place for good. Run with the Sort as
/// it was keeps a header sort made over it.
#[test]
fn a_changed_sort_field_forgets_the_header_sort() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    sort_down(&ctx, &mut app);
    assert_eq!(codes(&app).unwrap(), down());

    click_text(&ctx, &mut app, "the Sort field", |t| t == "{ _id: -1 }");
    run(&ctx, &mut app, vec![egui::Event::Text("{ rate: 1 }".into())]);
    run(&ctx, &mut app, vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    run(&ctx, &mut app, vec![]);
    step_until(&ctx, &mut app, "the sorted page is in", |a| codes(a).is_some());
    assert_eq!(codes(&app).unwrap(), CODES, "the server's order by rate, not the header's by code");
    assert_eq!((app.view_state.sort(cid, &providers()), in_file(&app, cid)), (None, None), "forgotten here and in the file");

    // A header sort over that Sort stays through Run: the Sort did not change.
    sort_down(&ctx, &mut app);
    add_mike(&ctx, &mut app, cid);
    click_run(&ctx, &mut app);
    let with_mike: Vec<&str> = ["MIKE"].into_iter().chain(down()).collect();
    assert_eq!(codes(&app).unwrap(), with_mike);

    // Clear empties the Sort: a change.
    click_text(&ctx, &mut app, "Clear", |t| t == "Clear");
    step_until(&ctx, &mut app, "the page is in again", |a| codes(a).is_some());
    assert_eq!(codes(&app).unwrap()[..2], ["ALPHA", "BRAVO"]);
    assert_eq!(in_file(&app, cid), None);
}

/// The column menu's Sort Collection sorts on the server: that order takes
/// the header sort's place, and no header sort comes back with the page.
#[test]
fn sort_collection_forgets_the_header_sort() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    sort_down(&ctx, &mut app);
    assert_eq!(in_file(&app, cid), by_code_down());

    column_menu(&ctx, &mut app, "HOTEL", "Sort Collection Ascending");
    step_until(&ctx, &mut app, "the sorted page is in", |a| codes(a).is_some());

    assert_eq!(codes(&app).unwrap(), CODES, "by code, ascending: the server's order");
    assert_eq!((app.view_state.sort(cid, &providers()), in_file(&app, cid)), (None, None));
    click_run(&ctx, &mut app);
    assert_eq!(codes(&app).unwrap(), CODES);
}

/// A saved connection's sorts are in a file: the app started again (the
/// folder's files, with a demo server of its own) shows the first page of
/// the collection sorted.
#[test]
fn a_restarted_app_starts_sorted() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    sort_down(&ctx, &mut app);
    let temp = TempDir::new();
    for file in ["profiles.json", "view_state.json"] {
        std::fs::copy(view_state_file(&app).with_file_name(file), temp.0.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
    }
    drop(app);
    drop(ctx);

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = RongoApp::new_in(&cc, runtime(true), true, temp);
    step_until(&ctx, &mut app, "the demo connection connects", |a| matches!(a.conns.get(&cid).map(|c| &c.status), Some(Status::Connected(_))));
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap(), down(), "the first page lands sorted");
}

/// The demo server is not a saved connection: its sort lasts while the
/// app runs, and nothing is written.
#[test]
fn an_unsaved_connections_sort_lasts_the_run() {
    let (ctx, mut app) = test_app(true);
    let cid = ConnectionProfile::mock().conn_id();
    step_until(&ctx, &mut app, "the demo connection connects", |a| matches!(a.conns.get(&cid).map(|c| &c.status), Some(Status::Connected(_))));
    open_providers(&ctx, &mut app, cid);
    sort_down(&ctx, &mut app);
    app.close_tab(app.active_tab);
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap(), down(), "a new tab, this run");
    assert!(!view_state_file(&app).exists(), "nothing is written");
}

/// A deleted connection's sorts go from the file with it.
#[test]
fn a_deleted_connection_takes_its_sorts() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    sort_down(&ctx, &mut app);
    assert_eq!(in_file(&app, cid), by_code_down());
    app.delete_profile(cid.0, false);
    assert_eq!((app.view_state.sort(cid, &providers()), in_file(&app, cid)), (None, None));
}

/// The file can't be written: the sort still works in this window, through
/// Run too, and a toast says once that it won't be there next time.
#[test]
fn a_sort_that_cannot_be_saved_is_said() {
    let (ctx, mut app, cid) = connected_mock_app();
    open_providers(&ctx, &mut app, cid);
    // A folder with something in it where the file goes: nothing is renamed over that.
    std::fs::create_dir_all(view_state_file(&app).join("in the way")).unwrap();
    sort_down(&ctx, &mut app);
    assert_eq!(codes(&app).unwrap(), down());
    let said: Vec<String> = toast_texts(&app).into_iter().filter(|t| t.contains("sort")).collect();
    assert_eq!(said.len(), 1, "once, for two clicks: {said:?}");
    assert!(said[0].contains("could not be saved") && said[0].contains("view_state.json"), "{said:?}");
    add_mike(&ctx, &mut app, cid);
    click_run(&ctx, &mut app);
    assert_eq!(codes(&app).unwrap()[..2], ["MIKE", "HOTEL"], "still sorted, here");
}

// ------------------------------------------------------------ IntelliShell

/// The demo connected and its own script done, then a shell tab on screen
/// whose `script` has run: the app and the tab's id.
fn shell_ran(script: &str) -> (egui::Context, RongoApp, ConnId, u64) {
    let (ctx, mut app, cid) = connected_mock_app();
    step_until(&ctx, &mut app, "the demo script finishes", |a| !a.tabs.iter().any(|t| matches!(&t.kind, TabKind::Shell(s) if s.is_running() || s.run_when_ready)));
    app.open_shell(cid, Some(TEST_DB.into()), Some(format!("{script}\n")));
    let id = app.tabs.last().unwrap().id;
    run_script(&ctx, &mut app, id);
    (ctx, app, cid, id)
}

fn shell(app: &RongoApp, id: u64) -> Option<&ShellTab> {
    app.tabs.iter().find(|t| t.id == id).and_then(|t| match &t.kind {
        TabKind::Shell(s) => Some(&**s),
        _ => None,
    })
}

/// The `code`s of the shell tab's first result, once its script has run
/// and the result's rows are in.
fn shell_codes(app: &RongoApp, id: u64) -> Option<Vec<String>> {
    let s = shell(app, id).filter(|s| !s.is_running() && !s.run_when_ready)?;
    s.results.first()?.view.shown().map(codes_of)
}

/// Runs the tab's whole script and waits for its result.
fn run_script(ctx: &egui::Context, app: &mut RongoApp, id: u64) {
    for t in &mut app.tabs {
        if let TabKind::Shell(s) = &mut t.kind
            && t.id == id
        {
            s.run_when_ready = true;
        }
    }
    // The run starts in a frame: the last run's result goes with it.
    run(ctx, app, vec![]);
    step_until(ctx, app, "the script ran", |a| a.requests.pending.is_empty() && shell_codes(a, id).is_some());
}

/// IntelliShell's find() result reads the collection as its tab does: the
/// script run again shows it in the collection's remembered order, and a
/// header click in the result is remembered for the collection.
#[test]
fn a_shell_find_result_is_sorted_again_after_a_rerun() {
    let (ctx, mut app, cid, id) = shell_ran("db.getCollection(\"providers\").find({})");
    assert_eq!(shell_codes(&app, id).unwrap(), CODES);
    sort_down(&ctx, &mut app);
    assert_eq!(shell_codes(&app, id).unwrap(), down());
    assert_eq!(in_file(&app, cid), by_code_down(), "the collection's sort");

    let before = shell(&app, id).unwrap().results[0].view.id;
    run_script(&ctx, &mut app, id);
    assert_ne!(shell(&app, id).unwrap().results[0].view.id, before, "a new result");
    assert_eq!(shell_codes(&app, id).unwrap(), down(), "in the same order");

    // And the collection's own tab starts in it.
    open_providers(&ctx, &mut app, cid);
    assert_eq!(codes(&app).unwrap(), down());
}

/// An aggregation's result is no collection: its sort is kept for the
/// result at that line while the tab is open, and never written.
#[test]
fn a_shell_aggregate_keeps_its_sort_while_the_tab_is_open() {
    let (ctx, mut app, cid, id) = shell_ran("db.getCollection(\"providers\").aggregate([{ $match: {} }])");
    assert_eq!(shell(&app, id).unwrap().results[0].label, "Aggregate (line 1)");
    assert_eq!(shell_codes(&app, id).unwrap(), CODES);
    sort_down(&ctx, &mut app);
    assert_eq!(shell_codes(&app, id).unwrap(), down());

    let before = shell(&app, id).unwrap().results[0].view.id;
    run_script(&ctx, &mut app, id);
    assert_ne!(shell(&app, id).unwrap().results[0].view.id, before, "a new result");
    assert_eq!(shell_codes(&app, id).unwrap(), down(), "in the same order");
    assert_eq!(app.view_state.sort(cid, &providers()), None, "not the collection's");
    assert!(!view_state_file(&app).exists(), "nothing is written");

    // The third click takes it off for the next run too.
    click_text(&ctx, &mut app, "the header code", |t| t == "code");
    run_script(&ctx, &mut app, id);
    assert_eq!(shell_codes(&app, id).unwrap(), CODES);

    // The column menu's Sort Descending is the same choice, made another
    // way: the next run starts in it, not in an older header click.
    click_text(&ctx, &mut app, "the header rate", |t| t == "rate");
    column_menu(&ctx, &mut app, "HOTEL", "Sort Descending");
    assert_eq!(shell_codes(&app, id).unwrap(), down());
    run_script(&ctx, &mut app, id);
    assert_eq!(shell_codes(&app, id).unwrap(), down(), "by code, as the menu sorted it");
}
