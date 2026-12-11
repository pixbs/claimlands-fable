//! What outlives a match besides the match itself: the campaign levels the player has won and the
//! pixel size, kept in the [`PROGRESS_SLOT`] of the platform's [`Storage`]
//! (`docs/design/menus.md`, *Campaign progress*).
//!
//! The record is a few lines of text, versioned by its first line:
//!
//! ```text
//! CLP1
//! pixel 2
//! won 0 8f3c2a51d07be694
//! won 3 01a2b3c4d5e6f708
//! ```
//!
//! `pixel` is the pixel size, one of [`PIXEL_SCALES`], at most once. Each `won` line is one won
//! level: its campaign index from 0 and the [`level_hash`] of its canonical level string, 16
//! lowercase hexadecimal digits. A level is won as it is: when a campaign file changes, its hash
//! changes, and the old line no longer marks it.
//!
//! Reading never fails the game. A slot that cannot be read, or holds a record that is not
//! `CLP1` or breaks a rule above, counts as nothing won and no pixel size, with one log line; the
//! next write replaces it. A refused write is logged once until a write succeeds again; the record
//! in memory keeps the change, so the menu still shows it until the app closes.

use std::collections::BTreeSet;
use std::fmt;

use cl_level::{CampaignLevel, Level};
use cl_session::Session;
use cl_ui::PIXEL_SCALES;

use crate::save::Storage;

/// The slot the record is kept in.
pub const PROGRESS_SLOT: &str = "progress";
/// The record's first line: the format and its version.
pub const PROGRESS_VERSION: &str = "CLP1";
/// FNV-1a's 64-bit offset basis and prime (Fowler, Noll, Vo): a fixed, well-known hash that every
/// platform computes alike, unlike the standard library's, which may change between releases.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
/// Digits of a written hash: 64 bits in hexadecimal.
const HASH_DIGITS: usize = 16;

/// The 64-bit FNV-1a hash of `level`'s canonical string (`Level`'s `Display`).
pub fn level_hash(level: &Level) -> u64 {
    level.to_string().bytes().fold(FNV_OFFSET, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(FNV_PRIME)
    })
}

/// Which level a `won` line names: a campaign position and the level that stood there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LevelKey {
    /// Campaign index from 0.
    pub index: usize,
    /// [`level_hash`] of the level.
    pub hash: u64,
}

impl LevelKey {
    /// The key of campaign level `index` as `level` has it.
    pub fn of(index: usize, level: &Level) -> Self {
        Self {
            index,
            hash: level_hash(level),
        }
    }
}

/// The campaign position of `level`, when it is one of the campaign's levels exactly. A pasted
/// string equal to a campaign level is that level; one that differs in anything is custom.
pub fn campaign_index(campaign: &[CampaignLevel], level: &Level) -> Option<usize> {
    campaign.iter().find(|c| c.level == *level).map(|c| c.index)
}

/// Whether a human won `session`: it is decided, and its winner is not played by the computer.
pub fn human_won(session: &Session) -> bool {
    session
        .state()
        .winner
        .is_some_and(|w| session.level().humans.contains(&w))
}

/// The record: won levels and the pixel size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    won: BTreeSet<LevelKey>,
    pixel_scale: Option<u32>,
}

impl Progress {
    /// Reads a record, or says why it is refused: another format or version, or a line that
    /// breaks the format. Line numbers count from 1.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        match lines.next() {
            Some(PROGRESS_VERSION) => {}
            Some(first) if first.starts_with("CLP") => {
                return Err(format!("unknown version {first:?}"));
            }
            _ => return Err(format!("not a {PROGRESS_VERSION} record")),
        }
        let mut progress = Progress::default();
        for (i, line) in lines.enumerate() {
            let number = i + 2;
            let fields: Vec<&str> = line.split(' ').collect();
            match fields.as_slice() {
                ["pixel", scale] => {
                    let scale = number_of(scale)
                        .filter(|s| PIXEL_SCALES.contains(s))
                        .ok_or_else(|| format!("line {number}: pixel size {scale:?}"))?;
                    if progress.pixel_scale.replace(scale).is_some() {
                        return Err(format!("line {number}: pixel size given twice"));
                    }
                }
                ["won", index, hash] => {
                    let index = number_of(index)
                        .and_then(|i| usize::try_from(i).ok())
                        .ok_or_else(|| format!("line {number}: level index {index:?}"))?;
                    let hash = hash_of(hash)
                        .ok_or_else(|| format!("line {number}: level hash {hash:?}"))?;
                    progress.won.insert(LevelKey { index, hash });
                }
                _ => return Err(format!("line {number}: unknown entry {line:?}")),
            }
        }
        Ok(progress)
    }

    /// Whether the level `key` names is won.
    pub fn has_won(&self, key: LevelKey) -> bool {
        self.won.contains(&key)
    }

    /// Records `key` as won; `false` when it already was.
    pub fn win(&mut self, key: LevelKey) -> bool {
        self.won.insert(key)
    }

    /// Whether `level` is won.
    pub fn is_won(&self, level: &CampaignLevel) -> bool {
        self.has_won(LevelKey::of(level.index, &level.level))
    }

    /// The pixel size kept, if one is.
    pub fn pixel_scale(&self) -> Option<u32> {
        self.pixel_scale
    }

    /// Keeps `scale` as the pixel size; `false` when it already was.
    pub fn set_pixel_scale(&mut self, scale: u32) -> bool {
        self.pixel_scale.replace(scale) != Some(scale)
    }
}

/// A whole decimal number of ASCII digits, nothing else (no sign, no space), that fits 32 bits: the
/// same record reads the same on a 32-bit wasm build and a 64-bit phone.
fn number_of(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Exactly [`HASH_DIGITS`] lowercase hexadecimal digits.
fn hash_of(text: &str) -> Option<u64> {
    let fine = text.len() == HASH_DIGITS
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if fine {
        u64::from_str_radix(text, 16).ok()
    } else {
        None
    }
}

impl fmt::Display for Progress {
    /// The record as [`Progress::parse`] reads it: the version, the pixel size if kept, then the
    /// won levels in campaign order, each line ended by a line break.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{PROGRESS_VERSION}")?;
        if let Some(scale) = self.pixel_scale {
            writeln!(f, "pixel {scale}")?;
        }
        for key in &self.won {
            writeln!(
                f,
                "won {} {:0width$x}",
                key.index,
                key.hash,
                width = HASH_DIGITS
            )?;
        }
        Ok(())
    }
}

/// Keeps [`Progress`] in [`PROGRESS_SLOT`]: read once at start-up, written on each change.
pub struct ProgressStore {
    storage: Box<dyn Storage>,
    progress: Progress,
    /// The revision of the match last looked at by [`ProgressStore::track`], `None` before the
    /// first look at a match.
    checked: Option<u64>,
    /// The last write was refused, and the log said so.
    refused: bool,
}

impl ProgressStore {
    /// Reads the record from `storage`. A slot that cannot be read, or a record that does not
    /// parse, gives an empty record and one log line.
    pub fn load(storage: Box<dyn Storage>) -> Self {
        let progress = match storage.load(PROGRESS_SLOT) {
            Ok(None) => Progress::default(),
            Ok(Some(text)) => Progress::parse(&text).unwrap_or_else(|why| {
                log::warn!("progress: ignored the saved progress, nothing counts as won: {why}");
                Progress::default()
            }),
            Err(e) => {
                log::warn!(
                    "progress: the saved progress cannot be read, nothing counts as won: {e}"
                );
                Progress::default()
            }
        };
        Self {
            storage,
            progress,
            checked: None,
            refused: false,
        }
    }

    /// The record as it stands, changes not yet written included.
    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    /// Keeps `scale` as the pixel size, written at once when it changed.
    pub fn set_pixel_scale(&mut self, scale: u32) {
        if self.progress.set_pixel_scale(scale) {
            self.write();
        }
    }

    /// A match was started or resumed: the next [`ProgressStore::track`] looks at it whatever its
    /// revision.
    pub fn begin(&mut self) {
        self.checked = None;
    }

    /// Looks at the match in play whenever it may have changed, as the autosave does, and records
    /// a campaign level a human has won. Returns the campaign index of a level won just now. Work
    /// is done only when [`Session::revision`] moved since the last look.
    pub fn track(&mut self, campaign: &[CampaignLevel], session: &Session) -> Option<usize> {
        let revision = session.revision();
        if self.checked == Some(revision) {
            return None;
        }
        self.checked = Some(revision);
        if !human_won(session) {
            return None;
        }
        let index = campaign_index(campaign, session.level())?;
        let key = LevelKey::of(index, session.level());
        if !self.progress.win(key) {
            return None;
        }
        self.write();
        Some(index)
    }

    fn write(&mut self) {
        match self
            .storage
            .store(PROGRESS_SLOT, &self.progress.to_string())
        {
            Ok(()) if self.refused => {
                self.refused = false;
                log::info!("progress: saved again");
            }
            Ok(()) => {}
            Err(e) => {
                if !self.refused {
                    self.refused = true;
                    log::warn!("progress: not saved, it lasts until the app closes: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use cl_model::{Faction, TileId};
    use cl_rules::Command;

    use super::*;
    use crate::save::{MemoryStorage, StorageError};
    use crate::test_levels::{LOSABLE, WINNABLE, campaign_of, decided};
    use crate::test_log;

    /// A storage whose reads and writes fail while the switches say so.
    #[derive(Clone, Default)]
    struct Failing {
        inner: MemoryStorage,
        read_fails: Rc<RefCell<bool>>,
        write_fails: Rc<RefCell<bool>>,
        writes: Rc<RefCell<usize>>,
    }

    impl Storage for Failing {
        fn load(&self, slot: &str) -> Result<Option<String>, StorageError> {
            if *self.read_fails.borrow() {
                return Err(StorageError("SecurityError: denied".into()));
            }
            self.inner.load(slot)
        }
        fn store(&mut self, slot: &str, text: &str) -> Result<(), StorageError> {
            *self.writes.borrow_mut() += 1;
            if *self.write_fails.borrow() {
                return Err(StorageError("QuotaExceededError: full".into()));
            }
            self.inner.store(slot, text)
        }
        fn clear(&mut self, slot: &str) -> Result<(), StorageError> {
            self.inner.clear(slot)
        }
    }

    #[test]
    fn the_hash_is_fnv_1a_of_the_canonical_string() {
        // The published FNV-1a 64 test vectors.
        let fnv = |bytes: &[u8]| {
            bytes.iter().fold(FNV_OFFSET, |h, &b| {
                (h ^ u64::from(b)).wrapping_mul(FNV_PRIME)
            })
        };
        assert_eq!(fnv(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv(b"foobar"), 0x8594_4171_f739_67e8);
        let level = Level::parse(WINNABLE).unwrap();
        assert_eq!(level_hash(&level), fnv(level.to_string().as_bytes()));
        // Written any other way, the same level has the same hash.
        let reordered = Level::parse(&level.to_string()).unwrap();
        assert_eq!(level_hash(&reordered), level_hash(&level));
    }

    #[test]
    fn a_record_round_trips_through_its_text() {
        let mut p = Progress::default();
        assert_eq!(p.to_string(), "CLP1\n");
        assert!(p.set_pixel_scale(2));
        assert!(!p.set_pixel_scale(2), "unchanged");
        assert!(p.win(LevelKey {
            index: 3,
            hash: 0x1
        }));
        assert!(p.win(LevelKey {
            index: 0,
            hash: u64::MAX
        }));
        assert!(
            !p.win(LevelKey {
                index: 3,
                hash: 0x1
            }),
            "once"
        );
        let text = p.to_string();
        assert_eq!(
            text,
            "CLP1\npixel 2\nwon 0 ffffffffffffffff\nwon 3 0000000000000001\n"
        );
        assert_eq!(Progress::parse(&text), Ok(p.clone()));
        assert_eq!(
            Progress::parse(&text.replace('\n', "\r\n")),
            Ok(p),
            "Windows line breaks"
        );
        assert_eq!(Progress::parse("CLP1"), Ok(Progress::default()));
    }

    #[test]
    fn a_broken_or_foreign_record_is_refused_with_its_reason() {
        let cases = [
            ("", "not a CLP1"),
            ("{\"won\":[1]}", "not a CLP1"),
            ("CLR1\nCL1;n=2\n", "not a CLP1"),
            ("clp1\n", "not a CLP1"),
            ("CLP2\nwon 0 0000000000000000\n", "unknown version \"CLP2\""),
            ("CLP1\nwon 0\n", "line 2: unknown entry"),
            ("CLP1\nwon 0 00 00\n", "line 2: unknown entry"),
            ("CLP1\nwon  0 0000000000000000\n", "line 2: unknown entry"),
            ("CLP1\nwon 0 0000000000000000 \n", "line 2: unknown entry"),
            ("CLP1\n\n", "line 2: unknown entry"),
            ("CLP1\nlost 0 0000000000000000\n", "line 2: unknown entry"),
            ("CLP1\nwon -1 0000000000000000\n", "line 2: level index"),
            ("CLP1\nwon +1 0000000000000000\n", "line 2: level index"),
            ("CLP1\nwon x 0000000000000000\n", "line 2: level index"),
            (
                "CLP1\nwon 99999999999999999999999 0000000000000000\n",
                "line 2: level index",
            ),
            ("CLP1\nwon 0 000000000000000\n", "line 2: level hash"),
            ("CLP1\nwon 0 00000000000000000\n", "line 2: level hash"),
            ("CLP1\nwon 0 000000000000000G\n", "line 2: level hash"),
            ("CLP1\nwon 0 ABCDEF0000000000\n", "line 2: level hash"),
            ("CLP1\nwon 0 +000000000000000\n", "line 2: level hash"),
            ("CLP1\npixel 0\n", "line 2: pixel size"),
            ("CLP1\npixel 5\n", "line 2: pixel size"),
            ("CLP1\npixel 3x\n", "line 2: pixel size"),
            ("CLP1\npixel 99999999999\n", "line 2: pixel size"),
            // Past 32 bits, refused on every platform alike, whatever its `usize`.
            (
                "CLP1\nwon 4294967296 0000000000000000\n",
                "line 2: level index",
            ),
            ("CLP1\npixel 2\npixel 2\n", "line 3: pixel size given twice"),
            ("CLP1\u{fffd}\n", "unknown version"),
        ];
        for (text, why) in cases {
            let e = Progress::parse(text).expect_err(text);
            assert!(e.contains(why), "{text:?}: {e}");
        }
    }

    #[test]
    fn parsing_never_panics_on_noise() {
        let parts = [
            "CLP1",
            "CLP",
            "\n",
            " ",
            "won",
            "pixel",
            "0",
            "3",
            "f",
            "ffffffffffffffff",
            "-",
            "é",
        ];
        let mut rng = cl_noise::Mulberry32::new(154.0);
        let mut pick = |len: usize| (rng.next_f64() * len as f64) as usize;
        for _ in 0..3000 {
            let mut text = String::new();
            for _ in 0..pick(24) {
                text.push_str(parts[pick(parts.len())]);
            }
            if let Ok(p) = Progress::parse(&text) {
                assert_eq!(Progress::parse(&p.to_string()), Ok(p), "{text:?}");
            }
        }
    }

    proptest::proptest! {
        /// Any record the game can hold reads back as itself, and its text is the canonical one.
        #[test]
        fn any_record_round_trips(
            pixel in proptest::option::of(proptest::sample::select(PIXEL_SCALES.to_vec())),
            won in proptest::collection::vec((0..=u32::MAX, proptest::num::u64::ANY), 0..12),
        ) {
            let mut p = Progress::default();
            if let Some(scale) = pixel {
                p.set_pixel_scale(scale);
            }
            for (index, hash) in won {
                p.win(LevelKey { index: index as usize, hash });
            }
            let text = p.to_string();
            proptest::prop_assert_eq!(Progress::parse(&text), Ok(p.clone()));
            proptest::prop_assert_eq!(Progress::parse(&text).unwrap().to_string(), text);
        }

        /// Arbitrary text never panics the parser, and what it accepts round-trips.
        #[test]
        fn any_text_parses_or_is_refused_without_a_panic(text in "(CLP1\n)?[ -~\n\r\u{e9}]{0,80}") {
            if let Ok(p) = Progress::parse(&text) {
                proptest::prop_assert_eq!(Progress::parse(&p.to_string()), Ok(p));
            }
        }
    }

    #[test]
    fn winning_a_campaign_level_marks_it_and_the_mark_survives_a_restart() {
        let campaign = campaign_of(&[LOSABLE, WINNABLE]);
        let storage = MemoryStorage::default();
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        let won = decided(WINNABLE);
        assert!(human_won(&won));
        store.begin();
        assert_eq!(store.track(&campaign, &won), Some(1));
        assert_eq!(store.track(&campaign, &won), None, "once");
        assert!(store.progress().is_won(&campaign[1]));
        assert!(!store.progress().is_won(&campaign[0]));
        // A restart: a new store on the same storage, as after a reload.
        let back = ProgressStore::load(Box::new(storage.clone()));
        assert!(back.progress().is_won(&campaign[1]));
        assert_eq!(
            storage.load(PROGRESS_SLOT).unwrap().unwrap(),
            format!("CLP1\nwon 1 {:016x}\n", level_hash(&campaign[1].level))
        );
    }

    #[test]
    fn the_mark_survives_a_restart_on_files() {
        let dir = std::env::temp_dir().join(format!("claimlands-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let campaign = campaign_of(&[WINNABLE]);
        let mut store = ProgressStore::load(Box::new(crate::save::FileStorage::new(&dir)));
        store.set_pixel_scale(1);
        assert_eq!(store.track(&campaign, &decided(WINNABLE)), Some(0));
        let back = ProgressStore::load(Box::new(crate::save::FileStorage::new(&dir)));
        assert!(back.progress().is_won(&campaign[0]));
        assert_eq!(back.progress().pixel_scale(), Some(1));
        assert!(dir.join("progress.clr").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_level_under_the_same_index_is_not_won() {
        let campaign = campaign_of(&[WINNABLE]);
        let storage = MemoryStorage::default();
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        store.track(&campaign, &decided(WINNABLE));
        // The campaign file changed: another seed under index 0.
        let changed = campaign_of(&[&WINNABLE.replace("seed=0", "seed=1")]);
        let back = ProgressStore::load(Box::new(storage));
        assert!(back.progress().is_won(&campaign[0]));
        assert!(!back.progress().is_won(&changed[0]));
        assert!(
            !back.progress().has_won(LevelKey::of(1, &campaign[0].level)),
            "another index"
        );
    }

    #[test]
    fn losses_custom_levels_and_running_matches_record_nothing() {
        let campaign = campaign_of(&[WINNABLE, LOSABLE]);
        let storage = Failing::default();
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        let lost = decided(LOSABLE);
        assert_eq!(lost.state().winner, Some(Faction::Yellow));
        assert!(!human_won(&lost));
        assert_eq!(store.track(&campaign, &lost), None, "a loss");
        let mut running = Session::start(Level::parse(WINNABLE).unwrap()).unwrap();
        running
            .apply(Command::BuildField { at: TileId(1) })
            .unwrap();
        assert_eq!(store.track(&campaign, &running), None, "undecided");
        // A custom level: the winnable one under another name is not in the campaign.
        let custom = decided(&WINNABLE.replace("name=Won", "name=Mine"));
        assert!(human_won(&custom));
        assert_eq!(store.track(&campaign, &custom), None, "custom");
        assert_eq!(*storage.writes.borrow(), 0);
        assert_eq!(storage.load(PROGRESS_SLOT), Ok(None));
    }

    #[test]
    fn a_match_is_looked_at_again_only_when_it_changed_or_a_new_one_began() {
        let campaign = campaign_of(&[WINNABLE]);
        let storage = Failing::default();
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        let won = decided(WINNABLE);
        assert_eq!(store.track(&campaign, &won), Some(0));
        // Forgotten in memory (as if another app had cleared it), the same revision is not
        // looked at again until a match begins.
        store.progress = Progress::default();
        assert_eq!(store.track(&campaign, &won), None);
        store.begin();
        assert_eq!(store.track(&campaign, &won), Some(0));
        assert_eq!(*storage.writes.borrow(), 2);
    }

    #[test]
    fn the_pixel_size_is_written_on_change_and_read_back() {
        let storage = Failing::default();
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        assert_eq!(store.progress().pixel_scale(), None);
        store.set_pixel_scale(4);
        store.set_pixel_scale(4);
        assert_eq!(*storage.writes.borrow(), 1, "only a change is written");
        let back = ProgressStore::load(Box::new(storage.clone()));
        assert_eq!(back.progress().pixel_scale(), Some(4));
    }

    #[test]
    fn a_corrupt_or_unknown_record_is_ignored_with_one_log_line_and_replaced() {
        for (name, text) in [
            ("corrupt", "CLP1\nwon zero 0000000000000000\n"),
            ("unknown version", "CLP9\nwon 0 0000000000000000\n"),
            ("another format", "\u{0}\u{fffd}garbage"),
        ] {
            let storage = Failing::default();
            storage.inner.clone().store(PROGRESS_SLOT, text).unwrap();
            let (store, lines) =
                test_log::capture(|| ProgressStore::load(Box::new(storage.clone())));
            assert_eq!(store.progress(), &Progress::default(), "{name}");
            assert_eq!(lines.len(), 1, "{name}: {lines:?}");
            assert!(
                lines[0].starts_with("WARN progress: ignored"),
                "{name}: {lines:?}"
            );
            assert_eq!(
                storage.load(PROGRESS_SLOT),
                Ok(Some(text.to_owned())),
                "{name}: left alone until the next write"
            );
            let mut store = store;
            store.set_pixel_scale(2);
            assert_eq!(
                storage.load(PROGRESS_SLOT),
                Ok(Some("CLP1\npixel 2\n".to_owned())),
                "{name}: replaced"
            );
        }
    }

    #[test]
    fn an_unreadable_slot_counts_as_nothing_won_with_one_log_line() {
        let storage = Failing::default();
        storage
            .inner
            .clone()
            .store(PROGRESS_SLOT, "CLP1\npixel 1\n")
            .unwrap();
        *storage.read_fails.borrow_mut() = true;
        let (store, lines) = test_log::capture(|| ProgressStore::load(Box::new(storage.clone())));
        assert_eq!(store.progress(), &Progress::default());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("cannot be read"), "{lines:?}");
        assert!(lines[0].contains("SecurityError"), "{lines:?}");
    }

    #[test]
    fn a_refused_write_logs_once_and_the_game_goes_on() {
        let campaign = campaign_of(&[WINNABLE]);
        let storage = Failing::default();
        *storage.write_fails.borrow_mut() = true;
        let mut store = ProgressStore::load(Box::new(storage.clone()));
        let won = decided(WINNABLE);
        let (index, lines) = test_log::capture(|| {
            let index = store.track(&campaign, &won);
            store.set_pixel_scale(1);
            store.set_pixel_scale(2);
            index
        });
        assert_eq!(index, Some(0), "the win counts in memory");
        assert!(store.progress().is_won(&campaign[0]));
        assert_eq!(store.progress().pixel_scale(), Some(2));
        assert_eq!(*storage.writes.borrow(), 3, "every change is tried");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("WARN progress: not saved"),
            "{lines:?}"
        );
        assert!(lines[0].contains("QuotaExceededError"), "{lines:?}");
        // Room again: the next change writes the whole record, and the log says so once.
        *storage.write_fails.borrow_mut() = false;
        let ((), lines) = test_log::capture(|| store.set_pixel_scale(3));
        assert_eq!(lines, ["INFO progress: saved again"]);
        let back = ProgressStore::load(Box::new(storage));
        assert!(back.progress().is_won(&campaign[0]));
        assert_eq!(back.progress().pixel_scale(), Some(3));
    }

    #[test]
    fn campaign_identity_is_the_level_itself() {
        let campaign = campaign_of(&[LOSABLE, WINNABLE]);
        assert_eq!(campaign_index(&campaign, &campaign[1].level), Some(1));
        let pasted = Level::parse(&campaign[1].level.to_string()).unwrap();
        assert_eq!(
            campaign_index(&campaign, &pasted),
            Some(1),
            "the same level pasted"
        );
        let other = Level::parse(&WINNABLE.replace("seed=0", "seed=5")).unwrap();
        assert_eq!(campaign_index(&campaign, &other), None);
        assert_eq!(campaign_index(&[], &other), None);
    }

    #[test]
    fn a_match_resumed_from_its_save_and_won_later_counts() {
        let campaign = campaign_of(&[LOSABLE, WINNABLE]);
        let running = Session::start(Level::parse(WINNABLE).unwrap()).unwrap();
        // CONTINUE after a restart: the match comes back from its saved recording.
        let mut resumed = crate::save::resume(&running.recording().to_string()).unwrap();
        let mut store = ProgressStore::load(Box::new(MemoryStorage::default()));
        store.begin();
        assert_eq!(store.track(&campaign, &resumed), None, "not decided yet");
        resumed.apply(Command::EndTurn).unwrap();
        while resumed.state().winner.is_none() {
            resumed.play_ai().unwrap();
        }
        assert_eq!(store.track(&campaign, &resumed), Some(1));
        assert!(store.progress().is_won(&campaign[1]));
    }

    #[test]
    fn every_shipped_level_is_itself_after_a_save_and_resume() {
        // A campaign match resumed through CONTINUE must still be that campaign level, or its win
        // would go unrecorded: the level read back from the save equals the shipped one.
        for c in Level::campaign() {
            let session = Session::start(c.level.clone()).unwrap();
            let resumed = crate::save::resume(&session.recording().to_string()).unwrap();
            assert_eq!(resumed.level(), &c.level, "{}", c.title);
            assert_eq!(
                LevelKey::of(c.index, resumed.level()),
                LevelKey::of(c.index, &c.level)
            );
        }
    }

    #[test]
    fn the_shipped_campaign_has_one_key_per_level() {
        let campaign = Level::campaign();
        let keys: BTreeSet<_> = campaign
            .iter()
            .map(|c| LevelKey::of(c.index, &c.level).hash)
            .collect();
        assert_eq!(keys.len(), campaign.len(), "no two levels share a hash");
        for c in &campaign {
            assert_eq!(campaign_index(&campaign, &c.level), Some(c.index));
        }
    }
}
