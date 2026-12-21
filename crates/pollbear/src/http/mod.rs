//! Sending answers out of the app, to a webhook or to a table in your own
//! Supabase project.
//!
//! ```no_run
//! # fn demo(bear: &pollbear::PollBear) -> Result<(), pollbear::http::StartError> {
//! use pollbear::{App, http};
//!
//! let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
//! bear.add_sink(http::supabase("https://abcdefgh.supabase.co", "sb_publishable_...").start(&app)?);
//! # Ok(())
//! # }
//! ```
//!
//! One row is sent each time a card is shown, answered or dismissed, so the
//! rows also say how often a card is ignored. Every row is written to a
//! small queue on disk first and sent from a background thread, so nothing
//! here ever blocks the UI. An answer given offline, or just before the app
//! quits, is sent the next time there is a connection. Sending uses the
//! operating system's own networking (`NSURLSession`, WinHTTP), so the
//! machine's proxy settings and certificates apply.
//!
//! Rows go out over `https` only, and only to the address you gave. Plain
//! `http` is taken for this machine alone, which is how a server is tried
//! out before it has a certificate. A redirect is not followed: that would
//! hand the row, and any key sent with it, to wherever the server pointed.
//! The row is refused instead (see [`DeliveryError::Rejected`]).
//!
//! Each row carries a random id chosen in the app, so a row that is sent
//! twice is stored once. The only thing identifying the sender is a random
//! install id, made the first time the app runs and tied to nothing else.
//!
//! An app can send to more than one place: add a sink for each. Every place
//! has a queue of its own, so each gets every row once whatever happens at
//! the others. Rows for a place that is down wait for that place alone.

mod outbox;
mod record;
mod transport;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;

#[cfg(windows)]
#[path = "windows.rs"]
mod system;

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::transport::{Request, Transport};

    pub(crate) struct SystemTransport;

    impl Transport for SystemTransport {
        fn post(&self, _request: &Request<'_>) -> Result<u16, String> {
            Err("PollBear cannot send from this platform yet".to_owned())
        }
    }
}

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};
use std::{fmt, fs, io, thread};

pub use outbox::DeliveryError;
use outbox::{Endpoint, ErrorCallback, Outbox, Pass, backoff, queue_name};
use transport::Transport;

use crate::App;
use crate::random::uuid_v4;
use crate::survey::{Event, Sink};

/// The Supabase table answers go to unless [`Builder::table`] says otherwise.
pub const DEFAULT_TABLE: &str = "pollbear_responses";

/// Send a row as a JSON `POST` to `url` each time a card is shown, answered
/// or dismissed.
///
/// `url` has to start with `https://`, or [`Builder::start`] refuses it:
/// see [`StartError::NotHttps`].
pub fn webhook(url: impl Into<String>) -> Builder {
    Builder::new(Target::Webhook { url: url.into() })
}

/// Send a row to a table in a Supabase project each time a card is shown,
/// answered or dismissed.
///
/// `project_url` is the project's URL (`https://<ref>.supabase.co`) and
/// `publishable_key` its publishable key. The table has to exist first: run
/// `supabase/setup.sql` from the PollBear repository in the project's SQL
/// editor. That file makes the table insert-only for this key, which is what
/// makes it safe to ship the key inside an app.
pub fn supabase(project_url: impl Into<String>, publishable_key: impl Into<String>) -> Builder {
    Builder::new(Target::Supabase {
        project_url: project_url.into(),
        key: publishable_key.into(),
        table: DEFAULT_TABLE.to_owned(),
    })
}

enum Target {
    Webhook {
        url: String,
    },
    Supabase {
        project_url: String,
        key: String,
        table: String,
    },
}

/// Options for a sink made by [`webhook`] or [`supabase`]. Finish with
/// [`Builder::start`].
pub struct Builder {
    target: Target,
    headers: Vec<(String, String)>,
    on_error: Option<ErrorCallback>,
    timeout: Duration,
    retry_base: Duration,
    retry_cap: Duration,
    transport: Option<Box<dyn Transport>>,
}

impl Builder {
    fn new(target: Target) -> Self {
        Self {
            target,
            headers: Vec::new(),
            on_error: None,
            timeout: Duration::from_secs(20),
            retry_base: Duration::from_secs(2),
            retry_cap: Duration::from_secs(300),
            transport: None,
        }
    }

    /// Add a header to every request, such as a shared secret for a webhook.
    ///
    /// The header becomes part of where this sink sends (see
    /// [`Builder::start`]), so give it a value that stays the same from one
    /// run to the next. Rows waiting under one value are not sent under
    /// another.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Use a different Supabase table. Letters, digits and underscores only.
    /// Ignored for a webhook.
    pub fn table(mut self, table: impl Into<String>) -> Self {
        if let Target::Supabase { table: current, .. } = &mut self.target {
            *current = table.into();
        }
        self
    }

    /// Call `f` when an answer is refused, the server cannot be reached, or
    /// the queue cannot be written. It runs on PollBear's sending thread.
    pub fn on_error(mut self, f: impl FnMut(&DeliveryError) + Send + 'static) -> Self {
        self.on_error = Some(Box::new(f));
        self
    }

    /// Open the queue and start the sending thread. Anything left unsent by
    /// an earlier run goes out first. The queue lives in the app's folder
    /// (see [`App::storage_dir`]), and belongs to the place this sink sends
    /// to: its address, and any header added with [`Builder::header`].
    /// Change either and rows still waiting for the old place are not sent
    /// to the new one.
    pub fn start(self, app: &App) -> Result<HttpSink, StartError> {
        let endpoint = self.endpoint()?;
        let dir = app.dir().ok_or(StartError::NoStorageDir)?;
        fs::create_dir_all(&dir).map_err(StartError::Storage)?;
        let install_id = install_id(&dir).map_err(StartError::Storage)?;

        let on_error = self.on_error.unwrap_or_else(|| {
            Box::new(|error| {
                if cfg!(debug_assertions) {
                    eprintln!("pollbear: {error}");
                }
            })
        });
        let transport = self
            .transport
            .unwrap_or_else(|| Box::new(system::SystemTransport));
        let outbox =
            Outbox::open(&dir, endpoint, transport, on_error).map_err(StartError::Storage)?;

        let (queue, incoming) = mpsc::channel();
        let (retry_base, retry_cap) = (self.retry_base, self.retry_cap);
        thread::Builder::new()
            .name("pollbear-send".to_owned())
            .spawn(move || run(outbox, incoming, retry_base, retry_cap))
            .map_err(StartError::Storage)?;

        Ok(HttpSink {
            context: record::Context {
                app_id: app.id().to_owned(),
                app_version: app.version().to_owned(),
                install_id,
            },
            queue,
        })
    }

    fn endpoint(&self) -> Result<Endpoint, StartError> {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        let url = match &self.target {
            Target::Webhook { url } => url.clone(),
            Target::Supabase {
                project_url,
                key,
                table,
            } => {
                let valid = !table.is_empty()
                    && table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !valid {
                    return Err(StartError::InvalidTable(table.clone()));
                }
                // The publishable key goes on `apikey` only. Supabase rejects
                // it on `Authorization`, which is reserved for user tokens.
                headers.push(("apikey".to_owned(), key.clone()));
                // Without this the API tries to read the new row back, which
                // an insert-only key is not allowed to do.
                headers.push(("Prefer".to_owned(), "return=minimal".to_owned()));
                format!("{}/rest/v1/{table}", project_url.trim_end_matches('/'))
            }
        };
        if !is_https_or_local(&url) {
            return Err(StartError::NotHttps);
        }
        // Named before our own headers go in, so the queue is not lost if a
        // later version sends different ones. The Supabase key is one of
        // ours: a new key for the same table keeps the queue.
        let queue = queue_name(&url, &self.headers);
        headers.extend(self.headers.iter().cloned());
        Ok(Endpoint {
            url,
            headers,
            timeout: self.timeout,
            queue,
        })
    }
}

/// Why [`Builder::start`] failed.
///
/// More reasons may be added, so a `match` on this needs a `_` arm.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// No data folder could be worked out for this app. Pass one with
    /// [`App::storage_dir`].
    NoStorageDir,
    /// The queue folder could not be created, or the sending thread could
    /// not be started.
    Storage(io::Error),
    /// The table name has characters other than letters, digits and `_`.
    InvalidTable(String),
    /// The address does not start with `https://`. Over plain `http` the
    /// answers, and any key sent with them, can be read on the way. It is
    /// taken for this machine alone (`localhost`, `127.0.0.1` or `[::1]`),
    /// which is how a server is tried out before it has a certificate.
    NotHttps,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::NoStorageDir => write!(f, "no data folder found for the answer queue"),
            StartError::Storage(e) => write!(f, "could not set up the answer queue: {e}"),
            StartError::InvalidTable(table) => write!(f, "not a usable table name: {table:?}"),
            StartError::NotHttps => write!(
                f,
                "answers are only sent to an https address (or over http to localhost)"
            ),
        }
    }
}

impl std::error::Error for StartError {}

/// Whether rows may be sent to `url`: over `https`, or over plain `http` to
/// this machine.
///
/// This reads no more of an address than it needs, and not as carefully as
/// the system will when it sends. So it takes an `http` address for this
/// machine only when what stands between `http://` and the first `/`, or
/// the end, is exactly one of this machine's names, with a port or without.
/// Anything cleverer there (a user name before an `@`, a backslash, a `?`,
/// a longer name that starts the same) is refused, whatever the system
/// would have made of it.
fn is_https_or_local(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("https") {
        return true;
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

/// A [`Sink`] that sends what happens to each card to an HTTP endpoint.
/// Made by [`webhook`] or [`supabase`]; hand it to
/// [`PollBear::add_sink`](crate::PollBear::add_sink).
pub struct HttpSink {
    context: record::Context,
    queue: Sender<Queued>,
}

struct Queued {
    id: String,
    body: String,
}

impl Sink for HttpSink {
    fn event(&mut self, event: &Event) {
        // Only build the row here; the disk and the network belong to the
        // sending thread.
        let id = uuid_v4();
        let body = record::to_json(event, &self.context, &id, SystemTime::now());
        let _ = self.queue.send(Queued { id, body });
    }
}

/// The sending thread: store what arrives, send what is stored, and back off
/// while the server cannot be reached. It ends when the sink is dropped;
/// whatever is still queued stays on disk for the next run.
fn run(mut outbox: Outbox, incoming: Receiver<Queued>, retry_base: Duration, retry_cap: Duration) {
    let started = SystemTime::now();
    outbox.sweep(started);
    outbox.trim(started);
    let mut failures = 0u32;
    let mut not_before = Instant::now();
    loop {
        let now = Instant::now();
        let wait = if now >= not_before {
            match outbox.send_pending() {
                Pass::Empty => {
                    failures = 0;
                    None
                }
                Pass::More => {
                    failures = 0;
                    continue;
                }
                Pass::Blocked => {
                    failures += 1;
                    let delay = backoff(retry_base, retry_cap, failures);
                    not_before = now + delay;
                    Some(delay)
                }
            }
        } else {
            Some(not_before - now)
        };

        let received = match wait {
            // Nothing queued: sleep until an answer arrives.
            None => incoming.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(delay) => incoming.recv_timeout(delay),
        };
        match received {
            Ok(first) => {
                outbox.store(&first.id, &first.body, SystemTime::now());
                while let Ok(next) = incoming.try_recv() {
                    outbox.store(&next.id, &next.body, SystemTime::now());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The random id of this install: read it, or make and save it on first run.
fn install_id(dir: &Path) -> io::Result<String> {
    let path = dir.join("install-id");
    if let Ok(existing) = fs::read_to_string(&path) {
        let existing = existing.trim();
        let plausible =
            existing.len() == 36 && existing.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        if plausible {
            return Ok(existing.to_owned());
        }
    }
    let id = uuid_v4();
    fs::write(&path, &id)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    //! These go through the real system sender (`NSURLSession`, WinHTTP)
    //! against a small HTTP server on the loopback address.

    use super::*;
    use crate::survey::{Answer, AnswerValue};
    use crate::testing::Scratch;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    struct Captured {
        request_line: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl Captured {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    /// A tiny HTTP server that records each request and answers with a
    /// fixed status, and with a `Location` if it was started to redirect.
    struct Server {
        port: u16,
        received: Arc<Mutex<Vec<Captured>>>,
        stop: Arc<AtomicBool>,
    }

    impl Server {
        fn start(status: u16) -> Self {
            Self::on(TcpListener::bind("127.0.0.1:0").unwrap(), status)
        }

        fn on(listener: TcpListener, status: u16) -> Self {
            Self::serve(listener, status, None)
        }

        /// A server that answers every request by pointing at `to`.
        fn redirecting(status: u16, to: String) -> Self {
            Self::serve(TcpListener::bind("127.0.0.1:0").unwrap(), status, Some(to))
        }

        fn serve(listener: TcpListener, status: u16, location: Option<String>) -> Self {
            let port = listener.local_addr().unwrap().port();
            listener.set_nonblocking(true).unwrap();
            let received = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (log, stopping) = (received.clone(), stop.clone());
            thread::spawn(move || {
                while !stopping.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if let Some(request) = handle(stream, status, location.as_deref()) {
                                log.lock().unwrap().push(request);
                            }
                        }
                        Err(_) => thread::sleep(Duration::from_millis(5)),
                    }
                }
            });
            Self {
                port,
                received,
                stop,
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        /// Wait until `count` requests have arrived, or give up.
        fn wait_for(&self, count: usize) -> Vec<Captured> {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let received = self.received.lock().unwrap().clone();
                if received.len() >= count || Instant::now() > deadline {
                    return received;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }

        /// How many requests have arrived by now.
        fn so_far(&self) -> usize {
            self.received.lock().unwrap().len()
        }

        /// The ids of the rows that have arrived, each named once however
        /// many times it came.
        fn row_ids(&self) -> Vec<String> {
            let mut ids: Vec<String> = self
                .received
                .lock()
                .unwrap()
                .iter()
                .filter_map(|request| field(&request.body, "id").map(str::to_owned))
                .collect();
            ids.sort();
            ids.dedup();
            ids
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn handle(mut stream: TcpStream, status: u16, location: Option<&str>) -> Option<Captured> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            data.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let request_line = lines.next()?.to_owned();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
            .collect();
        let length: usize = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.parse().ok())
            .unwrap_or(0);
        let mut body = data[head_end + 4..].to_vec();
        while body.len() < length {
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        let location = location
            .map(|to| format!("Location: {to}\r\n"))
            .unwrap_or_default();
        let reply = format!(
            "HTTP/1.1 {status} Test\r\n{location}Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(reply.as_bytes()).ok()?;
        Some(Captured {
            request_line,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    /// An app whose files go in the scratch folder.
    fn app(scratch: &Scratch) -> App {
        App::new("com.example.editor", "1.2.0").storage_dir(&scratch.0)
    }

    fn answer(survey: &str, index: usize, label: &str) -> Event {
        Event::Answered(Answer {
            survey_id: survey.to_owned(),
            question_id: "q1".to_owned(),
            value: AnswerValue::Choice {
                index,
                label: label.to_owned(),
            },
            answered_at: SystemTime::now(),
        })
    }

    /// A builder with short timings, so tests do not wait on real backoff.
    fn quick(mut builder: Builder) -> Builder {
        builder.timeout = Duration::from_secs(5);
        builder.retry_base = Duration::from_millis(100);
        builder.retry_cap = Duration::from_millis(400);
        builder
    }

    /// The raw value of a top-level field in one of our own flat rows.
    fn field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
        let start = json.find(&format!("\"{key}\":"))? + key.len() + 3;
        let rest = &json[start..];
        match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next(),
            None => Some(&rest[..rest.find([',', '}']).unwrap_or(rest.len())]),
        }
    }

    /// How many rows are waiting on disk, in all of the app's queues.
    fn queued(scratch: &Scratch) -> usize {
        let Ok(queues) = fs::read_dir(scratch.0.join("outbox")) else {
            return 0;
        };
        queues
            .filter_map(Result::ok)
            .filter_map(|queue| fs::read_dir(queue.path()).ok())
            .map(Iterator::count)
            .sum()
    }

    /// Wait for the queues to empty, so a later sink for the same place
    /// does not find an answer that is already on its way.
    fn wait_until_drained(scratch: &Scratch) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while queued(scratch) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Long enough for a row sent where it should not go to have arrived.
    fn settle() {
        thread::sleep(Duration::from_millis(300));
    }

    #[test]
    fn a_webhook_receives_the_answer_as_json() {
        let server = Server::start(200);
        let scratch = Scratch::new("webhook");
        let mut sink =
            quick(webhook(server.url("/hooks/pollbear?source=app")).header("X-Secret", "s3cret"))
                .start(&app(&scratch))
                .unwrap();

        sink.event(&answer("export-quality", 2, "Good"));

        let received = server.wait_for(1);
        assert_eq!(received.len(), 1, "the server should get one request");
        let request = &received[0];
        assert_eq!(
            request.request_line,
            "POST /hooks/pollbear?source=app HTTP/1.1"
        );
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.header("x-secret"), Some("s3cret"));
        assert_eq!(field(&request.body, "survey_id"), Some("export-quality"));
        assert_eq!(field(&request.body, "outcome"), Some("answered"));
        assert_eq!(field(&request.body, "choice_index"), Some("2"));
        assert_eq!(field(&request.body, "choice_label"), Some("Good"));
        assert_eq!(field(&request.body, "app_id"), Some("com.example.editor"));
        assert_eq!(field(&request.body, "app_version"), Some("1.2.0"));
        assert_eq!(field(&request.body, "id").map(str::len), Some(36));
    }

    #[test]
    fn supabase_requests_carry_the_key_and_ask_for_no_reply() {
        let server = Server::start(201);
        let scratch = Scratch::new("supabase");
        let mut sink = quick(supabase(server.url("/"), "sb_publishable_test"))
            .start(&app(&scratch))
            .unwrap();

        sink.event(&Event::Dismissed {
            survey_id: "export-quality".to_owned(),
        });

        let received = server.wait_for(1);
        assert_eq!(received.len(), 1, "the server should get one request");
        let request = &received[0];
        assert_eq!(
            request.request_line,
            "POST /rest/v1/pollbear_responses HTTP/1.1"
        );
        assert_eq!(request.header("apikey"), Some("sb_publishable_test"));
        assert_eq!(request.header("prefer"), Some("return=minimal"));
        // Supabase rejects a publishable key sent as a bearer token.
        assert_eq!(request.header("authorization"), None);
        assert_eq!(field(&request.body, "outcome"), Some("dismissed"));
        assert_eq!(field(&request.body, "choice_index"), Some("null"));
    }

    #[test]
    fn an_answer_given_offline_arrives_once_the_server_is_back() {
        // Reserve a port, then close it: connections are refused, as they
        // would be with no network.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let scratch = Scratch::new("offline");
        let errors = Arc::new(Mutex::new(Vec::new()));
        let log = errors.clone();
        let mut sink = quick(webhook(format!("http://127.0.0.1:{port}/answers")))
            .on_error(move |e| log.lock().unwrap().push(e.clone()))
            .start(&app(&scratch))
            .unwrap();

        sink.event(&answer("export-quality", 0, "Bad"));

        // Give it time to fail at least once, and check the answer is kept.
        let deadline = Instant::now() + Duration::from_secs(10);
        while errors.lock().unwrap().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            matches!(
                errors.lock().unwrap().first(),
                Some(DeliveryError::Unreachable { .. })
            ),
            "expected an unreachable error first, got {:?}",
            errors.lock().unwrap()
        );
        assert_eq!(queued(&scratch), 1, "the answer should be waiting on disk");

        // The network comes back.
        let server = Server::on(
            TcpListener::bind(("127.0.0.1", port)).expect("reuse the reserved port"),
            201,
        );
        let received = server.wait_for(1);
        assert_eq!(received.len(), 1, "the queued answer should arrive");
        assert_eq!(field(&received[0].body, "choice_label"), Some("Bad"));

        // And once it has arrived it is gone from the queue.
        wait_until_drained(&scratch);
        assert_eq!(queued(&scratch), 0);
    }

    #[test]
    fn answers_left_by_an_earlier_run_go_out_at_startup() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/answers");
        let scratch = Scratch::new("restart");

        // First run: offline. The answer is queued, then the app "quits".
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        let mut first = quick(webhook(url.clone()))
            .on_error(move |_| flag.store(true, Ordering::SeqCst))
            .start(&app(&scratch))
            .unwrap();
        first.event(&answer("export-quality", 1, "Fine"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !failed.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        drop(first);

        // Second run: online. Nothing new is answered.
        let server = Server::on(
            TcpListener::bind(("127.0.0.1", port)).expect("reuse the reserved port"),
            201,
        );
        let _second = quick(webhook(url)).start(&app(&scratch)).unwrap();
        let received = server.wait_for(1);
        assert_eq!(
            received.len(),
            1,
            "the answer from the first run should arrive"
        );
        assert_eq!(field(&received[0].body, "choice_label"), Some("Fine"));
    }

    #[test]
    fn a_redirect_is_not_followed() {
        // 302 is the common one. 307 and 308 ask for the very same request
        // to be made again at the new address, body and headers included.
        for status in [302, 307, 308] {
            let elsewhere = Server::start(200);
            let redirecting = Server::redirecting(status, elsewhere.url("/elsewhere"));
            let scratch = Scratch::new(&format!("redirect-{status}"));
            let errors = Arc::new(Mutex::new(Vec::new()));
            let log = errors.clone();
            let mut sink = quick(webhook(redirecting.url("/answers")).header("X-Secret", "s3cret"))
                .on_error(move |e| log.lock().unwrap().push(e.clone()))
                .start(&app(&scratch))
                .unwrap();

            sink.event(&answer("export-quality", 2, "Good"));

            assert_eq!(
                redirecting.wait_for(1).len(),
                1,
                "the row should reach the place it was sent to ({status})"
            );
            wait_until_drained(&scratch);
            settle();
            assert_eq!(
                elsewhere.so_far(),
                0,
                "nothing, and no key, should go where a {status} points"
            );
            assert_eq!(redirecting.so_far(), 1, "and the row is not sent again");
            // The app is told, so a row lost to a moved address is not lost
            // in silence.
            assert_eq!(
                *errors.lock().unwrap(),
                [DeliveryError::Rejected { status }],
                "a {status} is the server refusing the row"
            );
        }
    }

    #[test]
    fn the_install_id_is_made_once_and_reused() {
        let server = Server::start(201);
        let scratch = Scratch::new("install");
        for run in 1..=2 {
            let mut sink = quick(webhook(server.url("/")))
                .start(&app(&scratch))
                .unwrap();
            sink.event(&answer("s", 0, "A"));
            assert_eq!(server.wait_for(run).len(), run);
            wait_until_drained(&scratch);
        }
        let received = server.wait_for(2);
        assert_eq!(received.len(), 2);
        let first = field(&received[0].body, "install_id").unwrap();
        assert_eq!(first.len(), 36);
        assert_eq!(field(&received[1].body, "install_id"), Some(first));
        // Each answer still gets its own row id.
        assert_ne!(
            field(&received[0].body, "id"),
            field(&received[1].body, "id")
        );
    }

    #[test]
    fn a_table_name_that_could_change_the_url_is_refused() {
        let scratch = Scratch::new("table");
        let result = quick(supabase("https://x.supabase.co", "k"))
            .table("responses?select=*")
            .start(&app(&scratch));
        assert!(matches!(result, Err(StartError::InvalidTable(_))));
    }

    #[test]
    fn an_address_that_is_not_https_is_refused() {
        let scratch = Scratch::new("not-https");
        for url in [
            "http://example.com/hooks/pollbear",
            "http://192.168.1.20:8080/answers",
            "ftp://example.com/answers",
            "example.com/answers",
            "//example.com/answers",
            "",
            " https://example.com/answers",
            // Names that only look like this machine.
            "http://localhost.example.com/answers",
            "http://127.0.0.1.example.com/answers",
            "http://127.0.0.1@example.com/answers",
            "http://127.0.0.1:80@example.com/answers",
            "http://localhost\\@example.com/answers",
            "http://localhost:/answers",
            "http://localhost?@example.com/answers",
            "http://localhost#@example.com/answers",
            "http://127.0.0.1?source=app",
            "http://example.com/?next=http://localhost/",
            "http://example.com/#http://localhost/",
        ] {
            let result = quick(webhook(url)).start(&app(&scratch));
            assert!(
                matches!(result, Err(StartError::NotHttps)),
                "{url:?} should be refused"
            );
        }
        let result = quick(supabase("http://abcdefgh.supabase.co", "k")).start(&app(&scratch));
        assert!(matches!(result, Err(StartError::NotHttps)));
        // Refused before anything is made on disk.
        assert!(!scratch.0.join("outbox").exists());
        assert!(!scratch.0.join("install-id").exists());
    }

    #[test]
    fn https_and_this_machine_are_accepted() {
        for url in [
            "https://example.com/hooks/pollbear",
            "HTTPS://example.com",
            "https://abcdefgh.supabase.co/rest/v1/pollbear_responses",
            "http://localhost/answers",
            "http://localhost:3000/answers",
            "http://LOCALHOST:3000",
            "http://127.0.0.1:54321/rest/v1/pollbear_responses",
            "http://127.0.0.1/?source=app",
            "http://[::1]:8080/answers",
            "http://[::1]/",
        ] {
            assert!(is_https_or_local(url), "{url:?} should be accepted");
        }
    }

    // An app may send to more than one place, such as a table of its own
    // and a hosted dashboard. The three tests below are about that.

    #[test]
    fn two_places_each_get_each_answer_once() {
        // More than once, because what went wrong here before depended on
        // which sending thread got to a row first.
        for round in 0..3 {
            let first = Server::start(201);
            let second = Server::start(201);
            let scratch = Scratch::new(&format!("two-places-{round}"));
            let app = app(&scratch);
            let mut to_first = quick(webhook(first.url("/first"))).start(&app).unwrap();
            let mut to_second = quick(webhook(second.url("/second"))).start(&app).unwrap();

            // What PollBear does with one answer: tell every sink.
            let event = answer("export-quality", 2, "Good");
            to_first.event(&event);
            to_second.event(&event);

            first.wait_for(1);
            second.wait_for(1);
            wait_until_drained(&scratch);
            settle();
            assert_eq!(
                (first.so_far(), second.so_far()),
                (1, 1),
                "each place should get the answer once (round {round})"
            );
        }
    }

    #[test]
    fn a_place_that_refuses_rows_takes_none_meant_for_another() {
        let accepting = Server::start(201);
        // What a hosted service answers when the account behind the key is
        // not one it takes rows from. PollBear drops a row answered so.
        let refusing = Server::start(402);
        let scratch = Scratch::new("refusing");
        let app = app(&scratch);
        let mut to_accepting = quick(webhook(accepting.url("/accepting")))
            .start(&app)
            .unwrap();
        let mut to_refusing = quick(webhook(refusing.url("/refusing")))
            .start(&app)
            .unwrap();

        let event = answer("export-quality", 0, "Bad");
        to_accepting.event(&event);
        to_refusing.event(&event);

        accepting.wait_for(1);
        refusing.wait_for(1);
        wait_until_drained(&scratch);
        settle();
        assert_eq!(accepting.so_far(), 1, "the other place still gets its row");
        assert_eq!(
            refusing.so_far(),
            1,
            "and the refused row is not sent again"
        );
        assert_ne!(
            accepting.row_ids(),
            refusing.row_ids(),
            "each place was sent its own row"
        );
    }

    #[test]
    fn rows_waiting_for_a_place_that_is_down_go_nowhere_else() {
        let up = Server::start(201);
        // Reserve a port, then close it: connections are refused.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let down = format!("http://127.0.0.1:{port}/down");
        let scratch = Scratch::new("one-down");

        // First run. One place takes its row; the other cannot be reached.
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        let mut to_up = quick(webhook(up.url("/up"))).start(&app(&scratch)).unwrap();
        let mut to_down = quick(webhook(down.clone()))
            .on_error(move |_| flag.store(true, Ordering::SeqCst))
            .start(&app(&scratch))
            .unwrap();
        let event = answer("export-quality", 1, "Fine");
        to_up.event(&event);
        to_down.event(&event);

        up.wait_for(1);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !failed.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        settle();
        assert_eq!(up.so_far(), 1, "the place that is up gets its own row only");
        assert_eq!(queued(&scratch), 1, "the other row is still waiting");

        // The app quits. When it starts again the second place is back.
        drop(to_up);
        drop(to_down);
        let back = Server::on(
            TcpListener::bind(("127.0.0.1", port)).expect("reuse the reserved port"),
            201,
        );
        let _to_up = quick(webhook(up.url("/up"))).start(&app(&scratch)).unwrap();
        let _to_down = quick(webhook(down)).start(&app(&scratch)).unwrap();

        let received = back.wait_for(1);
        assert!(!received.is_empty(), "the row that waited should arrive");
        assert_eq!(field(&received[0].body, "choice_label"), Some("Fine"));
        wait_until_drained(&scratch);
        settle();
        // By id, because the sink that was shut down may have been sending
        // the row as the new one started, and a row sent twice is one row.
        assert_eq!(back.row_ids().len(), 1, "one row, where it was meant to go");
        assert_eq!(up.row_ids().len(), 1, "and nothing more at the first place");
        assert_ne!(up.row_ids(), back.row_ids());
    }
}
