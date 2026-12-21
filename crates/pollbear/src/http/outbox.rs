//! Answers waiting to be sent, kept on disk until the server has them.
//!
//! Each answer is one small file. It is written before the first attempt to
//! send it and deleted only once the server has it (or has refused it for
//! good), so an answer given offline, or just before the app quits, goes out
//! the next time there is a connection.
//!
//! Each place answers are sent to has a queue of its own, a folder inside
//! `outbox` in the app's folder, so an app that sends to two places never
//! sends one's rows to the other.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::record::unix_millis;
use super::transport::{Request, Transport, Verdict, verdict};

/// Never keep more than this many unsent answers; the oldest go first.
const MAX_PENDING: usize = 500;
/// An answer that could not be sent for this long is given up on.
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How many answers to send in one pass before yielding.
const BATCH: usize = 50;
/// The folder, inside the app's own, that every queue is in.
const FOLDER: &str = "outbox";

pub(crate) struct Endpoint {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub timeout: Duration,
    /// The name of this endpoint's queue: see [`queue_name`].
    pub queue: String,
}

/// The name of the folder a sink keeps its unsent rows in, made from where
/// it sends them: the address, and any headers the app added. The same
/// place gets the same name on every run, so rows left by an earlier run
/// still go out, and two places never get the same one, so neither sends
/// the other's rows.
///
/// Changing the address or one of those headers therefore starts a new
/// queue. Rows still waiting in the old one are not sent to the new place:
/// they stay put until they are too old to send, and are then cleared away
/// (see [`Outbox::sweep`]).
pub(crate) fn queue_name(url: &str, headers: &[(String, String)]) -> String {
    // Header names are the same whatever their case, and the order they
    // were added in says nothing about where a row goes.
    let mut headers: Vec<(String, &str)> = headers
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.as_str()))
        .collect();
    headers.sort();

    // FNV-1a. It has to give the same answer on every platform and in every
    // version, which the hashers in the standard library do not promise.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(url.as_bytes());
    for (name, value) in &headers {
        // Neither an address nor a header can hold a line break, so this
        // cannot be confused with a longer address.
        feed(b"\n");
        feed(name.as_bytes());
        feed(b":");
        feed(value.as_bytes());
    }
    format!("{hash:016x}")
}

/// Why an answer was not delivered. Passed to the sink's error callback.
///
/// More reasons may be added, so a `match` on this needs a `_` arm.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeliveryError {
    /// The server answered with a status that will not change on a retry
    /// (a bad key, a missing table, a row it refuses, a redirect to another
    /// address). The answer was dropped.
    Rejected {
        /// The HTTP status the server answered with.
        status: u16,
    },
    /// No answer from the server. The answer is kept and will be retried.
    Unreachable {
        /// What went wrong, as the system's networking put it.
        reason: String,
    },
    /// The queue on disk could not be read or written.
    Storage {
        /// What went wrong.
        reason: String,
    },
}

impl std::fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeliveryError::Rejected { status } => {
                write!(
                    f,
                    "the server refused an answer (HTTP {status}); it was dropped"
                )
            }
            DeliveryError::Unreachable { reason } => {
                write!(f, "could not reach the server ({reason}); will retry")
            }
            DeliveryError::Storage { reason } => write!(f, "answer queue: {reason}"),
        }
    }
}

impl std::error::Error for DeliveryError {}

/// Called on the sending thread when an answer is refused, the server
/// cannot be reached, or the queue cannot be written.
pub(crate) type ErrorCallback = Box<dyn FnMut(&DeliveryError) + Send>;

/// The result of one pass over the queue.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    /// Nothing is waiting.
    Empty,
    /// Some were sent and more are waiting; go again straight away.
    More,
    /// The server could not be reached; wait before trying again.
    Blocked,
}

pub(crate) struct Outbox {
    /// The folder all of this app's queues are in.
    root: PathBuf,
    /// This endpoint's own queue, a folder inside `root`.
    dir: PathBuf,
    endpoint: Endpoint,
    transport: Box<dyn Transport>,
    on_error: ErrorCallback,
}

impl Outbox {
    /// Open this endpoint's queue in `dir`, the app's folder, making it if
    /// this is the first time anything is sent there.
    pub(crate) fn open(
        dir: &Path,
        endpoint: Endpoint,
        transport: Box<dyn Transport>,
        on_error: ErrorCallback,
    ) -> io::Result<Self> {
        let root = dir.join(FOLDER);
        let dir = root.join(&endpoint.queue);
        fs::create_dir_all(&dir)?;
        Ok(Self {
            root,
            dir,
            endpoint,
            transport,
            on_error,
        })
    }

    /// Put an answer in the queue. `id` is its row id; `body` is the JSON.
    pub(crate) fn store(&mut self, id: &str, body: &str, now: SystemTime) {
        // The name sorts by time, so the queue drains oldest first.
        let name = format!("{:015}-{id}.json", unix_millis(now));
        let path = self.dir.join(&name);
        let partial = self.dir.join(format!("{name}.partial"));
        // Write to one side and rename, so a crash cannot leave half a file
        // where a whole one is expected.
        let write = || fs::write(&partial, body).and_then(|()| fs::rename(&partial, &path));
        // The folder may have gone since it was opened: someone cleared the
        // app's data, or another sink found it empty and long unused (see
        // `sweep`). An answer is worth making it again for.
        let written = write().or_else(|_| fs::create_dir_all(&self.dir).and_then(|()| write()));
        if let Err(e) = written {
            let _ = fs::remove_file(&partial);
            self.report(DeliveryError::Storage {
                reason: format!("could not save an answer: {e}"),
            });
        }
        self.trim(now);
    }

    /// Queued answers, oldest first.
    pub(crate) fn pending(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    /// Drop answers that are too old, and the oldest beyond the cap.
    pub(crate) fn trim(&mut self, now: SystemTime) {
        let cutoff = unix_millis(now).saturating_sub(MAX_AGE.as_millis());
        let mut files = self.pending();
        files.retain(|path| {
            let too_old = queued_at(path).is_some_and(|at| at < cutoff);
            if too_old {
                let _ = fs::remove_file(path);
            }
            !too_old
        });
        if files.len() > MAX_PENDING {
            for path in &files[..files.len() - MAX_PENDING] {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// Clear away what nothing will ever send. A queue is only sent by the
    /// sink it belongs to, so the rows of a place the app has stopped
    /// sending to would otherwise stay on disk for good. This removes rows
    /// too old to send from every queue, and a queue other than this one
    /// once it is empty and has not been touched for as long.
    pub(crate) fn sweep(&self, now: SystemTime) {
        let cutoff = unix_millis(now).saturating_sub(MAX_AGE.as_millis());
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for queue in entries.filter_map(Result::ok).map(|entry| entry.path()) {
            if !queue.is_dir() {
                continue;
            }
            // Asked first, because emptying the folder counts as touching it.
            let unused = fs::metadata(&queue)
                .and_then(|folder| folder.modified())
                .is_ok_and(|changed| unix_millis(changed) < cutoff);
            remove_older_than(&queue, cutoff);
            if unused && queue != self.dir {
                // Fails, as it should, while anything is left inside. A
                // sink that still uses it makes it again: see `store`.
                let _ = fs::remove_dir(&queue);
            }
        }
    }

    /// Try to send what is waiting, oldest first.
    pub(crate) fn send_pending(&mut self) -> Pass {
        let files = self.pending();
        if files.is_empty() {
            return Pass::Empty;
        }
        for path in files.iter().take(BATCH) {
            let body = match fs::read(path) {
                Ok(body) => body,
                Err(e) => {
                    // Unreadable now is unreadable later. Do not let one bad
                    // file block the rest.
                    let _ = fs::remove_file(path);
                    self.report(DeliveryError::Storage {
                        reason: format!("could not read a queued answer: {e}"),
                    });
                    continue;
                }
            };
            let result = self.transport.post(&Request {
                url: &self.endpoint.url,
                headers: &self.endpoint.headers,
                body: &body,
                timeout: self.endpoint.timeout,
            });
            match verdict(&result) {
                Verdict::Delivered => {
                    let _ = fs::remove_file(path);
                }
                Verdict::Rejected => {
                    let _ = fs::remove_file(path);
                    self.report(DeliveryError::Rejected {
                        status: result.unwrap_or_default(),
                    });
                }
                Verdict::Retry => {
                    self.report(DeliveryError::Unreachable {
                        reason: match result {
                            Ok(status) => format!("HTTP {status}"),
                            Err(reason) => reason,
                        },
                    });
                    return Pass::Blocked;
                }
            }
        }
        if files.len() > BATCH {
            Pass::More
        } else {
            Pass::Empty
        }
    }

    fn report(&mut self, error: DeliveryError) {
        (self.on_error)(&error);
    }
}

/// When a queued file was stored, from its name.
fn queued_at(path: &Path) -> Option<u128> {
    path.file_name()?.to_str()?.split('-').next()?.parse().ok()
}

/// Delete the queued files in `dir` that were stored before `cutoff`,
/// half-written ones included. Whatever is not named as a queued file stays.
fn remove_older_than(dir: &Path, cutoff: u128) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
        if path.is_file() && queued_at(&path).is_some_and(|at| at < cutoff) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// How long to wait after `failures` failed passes in a row: doubling from
/// `base`, capped at `cap`.
pub(crate) fn backoff(base: Duration, cap: Duration, failures: u32) -> Duration {
    let factor = 1u32
        .checked_shl(failures.saturating_sub(1))
        .unwrap_or(u32::MAX);
    base.checked_mul(factor).unwrap_or(cap).min(cap)
}

#[cfg(test)]
pub(crate) mod testing {
    //! A stand-in server, for tests.

    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::super::transport::{Request, Transport};

    /// Answers each request with the next scripted result (the last one
    /// repeats) and records what it was sent.
    #[derive(Clone, Default)]
    pub(crate) struct FakeTransport {
        pub script: Arc<Mutex<VecDeque<Result<u16, String>>>>,
        pub sent: Arc<Mutex<Vec<String>>>,
    }

    impl FakeTransport {
        pub(crate) fn answering(results: impl IntoIterator<Item = Result<u16, String>>) -> Self {
            Self {
                script: Arc::new(Mutex::new(results.into_iter().collect())),
                sent: Arc::default(),
            }
        }

        pub(crate) fn bodies(&self) -> Vec<String> {
            self.sent.lock().unwrap().clone()
        }
    }

    impl Transport for FakeTransport {
        fn post(&self, request: &Request<'_>) -> Result<u16, String> {
            let mut script = self.script.lock().unwrap();
            let result = if script.len() > 1 {
                script.pop_front().unwrap()
            } else {
                script.front().cloned().unwrap_or(Ok(201))
            };
            if result.is_ok() {
                self.sent
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(request.body).into_owned());
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeTransport;
    use super::*;
    use crate::testing::Scratch;
    use std::sync::{Arc, Mutex};
    use std::time::UNIX_EPOCH;

    fn endpoint() -> Endpoint {
        endpoint_at("https://example.test/answers")
    }

    fn endpoint_at(url: &str) -> Endpoint {
        Endpoint {
            url: url.to_owned(),
            headers: Vec::new(),
            timeout: Duration::from_secs(1),
            queue: queue_name(url, &[]),
        }
    }

    struct Fixture {
        outbox: Outbox,
        transport: FakeTransport,
        errors: Arc<Mutex<Vec<DeliveryError>>>,
        _scratch: Scratch,
    }

    fn fixture(results: impl IntoIterator<Item = Result<u16, String>>) -> Fixture {
        let scratch = Scratch::new("outbox");
        let transport = FakeTransport::answering(results);
        let errors = Arc::new(Mutex::new(Vec::new()));
        let log = errors.clone();
        let outbox = Outbox::open(
            &scratch.0,
            endpoint(),
            Box::new(transport.clone()),
            Box::new(move |e| log.lock().unwrap().push(e.clone())),
        )
        .unwrap();
        Fixture {
            outbox,
            transport,
            errors,
            _scratch: scratch,
        }
    }

    fn at(millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(1_800_000_000_000 + millis)
    }

    #[test]
    fn sends_oldest_first_and_forgets_what_arrived() {
        let mut f = fixture([Ok(201)]);
        f.outbox.store("b", "second", at(2));
        f.outbox.store("a", "first", at(1));
        f.outbox.store("c", "third", at(3));
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert_eq!(f.transport.bodies(), ["first", "second", "third"]);
        assert!(f.outbox.pending().is_empty());
    }

    #[test]
    fn keeps_everything_while_the_server_cannot_be_reached() {
        let mut f = fixture([Err("offline".to_owned())]);
        f.outbox.store("a", "first", at(1));
        f.outbox.store("b", "second", at(2));
        assert_eq!(f.outbox.send_pending(), Pass::Blocked);
        assert_eq!(f.outbox.pending().len(), 2);
        assert_eq!(
            *f.errors.lock().unwrap(),
            [DeliveryError::Unreachable {
                reason: "offline".to_owned()
            }]
        );
    }

    #[test]
    fn an_answer_given_offline_goes_out_once_the_server_is_back() {
        let mut f = fixture([
            Err("offline".to_owned()),
            Err("offline".to_owned()),
            Ok(201),
        ]);
        f.outbox.store("a", "first", at(1));
        assert_eq!(f.outbox.send_pending(), Pass::Blocked);
        assert_eq!(f.outbox.send_pending(), Pass::Blocked);
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert_eq!(f.transport.bodies(), ["first"]);
        assert!(f.outbox.pending().is_empty());
    }

    #[test]
    fn survives_a_restart() {
        let scratch = Scratch::new("restart");
        let offline = FakeTransport::answering([Err("offline".to_owned())]);
        let mut first =
            Outbox::open(&scratch.0, endpoint(), Box::new(offline), Box::new(|_| {})).unwrap();
        first.store("a", "first", at(1));
        assert_eq!(first.send_pending(), Pass::Blocked);
        drop(first);

        // A new process, with a connection this time.
        let online = FakeTransport::answering([Ok(201)]);
        let mut second = Outbox::open(
            &scratch.0,
            endpoint(),
            Box::new(online.clone()),
            Box::new(|_| {}),
        )
        .unwrap();
        assert_eq!(second.send_pending(), Pass::Empty);
        assert_eq!(online.bodies(), ["first"]);
    }

    #[test]
    fn a_refused_answer_is_dropped_and_does_not_block_the_rest() {
        let mut f = fixture([Ok(400), Ok(201)]);
        f.outbox.store("a", "bad", at(1));
        f.outbox.store("b", "good", at(2));
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert!(f.outbox.pending().is_empty());
        assert_eq!(f.transport.bodies(), ["bad", "good"]);
        assert_eq!(
            *f.errors.lock().unwrap(),
            [DeliveryError::Rejected { status: 400 }]
        );
    }

    #[test]
    fn a_duplicate_is_treated_as_already_delivered() {
        let mut f = fixture([Ok(409)]);
        f.outbox.store("a", "first", at(1));
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert!(f.outbox.pending().is_empty());
        assert!(f.errors.lock().unwrap().is_empty());
    }

    #[test]
    fn the_queue_is_capped_and_drops_the_oldest() {
        let mut f = fixture([Err("offline".to_owned())]);
        for i in 0..(MAX_PENDING as u64 + 20) {
            f.outbox
                .store(&format!("id{i}"), &format!("body{i}"), at(i));
        }
        let pending = f.outbox.pending();
        assert_eq!(pending.len(), MAX_PENDING);
        let oldest = fs::read_to_string(&pending[0]).unwrap();
        assert_eq!(oldest, "body20");
    }

    #[test]
    fn answers_that_waited_too_long_are_given_up_on() {
        let mut f = fixture([Err("offline".to_owned())]);
        f.outbox.store("old", "old", at(0));
        let later = at(0) + MAX_AGE + Duration::from_secs(60);
        f.outbox.store("new", "new", later);
        let pending = f.outbox.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(fs::read_to_string(&pending[0]).unwrap(), "new");
    }

    #[test]
    fn a_half_written_file_is_never_sent() {
        let mut f = fixture([Ok(201)]);
        fs::write(f.outbox.dir.join("000000000000001-x.json.partial"), "half").unwrap();
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert!(f.transport.bodies().is_empty());
    }

    #[test]
    fn large_queues_drain_in_batches() {
        let mut f = fixture([Ok(201)]);
        for i in 0..(BATCH as u64 + 5) {
            f.outbox.store(&format!("id{i}"), "x", at(i));
        }
        assert_eq!(f.outbox.send_pending(), Pass::More);
        assert_eq!(f.outbox.pending().len(), 5);
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
    }

    #[test]
    fn a_place_keeps_its_queue_and_shares_it_with_no_other() {
        let url = "https://example.test/answers";
        let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let keyed = [header("X-Key", "one")];

        // Written out, because a name that came out differently in a later
        // version would leave behind every row waiting on disk in an app
        // that updates PollBear.
        assert_eq!(queue_name(url, &[]), "0d8fac8a2cef182e");
        assert_eq!(queue_name(url, &keyed), "2234dee21d0be8a4");

        // Another address is another place, and so is another key, whether
        // it rides in the address or in a header.
        assert_ne!(
            queue_name("https://example.test/answers?key=a", &[]),
            queue_name("https://example.test/answers?key=b", &[])
        );
        assert_ne!(
            queue_name(url, &keyed),
            queue_name(url, &[header("X-Key", "two")])
        );
        assert_ne!(queue_name(url, &keyed), queue_name(url, &[]));

        // How the headers are spelled, and the order they were added in,
        // make no difference.
        assert_eq!(
            queue_name(url, &[header("X-Key", "one"), header("X-Other", "1")]),
            queue_name(url, &[header("x-other", "1"), header("x-key", "one")])
        );
    }

    #[test]
    fn two_queues_in_one_app_keep_their_rows_apart() {
        let scratch = Scratch::new("two-queues");
        let first_server = FakeTransport::answering([Ok(201)]);
        let second_server = FakeTransport::answering([Ok(201)]);
        let mut first = Outbox::open(
            &scratch.0,
            endpoint_at("https://one.example.test/answers"),
            Box::new(first_server.clone()),
            Box::new(|_| {}),
        )
        .unwrap();
        let mut second = Outbox::open(
            &scratch.0,
            endpoint_at("https://two.example.test/answers"),
            Box::new(second_server.clone()),
            Box::new(|_| {}),
        )
        .unwrap();
        first.store("a", "for the first", at(1));
        second.store("b", "for the second", at(2));

        assert_eq!(first.send_pending(), Pass::Empty);
        assert_eq!(first_server.bodies(), ["for the first"]);
        assert_eq!(second.pending().len(), 1, "the second's row is its own");

        assert_eq!(second.send_pending(), Pass::Empty);
        assert_eq!(second_server.bodies(), ["for the second"]);
        assert_eq!(first_server.bodies(), ["for the first"]);
    }

    #[test]
    fn a_queue_whose_folder_has_gone_is_made_again() {
        let mut f = fixture([Ok(201)]);
        fs::remove_dir_all(&f.outbox.root).unwrap();
        f.outbox.store("a", "first", at(1));
        assert_eq!(f.outbox.send_pending(), Pass::Empty);
        assert_eq!(f.transport.bodies(), ["first"]);
        assert!(f.errors.lock().unwrap().is_empty());
    }

    #[test]
    fn rows_nothing_will_send_are_cleared_away_once_too_old() {
        let f = fixture([Ok(201)]);
        let now = SystemTime::now();
        let long_ago = now - MAX_AGE - Duration::from_secs(60);
        let named = |when: SystemTime, id: &str| format!("{:015}-{id}.json", unix_millis(when));

        // The queue of a place this app no longer sends to.
        let dropped = f.outbox.root.join("0123456789abcdef");
        fs::create_dir_all(&dropped).unwrap();
        let old = dropped.join(named(long_ago, "old"));
        let young = dropped.join(named(now, "young"));
        fs::write(&old, "old").unwrap();
        fs::write(&young, "young").unwrap();
        // A half-written row in this sink's own queue.
        let half = f
            .outbox
            .dir
            .join(format!("{}.partial", named(long_ago, "half")));
        fs::write(&half, "half").unwrap();
        // And a file that is none of ours.
        let other = dropped.join("notes.txt");
        fs::write(&other, "not a row").unwrap();

        f.outbox.sweep(now);
        assert!(!old.exists(), "too old to send, in a queue nothing sends");
        assert!(!half.exists());
        assert!(young.exists(), "young enough that its place may come back");
        assert!(other.exists(), "not named as a row, so not ours to delete");
        assert!(f.transport.bodies().is_empty(), "and none of it was sent");

        // An empty queue is left while a sink that is running may own it.
        fs::remove_file(&young).unwrap();
        fs::remove_file(&other).unwrap();
        f.outbox.sweep(now);
        assert!(dropped.exists());

        // Untouched for as long as a row is kept, it goes. This one stays.
        f.outbox.sweep(now + MAX_AGE + Duration::from_secs(120));
        assert!(!dropped.exists());
        assert!(f.outbox.dir.exists());
    }

    #[test]
    fn backoff_doubles_up_to_its_cap() {
        let base = Duration::from_secs(2);
        let cap = Duration::from_secs(300);
        assert_eq!(backoff(base, cap, 1), Duration::from_secs(2));
        assert_eq!(backoff(base, cap, 2), Duration::from_secs(4));
        assert_eq!(backoff(base, cap, 5), Duration::from_secs(32));
        assert_eq!(backoff(base, cap, 9), cap);
        assert_eq!(backoff(base, cap, 200), cap);
        assert_eq!(backoff(base, cap, 0), Duration::from_secs(2));
    }
}
