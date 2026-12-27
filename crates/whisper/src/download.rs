use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::Agent;

fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .user_agent("voice-in")
        .max_redirects(10)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .new_agent()
}

/// Fetches `url` into `file`, which appears only if it has the SHA-256 the app
/// was built with. The server's word for what it sends is not asked.
pub fn run(url: &str, file: &Path, expected: &str) -> Result<(), String> {
    // See voice-in-core for why the deprecated provider is used.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    if expected.len() != 64 {
        return Err("the checksum is missing".into());
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);

    let resumed = fs::metadata(&part).is_ok_and(|m| m.len() > 0);
    fetch_patiently(url, &part)?;
    let fits = || hash(&part).map(|h| h.eq_ignore_ascii_case(expected)).map_err(|e| e.to_string());
    let mut good = fits()?;
    if !good && resumed {
        // What an earlier attempt left behind can belong to another file.
        fs::remove_file(&part).map_err(|e| e.to_string())?;
        fetch_patiently(url, &part)?;
        good = fits()?;
    }
    if !good {
        let _ = fs::remove_file(&part);
        return Err("the downloaded file is damaged; please try again".into());
    }
    fs::rename(&part, file).map_err(|e| e.to_string())
}

fn fetch_patiently(url: &str, part: &Path) -> Result<(), String> {
    let mut tries = 0;
    loop {
        match fetch(url, part) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 4 || !e.retry => return Err(e.message),
            Err(_) => tries += 1,
        }
        std::thread::sleep(Duration::from_secs(1 << tries));
    }
}

struct Failure {
    message: String,
    retry: bool,
}

fn fetch(url: &str, part: &Path) -> Result<(), Failure> {
    let again = |e: String| Failure { message: e, retry: true };
    let fatal = |e: std::io::Error| Failure { message: e.to_string(), retry: false };
    let have = fs::metadata(part).map_or(0, |m| m.len());
    let mut request = agent().get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut reply = request.call().map_err(|e| again(e.to_string()))?;
    let status = reply.status().as_u16();
    if status == 416 {
        // Nothing left to send: either complete, or a leftover of another file.
        // The checksum decides.
        return Ok(());
    }
    if !matches!(status, 200 | 206) {
        let retry = status >= 500 || status == 429;
        return Err(Failure { message: format!("the server answered HTTP {status}"), retry });
    }
    let resumed = status == 206;
    let mut out: File = OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(part)
        .map_err(fatal)?;
    let mut done = if resumed { have } else { 0 };
    let total = reply.body().content_length().map_or(0, |l| l + done);
    let mut body = reply.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut told = Instant::now();
    println!("{done} {total}");
    loop {
        let n = body.read(&mut buf).map_err(|e| again(e.to_string()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(fatal)?;
        done += n as u64;
        if told.elapsed() > Duration::from_millis(250) {
            told = Instant::now();
            // Fails once the app is gone; then there is no one to download for.
            writeln!(std::io::stdout(), "{done} {total}").map_err(fatal)?;
        }
    }
    println!("{done} {total}");
    if total > 0 && done < total {
        return Err(again("the connection was interrupted".into()));
    }
    out.sync_all().map_err(fatal)
}

fn hash(file: &Path) -> std::io::Result<String> {
    let mut f = File::open(file)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

    /// Serves `data`, honouring ranges, and drops the first connection halfway.
    fn server(data: &'static [u8]) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.bin", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut gets = 0;
            for mut s in l.incoming().flatten() {
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let (mut head, mut line) = (String::new(), String::new());
                while r.read_line(&mut line).unwrap_or(0) > 2 {
                    head.push_str(&line.to_lowercase());
                    line.clear();
                }
                let from: usize = head
                    .split("range: bytes=")
                    .nth(1)
                    .and_then(|t| t.split('-').next()?.parse().ok())
                    .unwrap_or(0);
                gets += 1;
                let (code, rest) = match from {
                    0 => (200, data),
                    n if n >= data.len() => (416, &data[..0]),
                    n => (206, &data[n..]),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let end = if gets == 1 { rest.len() / 2 } else { rest.len() };
                let _ = s.write_all(&rest[..end]);
            }
        });
        url
    }

    fn target(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("voicein-dl-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.join("model.bin")
    }

    static DATA: [u8; 300_000] = [7; 300_000];

    fn sum() -> String {
        Sha256::digest(DATA).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn continues_after_an_interruption_and_checks_the_file() {
        let f = target("ok");
        run(&server(&DATA), &f, &sum()).unwrap();
        assert_eq!(fs::read(&f).unwrap(), DATA);
        assert_eq!(fs::read_dir(f.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_damaged_file_is_never_installed() {
        let f = target("bad");
        assert!(run(&server(&DATA), &f, &"0".repeat(64)).unwrap_err().contains("damaged"));
        assert!(run(&server(&DATA), &f, "").unwrap_err().contains("checksum"));
        assert_eq!(fs::read_dir(f.parent().unwrap()).unwrap().count(), 0);
    }

    #[test]
    fn leftovers_of_another_file_do_no_harm() {
        // Longer than the real file, so the server has nothing more to send;
        // and shorter, so the real file would be stuck onto it.
        for (name, size) in [("long", 400_000), ("short", 1000)] {
            let f = target(name);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f.with_file_name("model.bin.part"), vec![1; size]).unwrap();
            run(&server(&DATA), &f, &sum()).unwrap();
            assert_eq!(fs::read(&f).unwrap(), DATA);
        }
    }
}
