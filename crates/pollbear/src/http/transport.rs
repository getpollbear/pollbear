//! The one network operation PollBear needs: `POST` a small JSON body and
//! learn the status code. Each platform does it with the operating system's
//! own HTTP stack, so the user's proxy settings and certificates apply and no
//! TLS library is compiled in.

use std::time::Duration;

pub(crate) struct Request<'a> {
    pub url: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    pub timeout: Duration,
}

pub(crate) trait Transport: Send {
    /// Send the request. `Ok` is the HTTP status code; `Err` means no HTTP
    /// answer came back at all (offline, DNS, TLS, timeout).
    ///
    /// A redirect is never followed. Its own status comes back, for
    /// [`verdict`] to refuse.
    fn post(&self, request: &Request<'_>) -> Result<u16, String>;
}

/// What to do with a queued answer after an attempt to send it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The server has it. Forget it.
    Delivered,
    /// The server will never take it. Forget it and say so.
    Rejected,
    /// Not this time. Keep it and try again later.
    Retry,
}

pub(crate) fn verdict(result: &Result<u16, String>) -> Verdict {
    match result {
        Ok(200..=299) => Verdict::Delivered,
        // The row's id is already there: an earlier attempt got through and
        // only its reply was lost.
        Ok(409) => Verdict::Delivered,
        // Timeout, too early, rate limited, or the server's own trouble.
        Ok(408 | 425 | 429 | 500..=599) => Verdict::Retry,
        // Anything else (bad request, not allowed, not found, a redirect)
        // would fail the same way next time.
        Ok(_) => Verdict::Rejected,
        Err(_) => Verdict::Retry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_and_duplicates_are_delivered() {
        for status in [200, 201, 204, 409] {
            assert_eq!(verdict(&Ok(status)), Verdict::Delivered, "{status}");
        }
    }

    #[test]
    fn outages_and_rate_limits_are_retried() {
        for status in [408, 425, 429, 500, 502, 503, 599] {
            assert_eq!(verdict(&Ok(status)), Verdict::Retry, "{status}");
        }
        assert_eq!(verdict(&Err("offline".to_owned())), Verdict::Retry);
    }

    #[test]
    fn requests_the_server_refuses_are_dropped() {
        for status in [301, 400, 401, 403, 404, 422] {
            assert_eq!(verdict(&Ok(status)), Verdict::Rejected, "{status}");
        }
    }
}
