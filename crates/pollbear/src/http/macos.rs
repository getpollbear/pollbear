//! macOS sender: `NSURLSession`, the system's own URL loader. It honours the
//! proxy settings and certificates configured on the machine.

use std::ptr::null_mut;
use std::sync::mpsc;
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, define_class, msg_send};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURL, NSURLRequest,
    NSURLResponse, NSURLSession, NSURLSessionConfiguration, NSURLSessionDelegate, NSURLSessionTask,
    NSURLSessionTaskDelegate,
};

use super::transport::{Request, Transport};

pub(crate) struct SystemTransport;

define_class!(
    // SAFETY:
    // - NSObject asks nothing of its subclasses.
    // - NoRedirects does not implement Drop.
    #[unsafe(super(NSObject))]
    struct NoRedirects;

    unsafe impl NSObjectProtocol for NoRedirects {}

    unsafe impl NSURLSessionDelegate for NoRedirects {}

    unsafe impl NSURLSessionTaskDelegate for NoRedirects {
        /// The server answered with a redirect, and the loader asks what to
        /// send next. Nothing: left to itself it would send the request on
        /// to wherever the server pointed, with every header the app added,
        /// a key among them. Answering with no request makes the redirect
        /// itself the response, and its status is what `post` returns.
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn will_redirect(
            &self,
            _session: &NSURLSession,
            _task: &NSURLSessionTask,
            _response: &NSHTTPURLResponse,
            _request: &NSURLRequest,
            completion_handler: &DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            completion_handler.call((null_mut(),));
        }
    }
);

impl NoRedirects {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: NSObject's `init`, which is all there is to set up.
        unsafe { msg_send![super(this), init] }
    }
}

impl Transport for SystemTransport {
    fn post(&self, request: &Request<'_>) -> Result<u16, String> {
        // This runs on a plain background thread, which has no autorelease
        // pool of its own.
        autoreleasepool(|_| post(request))
    }
}

fn post(request: &Request<'_>) -> Result<u16, String> {
    let url = NSURL::URLWithString(&NSString::from_str(request.url))
        .ok_or_else(|| format!("not a valid URL: {}", request.url))?;
    let message = NSMutableURLRequest::requestWithURL(&url);
    message.setHTTPMethod(&NSString::from_str("POST"));
    for (name, value) in request.headers {
        message.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(value)),
            &NSString::from_str(name),
        );
    }
    message.setHTTPBody(Some(&NSData::with_bytes(request.body)));
    message.setTimeoutInterval(request.timeout.as_secs_f64());

    // Ephemeral: no cookies, cache or credentials are written to disk.
    let configuration = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    let no_redirects = NoRedirects::new();
    // SAFETY: with no queue named, the session makes one of its own to call
    // the delegate on, and the delegate holds nothing a thread could trip
    // over. The session keeps the delegate until it is invalidated below.
    let session = unsafe {
        NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
            &configuration,
            Some(ProtocolObject::from_ref(&*no_redirects)),
            None,
        )
    };

    let (tx, rx) = mpsc::channel::<Result<u16, String>>();
    let done = RcBlock::new(
        move |_data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
            // SAFETY: the system passes valid objects or null, and they stay
            // alive for the duration of this call.
            let result = unsafe { outcome(response, error) };
            let _ = tx.send(result);
        },
    );
    // SAFETY: the completion handler only touches thread-safe state (the
    // channel) and the system calls it at most once, on its own queue.
    let task = unsafe { session.dataTaskWithRequest_completionHandler(&message, &done) };
    task.resume();

    // The loader enforces the request's own timeout; the margin is only a
    // backstop so this thread can never wait forever.
    let result = rx
        .recv_timeout(request.timeout + Duration::from_secs(10))
        .unwrap_or_else(|_| Err("the request did not finish in time".to_owned()));
    session.finishTasksAndInvalidate();
    result
}

/// Turn the completion handler's arguments into a status or an error.
///
/// # Safety
/// Each pointer must be null or point at a live object.
unsafe fn outcome(response: *mut NSURLResponse, error: *mut NSError) -> Result<u16, String> {
    // SAFETY: per this function's contract.
    if let Some(response) = unsafe { Retained::retain(response) }
        && let Ok(http) = response.downcast::<NSHTTPURLResponse>()
    {
        return u16::try_from(http.statusCode())
            .map_err(|_| "the server sent an impossible status".to_owned());
    }
    // SAFETY: per this function's contract.
    match unsafe { error.as_ref() } {
        Some(error) => Err(format!(
            "{} (code {})",
            error.localizedDescription(),
            error.code()
        )),
        None => Err("no response".to_owned()),
    }
}
