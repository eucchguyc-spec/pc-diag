//! Bounded retries for idempotent metadata GETs. Never emit raw transport
//! errors, URIs, redirect targets, signed CDN parameters or response bodies.
use crate::{Error, Result};
use std::{
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};
use ureq::{Agent, Body, Timeout, http::Response};

const ROUND: Duration = Duration::from_secs(6);
const DNS_PAUSE: Duration = Duration::from_secs(2);
const TRANSIENT_PAUSE: Duration = Duration::from_millis(180);
const MIN_ATTEMPT: Duration = Duration::from_millis(350);

impl Error {
    pub fn network_code(&self) -> Option<&'static str> {
        match self {
            Self::Transport { code, .. } => Some(code),
            Self::Network => Some("TransportError"),
            _ => None,
        }
    }
}

pub(crate) fn classify(error: ureq::Error, target: &'static str, attempt: u8) -> Error {
    use io::ErrorKind;
    let code = match error {
        ureq::Error::Timeout(timeout) => match timeout {
            Timeout::Resolve => "DnsTimeout",
            Timeout::Connect => "ConnectTimeout",
            Timeout::RecvResponse => "ResponseTimeout",
            Timeout::RecvBody => "BodyTimeout",
            Timeout::Global | Timeout::PerCall => "TotalTimeout",
            _ => "TransportError",
        },
        ureq::Error::HostNotFound => "DnsFailure",
        ureq::Error::Io(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(11001..=11004)) => {
            "DnsFailure"
        }
        ureq::Error::Io(e)
            if matches!(
                e.kind(),
                ErrorKind::TimedOut
                    | ErrorKind::WouldBlock
                    | ErrorKind::ConnectionReset
                    | ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
                    | ErrorKind::NotConnected
                    | ErrorKind::Interrupted
            ) =>
        {
            "ConnectionLost"
        }
        ureq::Error::ConnectionFailed => "ConnectionLost",
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::TlsRequired => "TlsFailure",
        _ => "TransportError",
    };
    Error::Transport {
        code,
        target,
        attempt,
    }
}

// BodyReader wraps ureq failures in io::Error. The round deadline also
// applies to payload reads, so preserve the phase when it expires there.
pub(crate) fn body_error(err: io::Error, target: &'static str, attempt: u8) -> Error {
    let err = ureq::Error::from(err);
    let expired = match &err {
        ureq::Error::Timeout(_) => true,
        ureq::Error::Io(source) => matches!(
            source.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ),
        _ => false,
    };
    if expired {
        classify(ureq::Error::Timeout(Timeout::RecvBody), target, attempt)
    } else {
        classify(err, target, attempt)
    }
}

pub(crate) fn active(stop: &dyn Fn() -> bool) -> Result<()> {
    if stop() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
fn wait_for(delay: Duration, stop: &dyn Fn() -> bool) -> Result<()> {
    let start = Instant::now();
    loop {
        active(stop)?;
        let left = delay.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(25)));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    // The automatic app prompt has one shared six-second round.
    StartupMetadata,
    Metadata,
    // Microsoft reference ingestion must stop on the first non-200.
    Upstream,
    // Never replay a partially downloaded archive.
    Archive,
}
struct Budget {
    deadline: Instant,
    hard_stop: Instant,
    dns_retry_available: bool,
    transient_retried: bool,
    purpose: Purpose,
}
impl Budget {
    fn new(purpose: Purpose) -> Self {
        let now = Instant::now();
        let deadline = now
            + if purpose == Purpose::Archive {
                Duration::from_secs(120)
            } else {
                ROUND
            };
        Self {
            deadline,
            hard_stop: now + ROUND + DNS_PAUSE + ROUND,
            dns_retry_available: matches!(purpose, Purpose::Metadata | Purpose::Upstream),
            transient_retried: false,
            purpose,
        }
    }

    fn execute<T>(
        &mut self,
        target: &'static str,
        stop: &dyn Fn() -> bool,
        mut fetch: impl FnMut(Duration, u8, &mut Option<Duration>) -> Result<T>,
        mut wait: impl FnMut(Duration) -> Result<()>,
    ) -> Result<T> {
        let mut attempt = 0;
        loop {
            active(stop)?;
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Transport {
                    code: "TotalTimeout",
                    target,
                    attempt,
                });
            }
            attempt += 1;
            let mut retry_after = None;
            let error = match fetch(remaining, attempt, &mut retry_after) {
                Ok(value) => return Ok(value),
                Err(err) => err,
            };
            active(stop)?;
            if self.purpose == Purpose::Archive {
                return Err(error);
            }
            // A Windows system lookup can outlive the caller. Give it time
            // to populate the OS cache instead of immediately racing it.
            if error.network_code() == Some("DnsTimeout") && self.dns_retry_available {
                self.dns_retry_available = false;
                wait(DNS_PAUSE)?;
                self.deadline = (Instant::now() + ROUND).min(self.hard_stop);
                continue;
            }
            let transient =
                matches!(
                    error.network_code(),
                    Some("ConnectionLost" | "ConnectTimeout" | "ResponseTimeout" | "BodyTimeout")
                ) || (matches!(self.purpose, Purpose::Metadata | Purpose::StartupMetadata)
                    && matches!(error, Error::Http(502..=504)));
            let pause = retry_after.unwrap_or_default().max(TRANSIENT_PAUSE);
            if self.transient_retried
                || !transient
                || pause.saturating_add(MIN_ATTEMPT)
                    > self.deadline.saturating_duration_since(Instant::now())
            {
                return Err(error);
            }
            self.transient_retried = true;
            wait(pause)?;
        }
    }
}

pub(crate) struct Client<'a> {
    agent: Agent,
    budget: Budget,
    stop: &'a dyn Fn() -> bool,
    trace: bool,
}
impl<'a> Client<'a> {
    pub(crate) fn new(stop: &'a dyn Fn() -> bool, purpose: Purpose) -> Self {
        Self {
            agent: Agent::config_builder()
                .https_only(true)
                .max_redirects(0)
                .http_status_as_error(false)
                .proxy(None)
                .timeout_connect(Some(Duration::from_secs(3)))
                .build()
                .into(),
            budget: Budget::new(purpose),
            stop,
            trace: std::env::var_os("PC_DIAG_UPDATE_TRACE").is_some_and(|x| x == "1"),
        }
    }
    pub(crate) fn get<T>(
        &mut self,
        url: &str,
        target: &'static str,
        validator: Option<&str>,
        mut read: impl FnMut(Response<Body>, u8) -> Result<T>,
    ) -> Result<T> {
        let stop = self.stop;
        let archive = self.budget.purpose == Purpose::Archive;
        self.budget.execute(
            target,
            stop,
            |remaining, attempt, retry_after| {
                let mut request = self
                    .agent
                    .get(url)
                    .header("User-Agent", concat!("pc-diag/", env!("CARGO_PKG_VERSION")));
                if let Some(tag) = validator {
                    request = request.header("If-None-Match", tag)
                }
                let mut cfg = request.config().timeout_global(Some(remaining));
                if !archive && remaining >= MIN_ATTEMPT {
                    // The library reports Global when that timer expires first.
                    // Keep a dedicated DNS timer just inside the round deadline.
                    cfg = cfg
                        .timeout_resolve(Some(remaining - Duration::from_millis(100)))
                        .timeout_recv_response(Some(Duration::from_secs(3)));
                }
                let started = Instant::now();
                let response = cfg.build().call().map_err(|e| classify(e, target, attempt));
                if self.trace {
                    let status = match &response {
                        Ok(resp) => resp.status().as_u16().to_string(),
                        Err(e) => e.network_code().unwrap_or("TransportError").into(),
                    };
                    // Never send URLs, header values, tokenized redirects,
                    // file names, IPs or raw OS messages to diagnostics.
                    let _ = writeln!(
                        io::stderr().lock(),
                        "update-https target={target} attempt={attempt} status={status} \
                         headers_ms={} budget_ms={}",
                        started.elapsed().as_millis(),
                        remaining.as_millis()
                    );
                }
                let response = response?;
                active(stop)?;
                if let Some(value) = response.headers().get("retry-after") {
                    // Never retry earlier than requested. Non-numeric values such
                    // as HTTP dates are left for the next scheduled/manual check.
                    *retry_after = Some(
                        value
                            .to_str()
                            .ok()
                            .and_then(|s| s.parse::<u64>().ok())
                            .map(Duration::from_secs)
                            .unwrap_or(Duration::MAX),
                    );
                }
                let result = read(response, attempt);
                if self.trace
                    && let Err(error) = &result
                    && let Some(code) = error.network_code()
                {
                    let _ = writeln!(
                        io::stderr().lock(),
                        "update-https target={target} attempt={attempt} status={code} read_ms={}",
                        started.elapsed().as_millis()
                    );
                }
                result
            },
            |pause| wait_for(pause, stop),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed_out(which: Timeout) -> Error {
        classify(ureq::Error::Timeout(which), "release-manifest", 1)
    }

    #[test]
    fn startup_uses_one_round_and_one_http_retry_for_both_metadata_files() {
        let started = Instant::now();
        let mut budget = Budget::new(Purpose::StartupMetadata);
        let deadline = budget.deadline;
        assert!(deadline >= started + Duration::from_secs(6));
        assert!(deadline <= Instant::now() + Duration::from_secs(6));
        let mut waits = Vec::new();
        budget
            .execute(
                "release-manifest",
                &|| false,
                |_, n, _| {
                    if n == 1 {
                        Err(Error::Http(503))
                    } else {
                        Ok(())
                    }
                },
                |delay| {
                    waits.push(delay);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(waits, [TRANSIENT_PAUSE]);
        assert!(matches!(
            budget.execute::<()>(
                "release-signature",
                &|| false,
                |_, _, _| Err(Error::Http(502)),
                |_| panic!("second HTTP retry"),
            ),
            Err(Error::Http(502))
        ));
        let failure = budget
            .execute::<()>(
                "release-signature",
                &|| false,
                |_, _, _| Err(timed_out(Timeout::Resolve)),
                |_| panic!("second round on startup"),
            )
            .unwrap_err();
        assert_eq!(failure.network_code(), Some("DnsTimeout"));
        assert_eq!(budget.deadline, deadline);
    }

    #[test]
    fn single_dns_recovery_is_shared_by_all_hops_and_six_second_rounds() {
        let mut budget = Budget::new(Purpose::Metadata);
        assert_eq!(
            budget.hard_stop.duration_since(budget.deadline),
            Duration::from_secs(8)
        );
        let mut waits = Vec::new();
        let result = budget
            .execute(
                "release-manifest",
                &|| false,
                |left, attempt, _| {
                    assert!(left <= ROUND);
                    if attempt == 1 {
                        Err(timed_out(Timeout::Resolve))
                    } else {
                        Ok(attempt)
                    }
                },
                |delay| {
                    waits.push(delay);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(result, 2);
        assert_eq!(waits, [Duration::from_secs(2)]);
        assert!(budget.deadline <= budget.hard_stop);
        let again = budget.execute::<()>(
            "release-signature",
            &|| false,
            |_, attempt, _| {
                assert_eq!(attempt, 1);
                Err(timed_out(Timeout::Resolve))
            },
            |_| panic!("DNS recovery already spent"),
        );
        assert_eq!(again.unwrap_err().network_code(), Some("DnsTimeout"));
    }

    #[test]
    fn retry_of_transient_errors_uses_remaining_time_and_only_one_slot() {
        for e in [
            Error::Http(502),
            Error::Http(503),
            Error::Http(504),
            timed_out(Timeout::Connect),
            timed_out(Timeout::RecvResponse),
            timed_out(Timeout::RecvBody),
            classify(
                io::Error::from(io::ErrorKind::ConnectionReset).into(),
                "rules-data",
                1,
            ),
        ] {
            let mut err = Some(e);
            let mut budget = Budget::new(Purpose::Metadata);
            let first = budget.deadline;
            let result = budget
                .execute(
                    "rules-manifest",
                    &|| false,
                    |_, attempt, _| {
                        if let Some(e) = err.take() {
                            Err(e)
                        } else {
                            Ok(attempt)
                        }
                    },
                    |pause| {
                        assert_eq!(pause, TRANSIENT_PAUSE);
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(result, 2);
            assert_eq!(budget.deadline, first);
            let later = budget.execute::<()>(
                "rules-signature",
                &|| false,
                |_, _, _| Err(Error::Http(503)),
                |_| panic!("duplicate retry"),
            );
            assert!(matches!(later, Err(Error::Http(503))));
        }
    }

    #[test]
    fn no_retry_on_authentication_policy_or_permanent_failure() {
        for e in [
            Error::Signature,
            Error::Hash,
            Error::Manifest,
            Error::Version,
            Error::Url,
            Error::Http(404),
            Error::Http(403),
            Error::Http(429),
            Error::Cancelled,
            timed_out(Timeout::Global),
            classify(ureq::Error::Tls("private diagnostic"), "rules-data", 1),
            classify(ureq::Error::HostNotFound, "rules-data", 1),
            classify(
                io::Error::new(io::ErrorKind::InvalidData, "untrusted url").into(),
                "rules-data",
                1,
            ),
        ] {
            let mut err = Some(e);
            let mut budget = Budget::new(Purpose::Metadata);
            let r = budget.execute::<()>(
                "rules-data",
                &|| false,
                |_, _, _| Err(err.take().unwrap()),
                |_| panic!("unsafe retry"),
            );
            let text = r.unwrap_err().to_string();
            assert!(!text.contains("private diagnostic") && !text.contains("untrusted url"));
        }
        for purpose in [Purpose::Archive, Purpose::Upstream] {
            let r = Budget::new(purpose).execute::<()>(
                "other",
                &|| false,
                |_, _, _| Err(Error::Http(503)),
                |_| panic!("HTTP must fail closed"),
            );
            assert!(matches!(r, Err(Error::Http(503))));
        }
    }

    #[test]
    fn server_delay_and_remaining_budget_are_respected() {
        let mut budget = Budget::new(Purpose::Metadata);
        let r = budget.execute::<()>(
            "release",
            &|| false,
            |_, _, pause| {
                *pause = Some(Duration::MAX);
                Err(Error::Http(503))
            },
            |_| panic!("server requested a longer delay"),
        );
        assert!(matches!(r, Err(Error::Http(503))));
        let mut slept = Duration::ZERO;
        budget
            .execute(
                "release",
                &|| false,
                |_, i, pause| {
                    *pause = Some(Duration::from_secs(1));
                    if i == 1 {
                        Err(Error::Http(503))
                    } else {
                        Ok(())
                    }
                },
                |d| {
                    slept += d;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(slept, Duration::from_secs(1));
        budget.deadline = Instant::now();
        let expired = budget.execute::<()>(
            "release",
            &|| false,
            |_, _, _| panic!("expired budget"),
            |_| panic!("expired budget"),
        );
        assert_eq!(expired.unwrap_err().network_code(), Some("TotalTimeout"));
    }

    #[test]
    fn cancellation_stops_the_second_round_and_interrupts_pause() {
        use std::cell::Cell;
        let cancelled = Cell::new(false);
        let result = Budget::new(Purpose::Metadata).execute::<()>(
            "rules",
            &|| cancelled.get(),
            |_, n, _| {
                assert_eq!(n, 1);
                Err(timed_out(Timeout::Resolve))
            },
            |_| {
                cancelled.set(true);
                Ok(())
            },
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        let calls = Cell::new(0);
        let result = wait_for(DNS_PAUSE, &|| {
            calls.set(calls.get() + 1);
            calls.get() >= 2
        });
        assert!(matches!(result, Err(Error::Cancelled)));
    }

    #[test]
    fn transport_preserves_body_timeouts_without_error_details() {
        let wrapped = ureq::Error::Timeout(Timeout::RecvBody).into_io();
        let err = classify(wrapped.into(), "rules-data", 2);
        for reason in [Timeout::Global, Timeout::RecvBody] {
            let failure = body_error(ureq::Error::Timeout(reason).into_io(), "rules-data", 1);
            assert_eq!(failure.network_code(), Some("BodyTimeout"));
        }
        assert_eq!(
            err.to_string(),
            "UpdateNetworkUnavailable [BodyTimeout rules-data attempt=2]"
        );
        let err = classify(
            io::Error::new(
                io::ErrorKind::ConnectionReset,
                "https://example.invalid/?sig=sensitive",
            )
            .into(),
            "release-manifest",
            1,
        );
        assert_eq!(
            err.to_string(),
            "UpdateNetworkUnavailable [ConnectionLost release-manifest attempt=1]"
        );
    }

    #[test]
    fn distinguishes_dns_from_total_timeout() {
        for (reason, code) in [
            (ureq::Timeout::Resolve, "DnsTimeout"),
            (ureq::Timeout::Global, "TotalTimeout"),
        ] {
            let err = classify(ureq::Error::Timeout(reason), "release", 1);
            assert_eq!(err.network_code(), Some(code));
        }
    }
}
