//! A small HTTPS client that keeps its connection open between recordings.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::Agent;

const IDLE: Duration = Duration::from_secs(110);

pub struct Http {
    agent: Agent,
    /// Where the last request went and when, to know if a connection is warm.
    last: Mutex<Option<(String, Instant)>>,
}

#[derive(Debug, PartialEq)]
pub enum HttpError {
    Timeout,
    Network,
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
            .max_idle_connections(2)
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .build()
            .new_agent();
        Self { agent, last: Mutex::new(None) }
    }

    /// Opens the connection while the user is still talking, so that the TLS
    /// handshake is over by the time there is something to send. Carries no key.
    pub fn warm_up(&self, base: &str) {
        let warm = crate::lock(&self.last)
            .as_ref()
            .is_some_and(|(b, t)| b == base && t.elapsed() < IDLE - Duration::from_secs(20));
        if warm {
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
        *crate::lock(&self.last) = Some((base.to_string(), Instant::now()));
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
