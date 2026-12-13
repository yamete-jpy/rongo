//! What the result views remember from run to run, tab to tab and launch to
//! launch: each collection's header sort, in `view_state.json` beside
//! `settings.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rongo_core::{ConnId, Namespace};
use serde::{Deserialize, Serialize};

/// The file holds at most this many collections; past it the one whose sort
/// was set longest ago goes.
pub const MAX_COLLECTIONS: usize = 1_000;

/// One write of the file at a time in this process (as `settings::WRITING`:
/// the temporary file is named for the process).
static WRITING: Mutex<()> = Mutex::new(());

/// The file. Fields it doesn't know are ignored, and `sort` may be absent:
/// room for more of a collection's view (column order, hidden columns).
#[derive(Serialize)]
struct File {
    collections: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    conn: uuid::Uuid,
    db: String,
    coll: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort: Option<SortBy>,
    /// When it was set, in milliseconds since 1970: never when it was read,
    /// so that showing a page writes nothing.
    #[serde(default)]
    at: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct SortBy {
    field: String,
    dir: i32,
}

impl Entry {
    fn is(&self, conn: ConnId, ns: &Namespace) -> bool {
        self.conn == conn.0 && self.db == ns.db && self.coll == ns.coll
    }
}

/// The header sort remembered for each collection of each connection. A
/// saved connection's are in the file, of which `saved` is a copy: every
/// change reads the file as it is on disk, makes its one change and writes
/// it whole, so two windows keep each other's. Any other connection's (the
/// demo server's, a profile that is not in profiles.json) last this run.
pub struct ViewState {
    path: Option<PathBuf>,
    saved: Vec<Entry>,
    unsaved: HashMap<(ConnId, Namespace), (String, i32)>,
}

impl ViewState {
    /// What is saved at `path`; nothing when there is no file, or one that
    /// can't be read (the next change replaces it). `None`: memory only.
    pub fn load(path: Option<PathBuf>) -> Self {
        let saved = path.as_deref().map(read).unwrap_or_default();
        ViewState { path, saved, unsaved: HashMap::new() }
    }

    /// The header sort remembered for a collection: its field and direction.
    pub fn sort(&self, conn: ConnId, ns: &Namespace) -> Option<(String, i32)> {
        if let Some(sort) = self.unsaved.get(&(conn, ns.clone())) {
            return Some(sort.clone());
        }
        let sort = self.saved.iter().find(|e| e.is(conn, ns))?.sort.as_ref()?;
        // A file edited by hand: a direction is up or down.
        matches!(sort.dir, 1 | -1).then(|| (sort.field.clone(), sort.dir))
    }

    /// Remember a collection's header sort, or with `None` forget it.
    /// `saved`: the connection is a saved one, so the file gets it. An error
    /// says why the file couldn't be written; this window remembers anyway.
    pub fn set_sort(&mut self, conn: ConnId, ns: &Namespace, sort: Option<(String, i32)>, saved: bool, now_ms: u64) -> Result<(), String> {
        let key = (conn, ns.clone());
        if !saved {
            match sort {
                Some(sort) => self.unsaved.insert(key, sort),
                None => self.unsaved.remove(&key),
            };
            return Ok(());
        }
        // Saved since it was sorted last: the file has it from now on.
        self.unsaved.remove(&key);
        self.change(|entries| {
            let at = entries.iter().position(|e| e.is(conn, ns));
            match (&sort, at) {
                (None, None) => return false,
                (None, Some(i)) => {
                    entries.remove(i);
                }
                (Some((field, dir)), at) => {
                    let entry = Entry { conn: conn.0, db: ns.db.clone(), coll: ns.coll.clone(), sort: Some(SortBy { field: field.clone(), dir: *dir }), at: now_ms };
                    match at {
                        Some(i) => entries[i] = entry,
                        None => entries.push(entry),
                    }
                }
            }
            true
        })
    }

    /// Forget everything of a connection (it was deleted).
    pub fn forget_conn(&mut self, conn: ConnId) -> Result<(), String> {
        self.unsaved.retain(|(c, _), _| *c != conn);
        self.change(|entries| {
            let before = entries.len();
            entries.retain(|e| e.conn != conn.0);
            entries.len() != before
        })
    }

    /// One change to the file as it is on disk now (another window may
    /// have written it since), written whole; `change` says whether it
    /// changed anything, and nothing is written when it didn't. This
    /// window's copy becomes what was written, or when the write fails
    /// (or there is no file to write) is changed the same way.
    fn change(&mut self, change: impl Fn(&mut Vec<Entry>) -> bool) -> Result<(), String> {
        let Some(path) = &self.path else {
            change(&mut self.saved);
            return Ok(());
        };
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = read(path);
        if !change(&mut entries) {
            change(&mut self.saved);
            return Ok(());
        }
        while entries.len() > MAX_COLLECTIONS {
            let oldest = entries.iter().enumerate().min_by_key(|(_, e)| e.at).map_or(0, |(i, _)| i);
            entries.remove(oldest);
        }
        match write(path, &entries) {
            Ok(()) => {
                self.saved = entries;
                Ok(())
            }
            Err(why) => {
                change(&mut self.saved);
                Err(why)
            }
        }
    }
}

/// The file's entries as they are on disk: none when there is no file or it
/// can't be read. An entry that can't be read (edited by hand) is left out,
/// the others still count.
fn read(path: &Path) -> Vec<Entry> {
    #[derive(Deserialize)]
    struct Loose {
        #[serde(default)]
        collections: Vec<serde_json::Value>,
    }
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    let Ok(file) = serde_json::from_slice::<Loose>(&bytes) else { return Vec::new() };
    file.collections.into_iter().filter_map(|e| serde_json::from_value(e).ok()).collect()
}

/// Written whole (a temporary file, synced, renamed over it), as settings are.
fn write(path: &Path, entries: &[Entry]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        rongo_core::fsx::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let json = serde_json::to_vec_pretty(&File { collections: entries.to_vec() }).map_err(|e| e.to_string())?;
    rongo_core::vault::write_atomically(path, &json).map_err(|e| format!("{}: {e}", path.display()))?;
    // What a crash left in another process: only files no write could still be busy with.
    rongo_core::vault::remove_stale_temps(path, std::time::Duration::from_secs(60));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn conn(n: u128) -> ConnId {
        ConnId(uuid::Uuid::from_u128(n))
    }

    fn ns(coll: &str) -> Namespace {
        Namespace::new("d", coll)
    }

    fn by(field: &str, dir: i32) -> Option<(String, i32)> {
        Some((field.to_string(), dir))
    }

    fn file(dir: &TempDir) -> PathBuf {
        dir.0.join("view_state.json")
    }

    /// The file's collections, as JSON.
    fn on_disk(dir: &TempDir) -> Vec<serde_json::Value> {
        let text = std::fs::read(file(dir)).expect("the file is there");
        serde_json::from_slice::<serde_json::Value>(&text).expect("it is JSON")["collections"].as_array().expect("its collections").clone()
    }

    #[test]
    fn a_sort_is_remembered_across_loads() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        assert_eq!(state.sort(conn(1), &ns("c")), None, "nothing yet");
        state.set_sort(conn(1), &ns("c"), by("name", -1), true, 5).unwrap();
        assert_eq!(state.sort(conn(1), &ns("c")), by("name", -1));
        let again = ViewState::load(Some(file(&dir)));
        assert_eq!(again.sort(conn(1), &ns("c")), by("name", -1), "after a restart");
        assert_eq!(again.sort(conn(1), &ns("other")), None, "another collection");
        assert_eq!(again.sort(conn(1), &Namespace::new("e", "c")), None, "another database");
        assert_eq!(again.sort(conn(2), &ns("c")), None, "the same collection on another connection");
        // A field name is kept as it is, whatever is in it.
        state.set_sort(conn(1), &ns("c"), by("a.b \"ชื่อ\" $x", 1), true, 6).unwrap();
        assert_eq!(ViewState::load(Some(file(&dir))).sort(conn(1), &ns("c")), by("a.b \"ชื่อ\" $x", 1));
        assert_eq!(on_disk(&dir).len(), 1, "one entry a collection");
    }

    #[test]
    fn forgetting_removes_the_entry() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        state.set_sort(conn(1), &ns("c"), by("name", 1), true, 5).unwrap();
        state.set_sort(conn(1), &ns("c"), None, true, 6).unwrap();
        assert_eq!(state.sort(conn(1), &ns("c")), None);
        assert_eq!(ViewState::load(Some(file(&dir))).sort(conn(1), &ns("c")), None);
        assert!(on_disk(&dir).is_empty());
        // Forgetting what was never remembered makes no file.
        let dir = TempDir::new();
        ViewState::load(Some(file(&dir))).set_sort(conn(1), &ns("c"), None, true, 5).unwrap();
        assert!(!file(&dir).exists());
    }

    #[test]
    fn an_unsaved_connection_stays_in_memory() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        state.set_sort(conn(1), &ns("c"), by("name", 1), false, 5).unwrap();
        assert_eq!(state.sort(conn(1), &ns("c")), by("name", 1), "for this run");
        assert!(!file(&dir).exists(), "nothing is written");
        assert_eq!(ViewState::load(Some(file(&dir))).sort(conn(1), &ns("c")), None, "not after a restart");
        state.set_sort(conn(1), &ns("c"), None, false, 6).unwrap();
        assert_eq!(state.sort(conn(1), &ns("c")), None);
        // With no file at all (`None`), a saved connection's is kept the same way.
        let mut memory = ViewState::load(None);
        memory.set_sort(conn(1), &ns("c"), by("name", 1), true, 5).unwrap();
        assert_eq!(memory.sort(conn(1), &ns("c")), by("name", 1));
    }

    #[test]
    fn two_windows_keep_each_others_sorts() {
        let dir = TempDir::new();
        let mut a = ViewState::load(Some(file(&dir)));
        let mut b = ViewState::load(Some(file(&dir)));
        a.set_sort(conn(1), &ns("a"), by("x", 1), true, 5).unwrap();
        b.set_sort(conn(1), &ns("b"), by("y", -1), true, 6).unwrap();
        assert_eq!(b.sort(conn(1), &ns("a")), by("x", 1), "the window that wrote last has the other's too");
        let again = ViewState::load(Some(file(&dir)));
        assert_eq!((again.sort(conn(1), &ns("a")), again.sort(conn(1), &ns("b"))), (by("x", 1), by("y", -1)), "both are in the file");
        // The other window forgot one: this window's next change doesn't bring it back.
        b.set_sort(conn(1), &ns("a"), None, true, 7).unwrap();
        a.set_sort(conn(1), &ns("c"), by("z", 1), true, 8).unwrap();
        assert_eq!(a.sort(conn(1), &ns("a")), None);
        assert_eq!(on_disk(&dir).len(), 2);
    }

    #[test]
    fn the_oldest_goes_at_the_cap() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        // Written whole each time: fill the file once, then go past the cap.
        let full: Vec<serde_json::Value> = (0..MAX_COLLECTIONS).map(|i| serde_json::json!({ "conn": conn(1).0, "db": "d", "coll": format!("c{i}"), "sort": { "field": "f", "dir": 1 }, "at": 10 + i })).collect();
        std::fs::write(file(&dir), serde_json::to_vec(&serde_json::json!({ "collections": full })).unwrap()).unwrap();
        state.set_sort(conn(1), &ns("c5"), by("g", -1), true, 5_000).unwrap();
        assert_eq!(on_disk(&dir).len(), MAX_COLLECTIONS, "one already there: none goes");
        assert_eq!(state.sort(conn(1), &ns("c0")), by("f", 1));
        state.set_sort(conn(1), &ns("new"), by("f", 1), true, 5_001).unwrap();
        assert_eq!(on_disk(&dir).len(), MAX_COLLECTIONS);
        assert_eq!(state.sort(conn(1), &ns("c0")), None, "the one set longest ago went");
        assert_eq!(state.sort(conn(1), &ns("c1")), by("f", 1));
        assert_eq!((state.sort(conn(1), &ns("c5")), state.sort(conn(1), &ns("new"))), (by("g", -1), by("f", 1)));
    }

    #[test]
    fn an_unreadable_file_is_empty_and_replaced() {
        let dir = TempDir::new();
        std::fs::write(file(&dir), b"{not json").unwrap();
        let mut state = ViewState::load(Some(file(&dir)));
        assert_eq!(state.sort(conn(1), &ns("c")), None);
        state.set_sort(conn(1), &ns("c"), by("name", 1), true, 5).unwrap();
        assert_eq!(on_disk(&dir).len(), 1, "the next change replaced it");
        // Edited by hand: a direction that is none, an entry with no sort,
        // a field this version doesn't know. The good entry still counts.
        let edited = serde_json::json!({ "later": true, "collections": [
            { "conn": conn(1).0, "db": "d", "coll": "bad", "sort": { "field": "f", "dir": 7 }, "at": 1 },
            { "conn": conn(1).0, "db": "d", "coll": "none", "at": 2, "columns": ["a"] },
            { "conn": conn(1).0, "db": "d", "coll": "good", "sort": { "field": "f", "dir": -1 } },
        ] });
        std::fs::write(file(&dir), serde_json::to_vec(&edited).unwrap()).unwrap();
        let state = ViewState::load(Some(file(&dir)));
        assert_eq!((state.sort(conn(1), &ns("bad")), state.sort(conn(1), &ns("none")), state.sort(conn(1), &ns("good"))), (None, None, by("f", -1)));
    }

    #[test]
    fn a_failed_write_keeps_the_sort_here() {
        let dir = TempDir::new();
        // The file's folder can't be made: a file is in its place.
        std::fs::write(dir.0.join("gone"), b"").unwrap();
        let mut state = ViewState::load(Some(dir.0.join("gone").join("view_state.json")));
        let failed = state.set_sort(conn(1), &ns("c"), by("name", 1), true, 5);
        assert!(failed.is_err(), "{failed:?}");
        assert_eq!(state.sort(conn(1), &ns("c")), by("name", 1), "this window remembers");
        // Forgetting it has nothing to take out of a file: no write, no error.
        state.set_sort(conn(1), &ns("c"), None, true, 6).unwrap();
        assert_eq!(state.sort(conn(1), &ns("c")), None);
    }

    #[test]
    fn deleting_a_connection_forgets_its_sorts() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        state.set_sort(conn(1), &ns("a"), by("x", 1), true, 5).unwrap();
        state.set_sort(conn(1), &ns("b"), by("x", 1), true, 6).unwrap();
        state.set_sort(conn(2), &ns("a"), by("y", 1), true, 7).unwrap();
        state.set_sort(conn(3), &ns("a"), by("z", 1), false, 8).unwrap();
        state.forget_conn(conn(1)).unwrap();
        state.forget_conn(conn(3)).unwrap();
        assert_eq!((state.sort(conn(1), &ns("a")), state.sort(conn(1), &ns("b")), state.sort(conn(3), &ns("a"))), (None, None, None));
        assert_eq!(state.sort(conn(2), &ns("a")), by("y", 1));
        assert_eq!(on_disk(&dir).len(), 1);
        // A connection with nothing remembered: the file is not written again.
        let before = std::fs::metadata(file(&dir)).unwrap().modified().unwrap();
        state.forget_conn(conn(9)).unwrap();
        assert_eq!(std::fs::metadata(file(&dir)).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn reading_never_writes() {
        let dir = TempDir::new();
        let mut state = ViewState::load(Some(file(&dir)));
        state.set_sort(conn(1), &ns("c"), by("name", 1), true, 5).unwrap();
        let before = (std::fs::metadata(file(&dir)).unwrap().modified().unwrap(), std::fs::read(file(&dir)).unwrap());
        for _ in 0..1_000 {
            assert_eq!(state.sort(conn(1), &ns("c")), by("name", 1));
        }
        // The same sort set again (a click that changes nothing can't happen, but a page must never cost a write).
        assert_eq!((std::fs::metadata(file(&dir)).unwrap().modified().unwrap(), std::fs::read(file(&dir)).unwrap()), before);
        let names: Vec<_> = std::fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["view_state.json"], "and no temporary file is left");
    }
}
