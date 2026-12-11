//! The autosave: the match in play kept in one named text slot, so it survives closing the app or
//! reloading the page.
//!
//! The save is the match's [`Recording`] in its `CLR1` text form (R-STAT-02): the level line and
//! every accepted command. Resuming is [`Session::replay`], so there is no second save format and
//! a save restores exactly the state, players and turn the recording replays to.
//!
//! [`Storage`] is the seam between the save and the platform: `load`, `store` and `clear` of a
//! named slot. Each platform passes its own from its entry point (`platform.rs`):
//!
//! | Platform | Storage | Where |
//! |---|---|---|
//! | web | `WebStorage` | `localStorage`, key `claimlands.<slot>` |
//! | Android | [`FileStorage`] | the app's internal data path (`AndroidApp::internal_data_path`) |
//! | iOS | [`FileStorage`] | `Library/Application Support` in the app's sandbox |
//! | tests | [`MemoryStorage`], or [`FileStorage`] on a temporary directory | — |
//!
//! There is no desktop entry point (the web build is how the game runs locally); one would pass a
//! [`FileStorage`] on its configuration directory.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use cl_session::{MAX_COMMANDS, Recording, Session};

/// The slot the match in play is kept in.
pub const MATCH_SLOT: &str = "match";

/// Why a slot could not be read, written or cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageError(pub String);

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StorageError {}

/// Named text slots that outlive the app. A slot name is lowercase ASCII letters, digits and
/// `-`; anything else is refused, so a name is always a safe file name and storage key.
pub trait Storage {
    /// The slot's text, or `None` when it holds nothing.
    fn load(&self, slot: &str) -> Result<Option<String>, StorageError>;
    /// Replaces the slot's text. On failure the slot keeps its previous text or none, never a
    /// part of the new one.
    fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError>;
    /// Empties the slot; clearing an empty slot succeeds.
    fn clear(&mut self, slot: &str) -> Result<(), StorageError>;
}

/// Refuses slot names that are not lowercase ASCII letters, digits and `-`.
fn check_slot(slot: &str) -> Result<(), StorageError> {
    let fine = !slot.is_empty()
        && slot
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if fine {
        Ok(())
    } else {
        Err(StorageError(format!("invalid slot name {slot:?}")))
    }
}

/// One storage behind several owners: the autosave's [`MATCH_SLOT`] and the progress record's slot
/// (`crate::progress`) live in the same `localStorage` or directory, and each owner writes through
/// its own clone. Calls never nest, so the shared borrow is never contended.
#[derive(Clone)]
pub struct SharedStorage(Rc<RefCell<Box<dyn Storage>>>);

impl SharedStorage {
    /// `storage`, ready to be cloned for each owner.
    pub fn new(storage: Box<dyn Storage>) -> Self {
        Self(Rc::new(RefCell::new(storage)))
    }
}

impl Storage for SharedStorage {
    fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
        self.0.borrow().load(slot)
    }

    fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().store(slot, text)
    }

    fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().clear(slot)
    }
}

/// Slots in memory, gone with the process. Clones share their slots, as two loads of one page
/// share its `localStorage`, so a test can save through one and restore through another.
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    slots: Rc<RefCell<BTreeMap<String, String>>>,
}

impl Storage for MemoryStorage {
    fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
        check_slot(slot)?;
        Ok(self.slots.borrow().get(slot).cloned())
    }

    fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
        check_slot(slot)?;
        self.slots
            .borrow_mut()
            .insert(slot.to_owned(), text.to_owned());
        Ok(())
    }

    fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
        check_slot(slot)?;
        self.slots.borrow_mut().remove(slot);
        Ok(())
    }
}

/// One file per slot, `<slot>.clr`, in a directory created on the first write. A file that is not
/// UTF-8 is read with U+FFFD in place of the bad bytes.
///
/// A write is atomic: the text goes to `<slot>.clr.tmp`, is flushed to the disk, and is then
/// renamed over the slot's file, so a crash or a kill mid-write leaves the previous save whole
/// (a stray `.tmp` file at worst, which the next write replaces).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct FileStorage {
    dir: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileStorage {
    /// Slots kept in `dir`.
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, slot: &str) -> std::path::PathBuf {
        self.dir.join(format!("{slot}.clr"))
    }

    fn write(&self, slot: &str, text: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        std::fs::create_dir_all(&self.dir)?;
        let temporary = self.dir.join(format!("{slot}.clr.tmp"));
        let written = std::fs::File::create(&temporary).and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        });
        let renamed = written.and_then(|()| std::fs::rename(&temporary, self.path(slot)));
        if renamed.is_err() {
            // Best effort: what is left is only ever a temporary file, which the slot ignores.
            let _ = std::fs::remove_file(&temporary);
        }
        renamed?;
        // The rename is durable once the directory is: on Unix it is synced too. Failing that is
        // no reason to report the save as lost, since the file itself is complete.
        #[cfg(unix)]
        if let Ok(dir) = std::fs::File::open(&self.dir) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Storage for FileStorage {
    fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
        check_slot(slot)?;
        let path = self.path(slot);
        match std::fs::read(&path) {
            // A damaged file still comes back: bytes that are not UTF-8 read as U+FFFD, which no
            // save contains, so the parser refuses it and the autosave discards it.
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StorageError(format!("read {}: {e}", path.display()))),
        }
    }

    fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
        check_slot(slot)?;
        self.write(slot, text)
            .map_err(|e| StorageError(format!("write {}: {e}", self.path(slot).display())))
    }

    fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
        check_slot(slot)?;
        let path = self.path(slot);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StorageError(format!("remove {}: {e}", path.display()))),
        }
    }
}

/// The browser's `localStorage`, under keys `claimlands.<slot>`.
///
/// Every call asks for `localStorage` afresh and every failure is an error, never a panic: the
/// getter throws where storage is disabled (blocked site data, some private modes, sandboxed
/// frames), and `setItem` throws once the origin's quota (about 5 MB) is full. `localStorage`
/// replaces an item in one step, so a failed write leaves the previous save as it was.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, Clone, Copy, Default)]
pub struct WebStorage;

#[cfg(target_arch = "wasm32")]
impl WebStorage {
    fn local() -> Result<web_sys::Storage, StorageError> {
        let window = web_sys::window().ok_or_else(|| StorageError("no window".to_owned()))?;
        match window.local_storage() {
            Ok(Some(storage)) => Ok(storage),
            Ok(None) => Err(StorageError("localStorage is not available".to_owned())),
            Err(e) => Err(StorageError(format!(
                "localStorage refused: {}",
                js_error(&e)
            ))),
        }
    }

    fn key(slot: &str) -> Result<String, StorageError> {
        check_slot(slot)?;
        Ok(format!("claimlands.{slot}"))
    }
}

/// A thrown JavaScript value as `Name: message`, or its debug form when it is not an `Error`.
#[cfg(target_arch = "wasm32")]
fn js_error(e: &wasm_bindgen::JsValue) -> String {
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen_futures::js_sys;
    e.dyn_ref::<js_sys::Error>().map_or_else(
        || format!("{e:?}"),
        |e| format!("{}: {}", String::from(e.name()), String::from(e.message())),
    )
}

#[cfg(target_arch = "wasm32")]
impl Storage for WebStorage {
    fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
        let key = Self::key(slot)?;
        Self::local()?
            .get_item(&key)
            .map_err(|e| StorageError(format!("read {key}: {}", js_error(&e))))
    }

    fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
        let key = Self::key(slot)?;
        Self::local()?
            .set_item(&key, text)
            .map_err(|e| StorageError(format!("write {key}: {}", js_error(&e))))
    }

    fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
        let key = Self::key(slot)?;
        Self::local()?
            .remove_item(&key)
            .map_err(|e| StorageError(format!("remove {key}: {}", js_error(&e))))
    }
}

/// Reads a save back into a running match: the text must parse as a recording, replay to its end,
/// and leave the match undecided. The error says which of these failed.
pub fn resume(text: &str) -> Result<Session, String> {
    let recording = Recording::parse(text).map_err(|e| format!("it does not parse: {e}"))?;
    let session = Session::replay(&recording).map_err(|e| format!("it does not replay: {e}"))?;
    if let Some(winner) = session.state().winner {
        return Err(format!("the match is over ({} won)", winner.name()));
    }
    Ok(session)
}

/// Keeps the match in play in [`MATCH_SLOT`].
///
/// The app hands it the session whenever the session may have changed — every frame, and when the
/// app is backgrounded or suspended — and it writes only when [`Session::revision`] moved since
/// its last write: after an accepted command, an undo or an end of turn, the computer opponents'
/// included. A decided match clears the slot instead, since there is nothing left to continue.
/// Failures never stop the game or touch the match in memory. A refused write (a full
/// `localStorage`, storage disabled, a disk error) removes the older save, which would otherwise
/// be offered after a restart as if it were the match, logs one warning that the match will not
/// resume, and is tried again on the next change; the first write that succeeds after it is logged
/// too.
pub struct Autosave {
    storage: Box<dyn Storage>,
    /// The revision of the session last written, `None` before the first write of a session.
    written: Option<u64>,
    /// The session outgrew what a save can hold, and the log said so.
    too_long: bool,
    /// The last write was refused, and the log said so.
    refused: bool,
}

impl Autosave {
    /// An autosave on `storage`.
    pub fn new(storage: Box<dyn Storage>) -> Self {
        Self {
            storage,
            written: None,
            too_long: false,
            refused: false,
        }
    }

    /// The saved match, when there is one that [`resume`] accepts. A save it refuses is
    /// discarded with the reason logged. A storage that cannot be read at all (`localStorage`
    /// disabled) is logged and left alone: there may be nothing in it, and nothing can be removed.
    pub fn restore(&mut self) -> Option<Session> {
        let text = match self.storage.load(MATCH_SLOT) {
            Ok(Some(text)) => text,
            Ok(None) => return None,
            Err(e) => {
                log::warn!("autosave: no saved match can be read: {e}");
                return None;
            }
        };
        // Replaying runs before the first frame, so the log says what it cost.
        let started = crate::time::now_ms();
        match resume(&text) {
            Ok(session) => {
                let recording = session.recording();
                log::info!(
                    "autosave: a match to continue ({} commands, {} to move; read in {:.0} ms)",
                    recording.commands.len(),
                    session.state().current.name(),
                    crate::time::now_ms() - started
                );
                Some(session)
            }
            Err(why) => {
                self.discard(&why);
                None
            }
        }
    }

    /// A match was started or resumed: it replaces whatever the slot held, at once.
    pub fn begin(&mut self, session: &Session) {
        self.written = None;
        self.too_long = false;
        self.track(session);
    }

    /// Writes the match if it changed since the last write, or clears the slot once it is decided.
    /// `session` is the one last passed to [`Autosave::begin`].
    pub fn track(&mut self, session: &Session) {
        let revision = session.revision();
        if self.written == Some(revision) {
            return;
        }
        // Set before writing, so a failing storage is tried once per change, not once per frame.
        self.written = Some(revision);
        if session.state().winner.is_some() {
            if let Err(e) = self.storage.clear(MATCH_SLOT) {
                log::warn!("autosave: the finished match is not cleared: {e}");
            }
            return;
        }
        let result = {
            let recording = session.recording();
            // Past the cap every reader refuses a recording (#140), so such a match is still
            // written, for the record, but will not resume; the log says so once.
            if recording.commands.len() > MAX_COMMANDS && !self.too_long {
                self.too_long = true;
                log::warn!(
                    "autosave: the match is over {MAX_COMMANDS} commands and will not resume"
                );
            }
            self.storage.store(MATCH_SLOT, &recording.to_string())
        };
        match result {
            Ok(()) if self.refused => {
                self.refused = false;
                log::info!("autosave: the match is saved again");
            }
            Ok(()) => {}
            Err(e) => {
                // A save left from before the refusal holds an older point of this match: it must
                // not come back as if it were the match.
                let _ = self.storage.clear(MATCH_SLOT);
                if !self.refused {
                    self.refused = true;
                    log::warn!(
                        "autosave: the match is not saved and will not resume after a restart: {e}"
                    );
                }
            }
        }
    }

    fn discard(&mut self, why: &str) {
        log::warn!("autosave: discarded the saved match: {why}");
        if let Err(e) = self.storage.clear(MATCH_SLOT) {
            log::warn!("autosave: {e}");
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_level::Level;
    use cl_model::{Faction, TileId};
    use cl_rules::Command;

    use super::*;

    /// Red (human) and Yellow (passive AI) on 42 tiles; the session crate's own test level.
    const TINY: &str =
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

    fn tiny() -> Session {
        Session::start(Level::parse(TINY).unwrap()).unwrap()
    }

    /// A storage that refuses everything, as a browser with storage disabled does.
    struct Refusing;

    impl Storage for Refusing {
        fn load(&self, _: &str) -> Result<Option<String>, StorageError> {
            Err(StorageError("SecurityError: denied".into()))
        }
        fn store(&mut self, _: &str, _: &str) -> Result<(), StorageError> {
            Err(StorageError("QuotaExceededError: full".into()))
        }
        fn clear(&mut self, _: &str) -> Result<(), StorageError> {
            Err(StorageError("SecurityError: denied".into()))
        }
    }

    /// Counts writes, to see when the autosave writes and when it does not.
    #[derive(Clone, Default)]
    struct Counting {
        inner: MemoryStorage,
        stores: Rc<RefCell<usize>>,
        clears: Rc<RefCell<usize>>,
    }

    impl Storage for Counting {
        fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
            self.inner.load(slot)
        }
        fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
            *self.stores.borrow_mut() += 1;
            self.inner.store(slot, text)
        }
        fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
            *self.clears.borrow_mut() += 1;
            self.inner.clear(slot)
        }
    }

    /// The contract every storage keeps.
    fn exercise(storage: &mut dyn Storage) {
        assert_eq!(storage.load("match"), Ok(None), "an empty slot");
        storage.store("match", "one").unwrap();
        assert_eq!(storage.load("match"), Ok(Some("one".into())));
        storage.store("match", "two\nlines\n").unwrap();
        assert_eq!(storage.load("match"), Ok(Some("two\nlines\n".into())));
        storage.store("other-2", "x").unwrap();
        storage.clear("match").unwrap();
        assert_eq!(storage.load("match"), Ok(None));
        assert_eq!(storage.load("other-2"), Ok(Some("x".into())), "slots apart");
        storage.clear("match").unwrap();
        storage.store("match", "").unwrap();
        assert_eq!(storage.load("match"), Ok(Some(String::new())));
        for bad in ["", "Match", "../match", "a/b", "m atch", "match.clr"] {
            assert!(storage.load(bad).is_err(), "{bad:?}");
            assert!(storage.store(bad, "x").is_err(), "{bad:?}");
            assert!(storage.clear(bad).is_err(), "{bad:?}");
        }
    }

    /// A fresh empty directory under the system's temporary directory.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("claimlands-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn memory_storage_keeps_slots_and_shares_them_between_clones() {
        let mut storage = MemoryStorage::default();
        exercise(&mut storage);
        let mut other = storage.clone();
        other.store("match", "shared").unwrap();
        assert_eq!(storage.load("match"), Ok(Some("shared".into())));
    }

    #[test]
    fn a_shared_storage_keeps_the_contract_and_its_clones_share_one_storage() {
        let inner = MemoryStorage::default();
        let mut shared = SharedStorage::new(Box::new(inner.clone()));
        exercise(&mut shared);
        let mut other = shared.clone();
        other.store("progress", "CLP1").unwrap();
        assert_eq!(shared.load("progress"), Ok(Some("CLP1".into())));
        assert_eq!(inner.load("progress"), Ok(Some("CLP1".into())));
        assert!(
            SharedStorage::new(Box::new(Refusing))
                .load("match")
                .is_err()
        );
    }

    #[test]
    fn file_storage_keeps_slots_in_files_it_creates_the_directory_for() {
        let dir = temp_dir("contract").join("nested");
        let mut storage = FileStorage::new(&dir);
        exercise(&mut storage);
        assert!(dir.join("match.clr").exists());
        assert!(
            !dir.join("match.clr.tmp").exists(),
            "the temporary file is renamed"
        );
        // A second storage on the same directory, as after a restart.
        assert_eq!(FileStorage::new(&dir).load("other-2"), Ok(Some("x".into())));
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_write_interrupted_before_the_rename_leaves_the_previous_save_whole() {
        let dir = temp_dir("interrupted");
        let mut storage = FileStorage::new(&dir);
        storage.store("match", "previous").unwrap();
        // What a kill between writing the temporary file and renaming it leaves behind.
        std::fs::write(dir.join("match.clr.tmp"), "half of the ne").unwrap();
        assert_eq!(storage.load("match"), Ok(Some("previous".into())));
        storage.store("match", "next").unwrap();
        assert_eq!(storage.load("match"), Ok(Some("next".into())));
        assert!(!dir.join("match.clr.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_storage_that_cannot_write_reports_it_and_keeps_the_previous_save() {
        let dir = temp_dir("blocked");
        let mut storage = FileStorage::new(&dir);
        storage.store("match", "previous").unwrap();
        // A directory where the temporary file would go: creating the file fails.
        std::fs::create_dir(dir.join("match.clr.tmp")).unwrap();
        let err = storage.store("match", "next").unwrap_err();
        assert!(err.0.contains("match.clr"), "{err}");
        assert_eq!(storage.load("match"), Ok(Some("previous".into())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_is_not_text_reads_with_replacement_characters() {
        let dir = temp_dir("binary");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("match.clr"), b"CLR1\n\xff\xfe\n").unwrap();
        let storage = FileStorage::new(&dir);
        assert_eq!(
            storage.load("match"),
            Ok(Some("CLR1\n\u{fffd}\u{fffd}\n".into()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_match_replaces_the_save_and_resumes_as_it_was() {
        let storage = MemoryStorage::default();
        storage
            .clone()
            .store(MATCH_SLOT, "CLR1\nan older match")
            .unwrap();
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let mut s = tiny();
        autosave.begin(&s);
        assert_eq!(
            storage.load(MATCH_SLOT).unwrap(),
            Some(s.recording().to_string())
        );
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        autosave.track(&s);
        let back = Autosave::new(Box::new(storage.clone())).restore().unwrap();
        assert_eq!(back.state(), s.state());
        assert_eq!(back.recording(), s.recording());
        assert_eq!(back.current_player(), s.current_player());
    }

    #[test]
    fn the_autosave_writes_after_each_change_and_only_then() {
        let storage = Counting::default();
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let mut s = tiny();
        autosave.begin(&s);
        assert_eq!(*storage.stores.borrow(), 1, "the new match at once");
        for _ in 0..3 {
            autosave.track(&s);
        }
        assert_eq!(*storage.stores.borrow(), 1, "nothing changed");
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        autosave.track(&s);
        assert_eq!(*storage.stores.borrow(), 2, "an accepted command");
        assert!(s.apply(Command::BuildField { at: TileId(1) }).is_err());
        autosave.track(&s);
        assert_eq!(*storage.stores.borrow(), 2, "a refused command");
        s.undo().unwrap();
        autosave.track(&s);
        assert_eq!(*storage.stores.borrow(), 3, "an undo");
        assert_eq!(
            storage.load(MATCH_SLOT).unwrap(),
            Some(s.recording().to_string())
        );
        s.apply(Command::EndTurn).unwrap();
        autosave.track(&s);
        s.play_ai().unwrap();
        autosave.track(&s);
        assert_eq!(*storage.stores.borrow(), 5, "both ends of turn");
        let saved = Recording::parse(&storage.load(MATCH_SLOT).unwrap().unwrap()).unwrap();
        assert_eq!(
            saved.commands.last(),
            Some(&(Faction::Yellow, Command::EndTurn))
        );
        // `begin` writes the same session again: a resumed match replaces the slot too.
        autosave.begin(&s);
        assert_eq!(*storage.stores.borrow(), 6);
    }

    #[test]
    fn a_decided_match_clears_the_save() {
        let level = Level::parse(&format!("{TINY};victory=majority:50,1")).unwrap();
        let storage = Counting::default();
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let mut s = Session::start(level).unwrap();
        autosave.begin(&s);
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        autosave.track(&s);
        assert!(storage.load(MATCH_SLOT).unwrap().is_some());
        s.apply(Command::EndTurn).unwrap();
        assert_eq!(s.state().winner, Some(Faction::Red));
        autosave.track(&s);
        assert_eq!(storage.load(MATCH_SLOT), Ok(None));
        assert_eq!(*storage.clears.borrow(), 1);
        autosave.track(&s);
        assert_eq!(*storage.clears.borrow(), 1, "once");
        // A decided match that reached the slot anyway (an older build, a failed clear) is not
        // offered.
        let mut storage = MemoryStorage::default();
        storage
            .store(MATCH_SLOT, &s.recording().to_string())
            .unwrap();
        assert_eq!(
            Autosave::new(Box::new(storage.clone()))
                .restore()
                .map(|_| ()),
            None
        );
        assert_eq!(storage.load(MATCH_SLOT), Ok(None), "discarded");
        assert!(
            resume(&s.recording().to_string())
                .err()
                .unwrap()
                .contains("over")
        );
    }

    #[test]
    fn corrupt_and_truncated_saves_are_discarded_not_offered() {
        let mut good = tiny();
        good.apply(Command::BuildField { at: TileId(1) }).unwrap();
        good.apply(Command::EndTurn).unwrap();
        good.play_ai().unwrap();
        let text = good.recording().to_string();
        let cases = [
            ("empty", String::new(), "parse"),
            ("another format", "{\"level\":\"CL1\"}".to_owned(), "parse"),
            ("no level", "CLR1\n".to_owned(), "parse"),
            ("a bad level", "CLR1\nCL1;n=99\n".to_owned(), "parse"),
            ("a cut line", text[..text.len() - 3].to_owned(), "parse"),
            ("cut in the level", text[..20].to_owned(), "parse"),
            (
                "a refused command",
                format!("{text}R field 1\nR field 1\n"),
                "replay",
            ),
            ("out of turn", format!("{text}Y end\n"), "replay"),
            ("noise", "\u{0}\u{fffd}garbage".to_owned(), "parse"),
        ];
        for (name, text, why) in cases {
            let mut storage = MemoryStorage::default();
            storage.store(MATCH_SLOT, &text).unwrap();
            assert!(
                Autosave::new(Box::new(storage.clone())).restore().is_none(),
                "{name}"
            );
            assert_eq!(storage.load(MATCH_SLOT), Ok(None), "{name}: discarded");
            assert!(resume(&text).err().unwrap().contains(why), "{name}");
        }
        // A save cut after a whole command line is a shorter match, and resumes as one.
        let cut = text.lines().take(4).collect::<Vec<_>>().join("\n");
        assert_eq!(resume(&cut).unwrap().recording().commands.len(), 2);
    }

    #[test]
    fn a_damaged_save_file_is_discarded() {
        let dir = temp_dir("damaged");
        let mut good = tiny();
        good.apply(Command::BuildField { at: TileId(1) }).unwrap();
        let mut bytes = good.recording().to_string().into_bytes();
        // One flipped byte in the command line: `R field 1` becomes `R fi\xefld 1`.
        let at = bytes.len() - 6;
        bytes[at] = 0xef;
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("match.clr"), bytes).unwrap();
        assert!(
            Autosave::new(Box::new(FileStorage::new(&dir)))
                .restore()
                .is_none()
        );
        assert!(!dir.join("match.clr").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A storage whose writes fail while `full` is set, as a `localStorage` over its quota does;
    /// reads and clears work.
    #[derive(Clone, Default)]
    struct Full {
        inner: MemoryStorage,
        full: Rc<RefCell<bool>>,
    }

    impl Storage for Full {
        fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
            self.inner.load(slot)
        }
        fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
            if *self.full.borrow() {
                return Err(StorageError("QuotaExceededError: full".into()));
            }
            self.inner.store(slot, text)
        }
        fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
            self.inner.clear(slot)
        }
    }

    #[test]
    fn a_refused_write_drops_the_older_save_and_keeps_the_match() {
        let storage = Full::default();
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let mut s = tiny();
        autosave.begin(&s);
        assert!(storage.load(MATCH_SLOT).unwrap().is_some());
        *storage.full.borrow_mut() = true;
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        let before = s.state().clone();
        autosave.track(&s);
        assert!(autosave.refused, "the refusal is noted, and logged once");
        assert_eq!(
            storage.load(MATCH_SLOT),
            Ok(None),
            "the older save is not offered as the match"
        );
        assert_eq!(s.state(), &before, "the match in memory is untouched");
        s.undo().unwrap();
        autosave.track(&s);
        assert!(autosave.refused);
        // Room again: the next change is saved, whole.
        *storage.full.borrow_mut() = false;
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        autosave.track(&s);
        assert!(!autosave.refused);
        let back = Autosave::new(Box::new(storage.clone())).restore().unwrap();
        assert_eq!(back.recording(), s.recording());
    }

    #[test]
    fn a_storage_that_refuses_everything_never_stops_the_game() {
        let mut autosave = Autosave::new(Box::new(Refusing));
        assert!(autosave.restore().is_none());
        let mut s = tiny();
        autosave.begin(&s);
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        autosave.track(&s);
        autosave.track(&s);
    }
}
