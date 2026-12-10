//! Sending answers out of the app, to a webhook or to a table in your own
//! Supabase project.
//!
//! ```no_run
//! # fn demo(bear: &pollbear::PollBear) -> Result<(), pollbear::http::StartError> {
//! use pollbear::http::{self, App};
//!
//! let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
//! bear.add_sink(http::supabase("https://abcdefgh.supabase.co", "sb_publishable_...").start(app)?);
//! # Ok(())
//! # }
//! ```
//!
//! Every answer and dismissal is written to a small queue on disk first and
//! sent from a background thread, so nothing here ever blocks the UI. An
//! answer given offline, or just before the app quits, is sent the next time
//! there is a connection. Sending uses the operating system's own networking
//! (`NSURLSession`, WinHTTP), so the machine's proxy settings and
//! certificates apply.
//!
//! Each row carries a random id chosen in the app, so an answer that is sent
//! twice is stored once. The only thing identifying the sender is a random
//! install id, made the first time the app runs and tied to nothing else.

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

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};
use std::{fmt, fs, io, thread};

pub use outbox::DeliveryError;
use outbox::{Endpoint, ErrorCallback, Outbox, Pass, backoff};
use transport::Transport;

use crate::survey::{Event, Sink};

/// The Supabase table answers go to unless [`Builder::table`] says otherwise.
pub const DEFAULT_TABLE: &str = "pollbear_responses";

/// Which app the answers come from.
#[derive(Clone, Debug)]
pub struct App {
    id: String,
    version: String,
}

impl App {
    /// `id` names the app (a reverse-DNS id works well) and decides where the
    /// queue lives on disk. `version` is stored with every answer.
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
        }
    }
}

/// Send every answer as a JSON `POST` to `url`.
pub fn webhook(url: impl Into<String>) -> Builder {
    Builder::new(Target::Webhook { url: url.into() })
}

/// Send every answer to a table in a Supabase project.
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
    storage_dir: Option<PathBuf>,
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
            storage_dir: None,
            on_error: None,
            timeout: Duration::from_secs(20),
            retry_base: Duration::from_secs(2),
            retry_cap: Duration::from_secs(300),
            transport: None,
        }
    }

    /// Add a header to every request, such as a shared secret for a webhook.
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

    /// Keep the queue in `dir` instead of the app's own data folder.
    pub fn storage_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.storage_dir = Some(dir.into());
        self
    }

    /// Call `f` when an answer is refused, the server cannot be reached, or
    /// the queue cannot be written. It runs on PollBear's sending thread.
    pub fn on_error(mut self, f: impl FnMut(&DeliveryError) + Send + 'static) -> Self {
        self.on_error = Some(Box::new(f));
        self
    }

    /// Open the queue and start the sending thread. Anything left unsent by
    /// an earlier run goes out first.
    pub fn start(self, app: App) -> Result<HttpSink, StartError> {
        let endpoint = self.endpoint()?;
        let dir = match self.storage_dir {
            Some(dir) => dir,
            None => default_storage_dir(&app.id).ok_or(StartError::NoStorageDir)?,
        };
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
                app_id: app.id,
                app_version: app.version,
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
        headers.extend(self.headers.iter().cloned());
        Ok(Endpoint {
            url,
            headers,
            timeout: self.timeout,
        })
    }
}

/// Why [`Builder::start`] failed.
#[derive(Debug)]
pub enum StartError {
    /// No data folder could be worked out for this app. Pass one with
    /// [`Builder::storage_dir`].
    NoStorageDir,
    /// The queue folder could not be created, or the sending thread could
    /// not be started.
    Storage(io::Error),
    /// The table name has characters other than letters, digits and `_`.
    InvalidTable(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::NoStorageDir => write!(f, "no data folder found for the answer queue"),
            StartError::Storage(e) => write!(f, "could not set up the answer queue: {e}"),
            StartError::InvalidTable(table) => write!(f, "not a usable table name: {table:?}"),
        }
    }
}

impl std::error::Error for StartError {}

/// A [`Sink`] that sends every answer and dismissal to an HTTP endpoint.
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
        let id = record::uuid_v4();
        let body = record::to_json(event, &self.context, &id, SystemTime::now());
        let _ = self.queue.send(Queued { id, body });
    }
}

/// The sending thread: store what arrives, send what is stored, and back off
/// while the server cannot be reached. It ends when the sink is dropped;
/// whatever is still queued stays on disk for the next run.
fn run(mut outbox: Outbox, incoming: Receiver<Queued>, retry_base: Duration, retry_cap: Duration) {
    outbox.trim(SystemTime::now());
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

/// `<the user's app data folder>/<app id>/pollbear`.
fn default_storage_dir(app_id: &str) -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library").join("Application Support")
    } else if cfg!(windows) {
        var("LOCALAPPDATA").or_else(|| var("APPDATA"))?
    } else {
        var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local").join("share")))?
    };
    Some(base.join(safe_name(app_id)).join("pollbear"))
}

/// `name` with anything that is awkward in a folder name replaced.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "app".to_owned()
    } else {
        trimmed.to_owned()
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
    let id = record::uuid_v4();
    fs::write(&path, &id)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    //! These go through the real system sender (`NSURLSession`, WinHTTP)
    //! against a small HTTP server on the loopback address.

    use super::outbox::testing::Scratch;
    use super::*;
    use crate::survey::{Answer, AnswerValue};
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
    /// fixed status.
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
            let port = listener.local_addr().unwrap().port();
            listener.set_nonblocking(true).unwrap();
            let received = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (log, stopping) = (received.clone(), stop.clone());
            thread::spawn(move || {
                while !stopping.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if let Some(request) = handle(stream, status) {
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
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn handle(mut stream: TcpStream, status: u16) -> Option<Captured> {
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
        let reply =
            format!("HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        stream.write_all(reply.as_bytes()).ok()?;
        Some(Captured {
            request_line,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    fn app() -> App {
        App::new("com.example.editor", "1.2.0")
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
    fn quick(builder: Builder, scratch: &Scratch) -> Builder {
        let mut builder = builder.storage_dir(&scratch.0);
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

    /// Wait for the queue folder to empty, so a later sink on the same
    /// folder does not find an answer that is already on its way.
    fn wait_until_drained(scratch: &Scratch) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while fs::read_dir(scratch.0.join("outbox")).unwrap().count() > 0
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_webhook_receives_the_answer_as_json() {
        let server = Server::start(200);
        let scratch = Scratch::new("webhook");
        let mut sink = quick(
            webhook(server.url("/hooks/pollbear?source=app")).header("X-Secret", "s3cret"),
            &scratch,
        )
        .start(app())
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
        let mut sink = quick(supabase(server.url("/"), "sb_publishable_test"), &scratch)
            .start(app())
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
        let mut sink = quick(
            webhook(format!("http://127.0.0.1:{port}/answers")),
            &scratch,
        )
        .on_error(move |e| log.lock().unwrap().push(e.clone()))
        .start(app())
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
        let queued = fs::read_dir(scratch.0.join("outbox")).unwrap().count();
        assert_eq!(queued, 1, "the answer should be waiting on disk");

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
        assert_eq!(fs::read_dir(scratch.0.join("outbox")).unwrap().count(), 0);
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
        let mut first = quick(webhook(url.clone()), &scratch)
            .on_error(move |_| flag.store(true, Ordering::SeqCst))
            .start(app())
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
        let _second = quick(webhook(url), &scratch).start(app()).unwrap();
        let received = server.wait_for(1);
        assert_eq!(
            received.len(),
            1,
            "the answer from the first run should arrive"
        );
        assert_eq!(field(&received[0].body, "choice_label"), Some("Fine"));
    }

    #[test]
    fn the_install_id_is_made_once_and_reused() {
        let server = Server::start(201);
        let scratch = Scratch::new("install");
        for run in 1..=2 {
            let mut sink = quick(webhook(server.url("/")), &scratch)
                .start(app())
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
        let result = quick(supabase("https://x.supabase.co", "k"), &scratch)
            .table("responses?select=*")
            .start(app());
        assert!(matches!(result, Err(StartError::InvalidTable(_))));
    }

    #[test]
    fn folder_names_are_made_safe() {
        assert_eq!(safe_name("com.example.editor"), "com.example.editor");
        assert_eq!(safe_name("My App/2"), "My_App_2");
        assert_eq!(safe_name(".."), "app");
        assert_eq!(safe_name(""), "app");
    }
}
