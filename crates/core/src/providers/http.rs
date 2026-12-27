//! A small HTTPS client that keeps its connection open between recordings.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::Agent;

const IDLE: Duration = Duration::from_secs(110);

pub struct Http {
    agent: Agent,
    /// Where requests went and when, to know which connections are warm.
    used: Mutex<Vec<(String, Instant)>>,
}

#[derive(Debug, PartialEq)]
pub enum HttpError {
    Timeout,
    Network,
    /// The address would send the key and the words unencrypted.
    Unprotected,
}

/// Whether nobody on the way can read what is sent: https, or a program on
/// this very machine (a gateway, or the test server).
fn is_protected(base: &str) -> bool {
    if let Some(rest) = base.strip_prefix("http://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once(':').map_or(host, |(h, port)| {
            if port.bytes().all(|b| b.is_ascii_digit()) {
                h
            } else {
                host
            }
        });
        return matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    }
    base.starts_with("https://")
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        // Deprecated upstream only for lacking post-quantum key exchange. The
        // alternative needs far more code in the binary.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .user_agent("voice-in")
            .timeout_connect(Some(Duration::from_secs(10)))
            .max_idle_age(IDLE)
            .max_idle_connections(4)
            // These services never redirect. Following one would hand the key
            // to wherever it points.
            .max_redirects(0)
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .build()
            .new_agent();
        Self { agent, used: Mutex::default() }
    }

    /// Opens the connection while the user is still talking, so that the TLS
    /// handshake is over by the time there is something to send. Carries no key.
    pub fn warm_up(&self, base: &str) {
        let warm = crate::lock(&self.used)
            .iter()
            .any(|(b, t)| b == base && t.elapsed() < IDLE - Duration::from_secs(20));
        if warm || !is_protected(base) {
            return;
        }
        let reply = self
            .agent
            .get(format!("{base}/"))
            .config()
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .call();
        if let Ok(mut r) = reply {
            // The connection goes back to the pool once the body has been read.
            if r.body_mut().read_to_string().is_ok() {
                self.used(base);
            }
        }
    }

    fn used(&self, base: &str) {
        let mut used = crate::lock(&self.used);
        used.retain(|(b, t)| b != base && t.elapsed() < IDLE);
        used.push((base.to_string(), Instant::now()));
    }

    /// Sends a request, and again after a short wait when the server is busy or
    /// the connection breaks. The official SDK the Python version used for Groq
    /// did the same.
    pub fn post(
        &self,
        base: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        timeout: Duration,
    ) -> Result<Reply, HttpError> {
        if !is_protected(base) {
            return Err(HttpError::Unprotected);
        }
        let url = format!("{base}{path}");
        let mut wait = Duration::from_millis(400);
        for attempt in 0.. {
            let mut req = self.agent.post(&url).config().timeout_global(Some(timeout)).build();
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            let result = req.send(body).and_then(|mut r| {
                let status = r.status().as_u16();
                Ok(Reply { status, body: r.body_mut().read_to_string()? })
            });
            let last = attempt == 2;
            match result {
                Ok(r) if !last && matches!(r.status, 408 | 409 | 429 | 500..=599) => {}
                Ok(r) => {
                    self.used(base);
                    return Ok(r);
                }
                Err(ureq::Error::Timeout(_)) => return Err(HttpError::Timeout),
                Err(_) if last => return Err(HttpError::Network),
                Err(_) => {}
            }
            std::thread::sleep(wait);
            wait *= 2;
        }
        unreachable!("the third attempt always returns")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_only_travel_protected() {
        for ok in [
            "https://api.groq.com",
            "http://127.0.0.1:8765",
            "http://localhost",
            "http://localhost:1/v1",
            "http://[::1]:80",
        ] {
            assert!(is_protected(ok), "{ok}");
        }
        for bad in [
            "http://api.groq.com",
            "http://localhost.evil.example",
            "http://localhost@evil.example",
            "http://localhost:x@evil.example",
            "http://127.0.0.1.evil.example:80",
            "ftp://localhost",
            "api.groq.com",
            "",
        ] {
            assert!(!is_protected(bad), "{bad}");
        }
        let e = Http::new().post("http://a.example", "/", &[], b"", Duration::from_secs(1));
        assert_eq!(e.err(), Some(HttpError::Unprotected));
    }
}
