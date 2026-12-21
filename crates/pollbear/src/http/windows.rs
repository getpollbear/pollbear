//! Windows sender: WinHTTP, the system's own HTTP stack. It uses the proxy
//! Windows is configured with and the system's certificate store.

use std::ffi::c_void;
use std::io;
use std::mem::zeroed;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};

use super::transport::{Request, Transport};

/// `INTERNET_SCHEME_HTTPS` from winhttp.h.
const SCHEME_HTTPS: i32 = 2;

pub(crate) struct SystemTransport;

impl Transport for SystemTransport {
    fn post(&self, request: &Request<'_>) -> Result<u16, String> {
        // SAFETY: `post` only passes WinHTTP pointers to buffers that outlive
        // the calls, and closes every handle it opens.
        unsafe { post(request) }
    }
}

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn open(raw: *mut c_void, what: &str) -> Result<Self, String> {
        if raw.is_null() {
            Err(last_error(what))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from WinHTTP and is closed exactly once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

unsafe fn post(request: &Request<'_>) -> Result<u16, String> {
    // SAFETY: see `SystemTransport::post`.
    unsafe {
        // Split the URL into host, port, path and query.
        let url = wide(request.url);
        let mut host = [0u16; 256];
        let mut path = vec![0u16; 2048];
        let mut query = vec![0u16; 2048];
        let mut parts: URL_COMPONENTS = zeroed();
        parts.dwStructSize = size_of::<URL_COMPONENTS>() as u32;
        parts.lpszHostName = host.as_mut_ptr();
        parts.dwHostNameLength = host.len() as u32;
        parts.lpszUrlPath = path.as_mut_ptr();
        parts.dwUrlPathLength = path.len() as u32;
        parts.lpszExtraInfo = query.as_mut_ptr();
        parts.dwExtraInfoLength = query.len() as u32;
        if WinHttpCrackUrl(url.as_ptr(), 0, 0, &mut parts) == 0 {
            return Err(format!("not a valid URL: {}", request.url));
        }
        let mut object: Vec<u16> = path[..parts.dwUrlPathLength as usize].to_vec();
        object.extend_from_slice(&query[..parts.dwExtraInfoLength as usize]);
        object.push(0);
        let secure = parts.nScheme == SCHEME_HTTPS;

        let agent = wide(concat!("PollBear/", env!("CARGO_PKG_VERSION")));
        let session = Handle::open(
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ),
            "open a session",
        )?;
        let connection = Handle::open(
            WinHttpConnect(session.0, host.as_ptr(), parts.nPort, 0),
            "connect",
        )?;
        let verb = wide("POST");
        let exchange = Handle::open(
            WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                object.as_ptr(),
                null(),
                null(),
                null(),
                if secure { WINHTTP_FLAG_SECURE } else { 0 },
            ),
            "open a request",
        )?;

        let timeout = i32::try_from(request.timeout.as_millis()).unwrap_or(i32::MAX);
        WinHttpSetTimeouts(exchange.0, timeout, timeout, timeout, timeout);

        // A redirect is an answer, not somewhere to go next. Left to itself
        // WinHTTP would send the request on to wherever the server pointed,
        // with every header the app added, a key among them. Told never to,
        // it hands back the redirect's own status. If it cannot be told,
        // nothing is sent.
        let never: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            exchange.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&raw const never).cast::<c_void>(),
            size_of::<u32>() as u32,
        ) == 0
        {
            return Err(last_error("turn redirects off"));
        }

        let headers: String = request
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        let headers = wide(&headers);
        let length = request.body.len() as u32;
        // A header length of -1 means "null-terminated".
        if WinHttpSendRequest(
            exchange.0,
            headers.as_ptr(),
            u32::MAX,
            request.body.as_ptr().cast::<c_void>(),
            length,
            length,
            0,
        ) == 0
        {
            return Err(last_error("send"));
        }
        if WinHttpReceiveResponse(exchange.0, null_mut()) == 0 {
            return Err(last_error("receive"));
        }

        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            exchange.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast::<c_void>(),
            &mut size,
            null_mut(),
        ) == 0
        {
            return Err(last_error("read the status"));
        }
        u16::try_from(status).map_err(|_| "the server sent an impossible status".to_owned())
    }
}

fn last_error(what: &str) -> String {
    format!("could not {what}: {}", io::Error::last_os_error())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
