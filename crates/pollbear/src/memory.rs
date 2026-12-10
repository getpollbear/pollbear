//! What PollBear remembers between runs: how often each thing has happened
//! in the app, and which surveys have been shown.
//!
//! It is one small text file in the app's folder, rewritten whole each time.
//! Nothing in it ever leaves the machine.
//!
//! ```text
//! pollbear-history 1
//! first   1796886902123
//! card    1797000000000
//! event   12      export-finished
//! asked   1       1797000000000   1       export-quality
//! ```
//!
//! Fields are separated by tabs and times are milliseconds since 1970. An
//! `asked` line holds how many times the survey was shown, when it was last
//! shown, and whether it was ever answered.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{fs, io};

const FILE: &str = "history.txt";
const HEADER: &str = "pollbear-history 1";
/// More different events than this are not counted.
const MAX_EVENTS: usize = 500;
/// With more surveys than this, the one shown longest ago is forgotten.
const MAX_SURVEYS: usize = 500;
/// Names are told apart by their first this-many characters.
const MAX_NAME: usize = 200;
/// A count that changed is written within this long.
pub(crate) const FLUSH_AFTER: Duration = Duration::from_secs(1);

/// What is remembered about one survey.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// How many times its card has been shown.
    pub times: u64,
    /// When it was last shown, in milliseconds since 1970.
    pub last: u64,
    /// Whether it has ever been answered.
    pub answered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Memory {
    /// When this memory was started: in effect, when PollBear first ran here.
    first_seen: u64,
    /// When any card was last shown.
    last_card: Option<u64>,
    events: BTreeMap<String, u64>,
    surveys: BTreeMap<String, Asked>,
}

/// The part of a name that is remembered.
fn key(name: &str) -> &str {
    match name.char_indices().nth(MAX_NAME) {
        Some((end, _)) => &name[..end],
        None => name,
    }
}

impl Memory {
    pub(crate) fn new(now: u64) -> Self {
        Self {
            first_seen: now,
            last_card: None,
            events: BTreeMap::new(),
            surveys: BTreeMap::new(),
        }
    }

    pub(crate) fn first_seen(&self) -> u64 {
        self.first_seen
    }

    pub(crate) fn last_card(&self) -> Option<u64> {
        self.last_card
    }

    /// How many times `event` has happened.
    pub(crate) fn count(&self, event: &str) -> u64 {
        self.events.get(key(event)).copied().unwrap_or(0)
    }

    pub(crate) fn asked(&self, survey_id: &str) -> Option<Asked> {
        self.surveys.get(key(survey_id)).copied()
    }

    /// True when nothing has happened yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.events.is_empty() && self.surveys.is_empty() && self.last_card.is_none()
    }

    /// Count one more `event`. False if it could not be counted because
    /// there are already too many different events.
    pub(crate) fn bump(&mut self, event: &str) -> bool {
        let event = key(event);
        if let Some(count) = self.events.get_mut(event) {
            *count = count.saturating_add(1);
            return true;
        }
        if self.events.len() >= MAX_EVENTS {
            return false;
        }
        self.events.insert(event.to_owned(), 1);
        true
    }

    pub(crate) fn record_shown(&mut self, survey_id: &str, now: u64) {
        let survey_id = key(survey_id);
        self.last_card = Some(now);
        if !self.surveys.contains_key(survey_id) && self.surveys.len() >= MAX_SURVEYS {
            let oldest = self
                .surveys
                .iter()
                .min_by_key(|(_, asked)| asked.last)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.surveys.remove(&oldest);
            }
        }
        let asked = self.surveys.entry(survey_id.to_owned()).or_default();
        asked.times = asked.times.saturating_add(1);
        asked.last = now;
    }

    pub(crate) fn record_answered(&mut self, survey_id: &str) {
        if let Some(asked) = self.surveys.get_mut(key(survey_id)) {
            asked.answered = true;
        }
    }

    /// Add what `other` remembers to this: counts add up, and the earlier
    /// start and the later showings win.
    pub(crate) fn absorb(&mut self, other: &Memory) {
        self.first_seen = self.first_seen.min(other.first_seen);
        self.last_card = self.last_card.max(other.last_card);
        for (event, count) in &other.events {
            if let Some(mine) = self.events.get_mut(event) {
                *mine = mine.saturating_add(*count);
            } else if self.events.len() < MAX_EVENTS {
                self.events.insert(event.clone(), *count);
            }
        }
        for (id, theirs) in &other.surveys {
            let mine = self.surveys.entry(id.clone()).or_default();
            mine.times = mine.times.saturating_add(theirs.times);
            mine.last = mine.last.max(theirs.last);
            mine.answered |= theirs.answered;
        }
    }

    pub(crate) fn to_text(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "{HEADER}");
        let _ = writeln!(text, "first\t{}", self.first_seen);
        if let Some(last) = self.last_card {
            let _ = writeln!(text, "card\t{last}");
        }
        for (event, count) in &self.events {
            let _ = writeln!(text, "event\t{count}\t{}", escape(event));
        }
        for (id, asked) in &self.surveys {
            let _ = writeln!(
                text,
                "asked\t{}\t{}\t{}\t{}",
                asked.times,
                asked.last,
                u8::from(asked.answered),
                escape(id)
            );
        }
        text
    }

    /// Read a memory back. Lines that make no sense are skipped, so a
    /// damaged file loses what was on those lines and nothing else. A time
    /// later than `now` (the clock was wrong when it was written) is pulled
    /// back to `now`, so it cannot hold a survey back for ever.
    pub(crate) fn from_text(text: &str, now: u64) -> Self {
        let mut memory = Self::new(now);
        for line in text.lines() {
            let Some((kind, rest)) = line.split_once('\t') else {
                continue;
            };
            match kind {
                "first" => {
                    if let Ok(at) = rest.parse::<u64>() {
                        memory.first_seen = at.min(now);
                    }
                }
                "card" => {
                    if let Ok(at) = rest.parse::<u64>() {
                        memory.last_card = Some(at.min(now));
                    }
                }
                "event" => {
                    if let Some((count, name)) = rest.split_once('\t')
                        && let Ok(count) = count.parse::<u64>()
                        && memory.events.len() < MAX_EVENTS
                    {
                        memory.events.insert(unescape(name), count);
                    }
                }
                "asked" => {
                    let mut fields = rest.splitn(4, '\t');
                    if let (Some(times), Some(last), Some(answered), Some(id)) =
                        (fields.next(), fields.next(), fields.next(), fields.next())
                        && let (Ok(times), Ok(last)) = (times.parse::<u64>(), last.parse::<u64>())
                        && memory.surveys.len() < MAX_SURVEYS
                    {
                        memory.surveys.insert(
                            unescape(id),
                            Asked {
                                times,
                                last: last.min(now),
                                answered: answered == "1",
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        memory
    }
}

/// `name` with the characters that would break a line or a field written
/// out as two plain ones.
fn escape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// The file a memory is kept in.
#[derive(Debug)]
pub(crate) struct Store {
    path: PathBuf,
}

/// Saves take turns, so two cards writing at once cannot trip over the same
/// half-written file.
static SAVING: Mutex<()> = Mutex::new(());

impl Store {
    /// Open the memory kept in `dir`, starting a new one if there is none.
    pub(crate) fn open(dir: &Path, now: u64) -> io::Result<(Self, Memory)> {
        fs::create_dir_all(dir)?;
        let store = Self {
            path: dir.join(FILE),
        };
        let memory = match fs::read(&store.path) {
            // Read leniently: a damaged file is a reason to start again, not
            // a reason to stop for good.
            Ok(bytes) => Memory::from_text(&String::from_utf8_lossy(&bytes), now),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Memory::new(now),
            Err(e) => return Err(e),
        };
        // Write it straight back. On a new install that fixes the first-run
        // time, and it shows now, not later, whether the folder can be
        // written to.
        store.save(&memory)?;
        Ok((store, memory))
    }

    fn save(&self, memory: &Memory) -> io::Result<()> {
        let _turn = SAVING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Write to one side and rename, so a crash cannot leave half a file
        // where a whole one is expected.
        let partial = self.path.with_extension("partial");
        fs::write(&partial, memory.to_text())?;
        fs::rename(&partial, &self.path)
    }
}

/// A memory together with where it is kept and whether that is working.
pub(crate) struct Notebook {
    pub(crate) memory: Memory,
    store: Option<Store>,
    /// The folder could not be opened, or the last save did not work.
    failed: bool,
    /// Counts have changed since the last save.
    dirty: bool,
    /// When the write that [`Notebook::touch`] asked for is due.
    flush_due: Option<Instant>,
}

impl Notebook {
    /// Remembers for this run only.
    pub(crate) fn unkept(now: u64) -> Self {
        Self {
            memory: Memory::new(now),
            store: None,
            failed: false,
            dirty: false,
            flush_due: None,
        }
    }

    /// Stands in when the app's folder could not be used. Nothing can be
    /// promised to happen only once, so no rule gets to ask.
    pub(crate) fn failed(now: u64) -> Self {
        let mut notebook = Self::unkept(now);
        notebook.failed = true;
        notebook
    }

    fn kept(store: Store, memory: Memory) -> Self {
        Self {
            memory,
            store: Some(store),
            failed: false,
            dirty: false,
            flush_due: None,
        }
    }

    /// Whether this is written to a file.
    pub(crate) fn is_kept(&self) -> bool {
        self.store.is_some()
    }

    pub(crate) fn has_failed(&self) -> bool {
        self.failed
    }

    /// Write everything now. For what must not be lost: that a card was
    /// shown, or answered.
    pub(crate) fn save(&mut self) {
        self.dirty = false;
        self.flush_due = None;
        if let Some(store) = &self.store {
            self.failed = match store.save(&self.memory) {
                Ok(()) => false,
                Err(e) => {
                    crate::note(format_args!("could not save what has been asked: {e}"));
                    true
                }
            };
        }
    }

    /// A count changed. Counts can change often, so they are written a
    /// moment later, together. Returns true when the caller should arrange
    /// for [`Notebook::flush`] to run after [`FLUSH_AFTER`].
    pub(crate) fn touch(&mut self, now: Instant) -> bool {
        if self.store.is_none() {
            return false;
        }
        self.dirty = true;
        // A write that is long overdue was arranged through a window that
        // has since gone away. Arrange another instead of waiting for ever.
        let arranged = self
            .flush_due
            .is_some_and(|due| now < due + FLUSH_AFTER * 4);
        if arranged {
            return false;
        }
        self.flush_due = Some(now + FLUSH_AFTER);
        true
    }

    /// Write the counts that [`Notebook::touch`] put off.
    pub(crate) fn flush(&mut self) {
        if self.dirty {
            self.save();
        } else {
            self.flush_due = None;
        }
    }
}

impl Drop for Notebook {
    fn drop(&mut self) {
        if self.dirty {
            self.save();
        }
    }
}

/// A file and the notebook that is open on it.
type OpenNotebook = (PathBuf, Weak<RefCell<Notebook>>);

thread_local! {
    /// The notebooks open on this thread. Two cards in one app (one per
    /// window, say) that remember in the same folder share one, so neither
    /// overwrites what the other noted. There are only ever a few, so a
    /// list does.
    static OPEN: RefCell<Vec<OpenNotebook>> = const { RefCell::new(Vec::new()) };
}

/// The notebook for `store`'s file on this thread: the one already open, or
/// a new one starting from `memory`.
pub(crate) fn share(store: Store, memory: Memory) -> Rc<RefCell<Notebook>> {
    let file = fs::canonicalize(&store.path).unwrap_or_else(|_| store.path.clone());
    OPEN.with(|open| {
        let mut open = open.borrow_mut();
        open.retain(|(_, notebook)| notebook.strong_count() > 0);
        let existing = open
            .iter()
            .find(|(path, _)| *path == file)
            .and_then(|(_, notebook)| notebook.upgrade());
        if let Some(existing) = existing {
            return existing;
        }
        let notebook = Rc::new(RefCell::new(Notebook::kept(store, memory)));
        open.push((file, Rc::downgrade(&notebook)));
        notebook
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    const T0: u64 = 1_800_000_000_000;

    fn sample() -> Memory {
        let mut memory = Memory::new(T0);
        for _ in 0..12 {
            memory.bump("export-finished");
        }
        memory.bump("app-opened");
        memory.record_shown("export-quality", T0 + 5_000);
        memory.record_answered("export-quality");
        memory.record_shown("how-did-you-hear", T0 + 9_000);
        memory
    }

    #[test]
    fn it_counts_events_and_remembers_what_was_shown() {
        let memory = sample();
        assert_eq!(memory.count("export-finished"), 12);
        assert_eq!(memory.count("never-happened"), 0);
        assert_eq!(
            memory.asked("export-quality"),
            Some(Asked {
                times: 1,
                last: T0 + 5_000,
                answered: true
            })
        );
        assert_eq!(
            memory.asked("how-did-you-hear").map(|a| a.answered),
            Some(false)
        );
        assert_eq!(memory.asked("unknown"), None);
        assert_eq!(memory.last_card(), Some(T0 + 9_000));
        assert_eq!(memory.first_seen(), T0);
    }

    #[test]
    fn it_reads_back_what_it_wrote() {
        let memory = sample();
        let text = memory.to_text();
        assert!(text.starts_with("pollbear-history 1\n"));
        assert!(text.contains("event\t12\texport-finished\n"));
        assert!(text.contains(&format!("asked\t1\t{}\t1\texport-quality\n", T0 + 5_000)));
        assert_eq!(Memory::from_text(&text, T0 + 10_000), memory);
    }

    #[test]
    fn awkward_names_survive_the_file() {
        let mut memory = Memory::new(T0);
        let names = [
            "tab\tinside",
            "line\nbreak",
            "back\\slash",
            "carriage\rreturn",
            " spaces around ",
            "caf\u{e9} \u{1f43b}",
            "\\n is not a newline",
            "",
        ];
        for name in names {
            memory.bump(name);
            memory.record_shown(name, T0 + 1);
        }
        let back = Memory::from_text(&memory.to_text(), T0 + 2);
        assert_eq!(back, memory);
        for name in names {
            assert_eq!(back.count(name), 1, "{name:?}");
            assert!(back.asked(name).is_some(), "{name:?}");
        }
    }

    #[test]
    fn a_damaged_file_loses_only_its_bad_lines() {
        let text = "pollbear-history 1\n\
                    first\tnot-a-number\n\
                    event\t3\texport\n\
                    event\tmany\timport\n\
                    something new\tfrom a later version\n\
                    asked\t1\n\
                    \0\0\0\n\
                    asked\t2\t1800000000500\t0\tkept\n";
        let memory = Memory::from_text(text, T0 + 1_000);
        assert_eq!(memory.count("export"), 3);
        assert_eq!(memory.count("import"), 0);
        assert_eq!(memory.asked("kept").map(|a| a.times), Some(2));
        // With no usable start time, it starts now.
        assert_eq!(memory.first_seen(), T0 + 1_000);
        // And nonsense is simply an empty memory.
        assert!(Memory::from_text("\u{fffd}\u{fffd} not ours at all", T0).is_empty());
    }

    #[test]
    fn times_from_the_future_are_pulled_back() {
        let mut memory = Memory::new(T0 + 900_000);
        memory.record_shown("s", T0 + 900_000);
        let back = Memory::from_text(&memory.to_text(), T0);
        assert_eq!(back.first_seen(), T0);
        assert_eq!(back.last_card(), Some(T0));
        assert_eq!(back.asked("s").map(|a| a.last), Some(T0));
    }

    #[test]
    fn there_is_a_limit_to_how_many_events_are_counted() {
        let mut memory = Memory::new(T0);
        for i in 0..MAX_EVENTS {
            assert!(memory.bump(&format!("event-{i}")));
        }
        assert!(!memory.bump("one-too-many"));
        assert_eq!(memory.count("one-too-many"), 0);
        // The ones already known still count.
        assert!(memory.bump("event-0"));
        assert_eq!(memory.count("event-0"), 2);
    }

    #[test]
    fn very_long_names_are_told_apart_by_their_start() {
        let mut memory = Memory::new(T0);
        let long = "x".repeat(MAX_NAME + 50);
        let same_start = format!("{}yyy", "x".repeat(MAX_NAME));
        assert!(memory.bump(&long));
        assert_eq!(memory.count(&same_start), 1);
        memory.record_shown(&long, T0);
        assert!(memory.asked(&same_start).is_some());
        // A name of multi-byte characters is cut between characters.
        let bears = "\u{1f43b}".repeat(MAX_NAME + 1);
        assert!(memory.bump(&bears));
        assert_eq!(memory.count(&bears), 1);
    }

    #[test]
    fn with_too_many_surveys_the_oldest_is_forgotten() {
        let mut memory = Memory::new(T0);
        for i in 0..MAX_SURVEYS as u64 {
            memory.record_shown(&format!("survey-{i}"), T0 + i);
        }
        memory.record_shown("newest", T0 + 10_000);
        assert_eq!(memory.asked("survey-0"), None);
        assert!(memory.asked("survey-1").is_some());
        assert!(memory.asked("newest").is_some());
    }

    #[test]
    fn absorbing_adds_counts_and_keeps_the_later_showing() {
        let mut kept = Memory::new(T0);
        kept.bump("export");
        kept.record_shown("a", T0 + 100);

        let mut this_run = Memory::new(T0 - 50);
        this_run.bump("export");
        this_run.bump("launch");
        this_run.record_shown("a", T0 + 900);
        this_run.record_answered("a");
        this_run.record_shown("b", T0 + 950);

        kept.absorb(&this_run);
        assert_eq!(kept.count("export"), 2);
        assert_eq!(kept.count("launch"), 1);
        assert_eq!(
            kept.asked("a"),
            Some(Asked {
                times: 2,
                last: T0 + 900,
                answered: true
            })
        );
        assert!(kept.asked("b").is_some());
        assert_eq!(kept.last_card(), Some(T0 + 950));
        assert_eq!(kept.first_seen(), T0 - 50);
    }

    #[test]
    fn a_new_folder_gets_a_file_straight_away() {
        let scratch = Scratch::new("memory-new");
        let dir = scratch.0.join("not").join("made").join("yet");
        let (_store, memory) = Store::open(&dir, T0).unwrap();
        assert!(memory.is_empty());
        let text = fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(text, format!("pollbear-history 1\nfirst\t{T0}\n"));
    }

    #[test]
    fn what_was_saved_is_there_on_the_next_run() {
        let scratch = Scratch::new("memory-restart");
        let (store, mut memory) = Store::open(&scratch.0, T0).unwrap();
        memory.bump("export");
        memory.record_shown("s", T0 + 10);
        store.save(&memory).unwrap();
        drop(store);

        let (_store, back) = Store::open(&scratch.0, T0 + 86_400_000).unwrap();
        assert_eq!(back, memory);
        // The first-run time is the first run's, not this one's.
        assert_eq!(back.first_seen(), T0);
        // No half-written file is left behind.
        assert!(!scratch.0.join("history.partial").exists());
    }

    #[test]
    fn a_file_that_is_not_text_starts_a_new_memory() {
        let scratch = Scratch::new("memory-binary");
        fs::write(scratch.0.join(FILE), [0xff, 0xfe, 0x00, 0x9f, b'\n', 0x80]).unwrap();
        let (_store, memory) = Store::open(&scratch.0, T0).unwrap();
        assert!(memory.is_empty());
        assert_eq!(memory.first_seen(), T0);
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error() {
        let scratch = Scratch::new("memory-blocked");
        let in_the_way = scratch.0.join("a-file");
        fs::write(&in_the_way, "not a folder").unwrap();
        assert!(Store::open(&in_the_way.join("pollbear"), T0).is_err());
    }

    #[test]
    fn a_notebook_without_a_file_never_asks_for_a_write() {
        let mut notebook = Notebook::unkept(T0);
        notebook.memory.bump("export");
        assert!(!notebook.touch(Instant::now()));
        notebook.save();
        assert!(!notebook.has_failed());
        assert!(!notebook.is_kept());
    }

    #[test]
    fn counts_are_written_together_a_moment_later() {
        let scratch = Scratch::new("memory-flush");
        let (store, memory) = Store::open(&scratch.0, T0).unwrap();
        let mut notebook = Notebook::kept(store, memory);
        let start = Instant::now();

        notebook.memory.bump("export");
        assert!(notebook.touch(start), "the first change arranges a write");
        notebook.memory.bump("export");
        assert!(
            !notebook.touch(start + Duration::from_millis(10)),
            "later changes ride along"
        );
        let on_disk = || fs::read_to_string(scratch.0.join(FILE)).unwrap();
        assert!(!on_disk().contains("export"), "nothing is written yet");

        notebook.flush();
        assert!(on_disk().contains("event\t2\texport\n"));
        // After the write, the next change arranges a new one.
        notebook.memory.bump("export");
        assert!(notebook.touch(start + Duration::from_millis(20)));
    }

    #[test]
    fn a_write_that_never_came_does_not_block_later_ones() {
        let scratch = Scratch::new("memory-stale");
        let (store, memory) = Store::open(&scratch.0, T0).unwrap();
        let mut notebook = Notebook::kept(store, memory);
        let start = Instant::now();
        assert!(notebook.touch(start));
        // The timer never fires: its window was closed.
        assert!(!notebook.touch(start + FLUSH_AFTER * 2));
        assert!(notebook.touch(start + FLUSH_AFTER * 6));
    }

    #[test]
    fn unsaved_counts_are_written_when_the_notebook_goes() {
        let scratch = Scratch::new("memory-drop");
        let (store, memory) = Store::open(&scratch.0, T0).unwrap();
        let mut notebook = Notebook::kept(store, memory);
        notebook.memory.bump("export");
        notebook.touch(Instant::now());
        drop(notebook);
        let (_store, back) = Store::open(&scratch.0, T0).unwrap();
        assert_eq!(back.count("export"), 1);
    }

    #[test]
    fn a_failed_save_is_noticed_and_a_later_one_clears_it() {
        let scratch = Scratch::new("memory-fail");
        let dir = scratch.0.join("pollbear");
        let (store, memory) = Store::open(&dir, T0).unwrap();
        let mut notebook = Notebook::kept(store, memory);

        fs::remove_dir_all(&dir).unwrap();
        notebook.memory.record_shown("s", T0);
        notebook.save();
        assert!(notebook.has_failed());

        fs::create_dir_all(&dir).unwrap();
        notebook.save();
        assert!(!notebook.has_failed());
        assert!(
            fs::read_to_string(dir.join(FILE))
                .unwrap()
                .contains("\ts\n")
        );
    }

    #[test]
    fn two_cards_in_one_folder_share_a_notebook() {
        let scratch = Scratch::new("memory-share");
        let (store, memory) = Store::open(&scratch.0, T0).unwrap();
        let first = share(store, memory);
        first.borrow_mut().memory.bump("export");

        // A second card opens the same folder while the first is alive. It
        // read the file before the count above was written, and must not
        // bring that older copy back.
        let (store, stale) = Store::open(&scratch.0, T0).unwrap();
        let second = share(store, stale);
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(second.borrow().memory.count("export"), 1);

        // Once every card is gone, the next one starts from the file.
        first.borrow_mut().save();
        drop(first);
        drop(second);
        let (store, fresh) = Store::open(&scratch.0, T0).unwrap();
        let third = share(store, fresh);
        assert_eq!(third.borrow().memory.count("export"), 1);
        assert_eq!(Rc::strong_count(&third), 1);
    }
}
