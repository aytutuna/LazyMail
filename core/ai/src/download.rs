//! Model downloads: resumable, checked against a sha256 before the file gets its real name,
//! and stoppable. A half-finished file keeps the name `<file>.part`, which nothing loads.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use url::{Host, Url};

use crate::catalogue::{CatalogueModel, ModelFile};
use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetch {
    pub url: String,
    pub file_name: String,
    pub bytes: Option<u64>,
    /// Hex sha256. A link the person added has none; Hugging Face's own id for the file is used.
    pub sha256: Option<String>,
    /// Set for a link the person added: the model's licence is theirs to follow.
    pub licence_is_theirs: bool,
}

impl Fetch {
    pub fn from_catalogue(model: &CatalogueModel, file: &ModelFile) -> Fetch {
        Fetch {
            url: model.file_url(file),
            file_name: file.name.to_string(),
            bytes: Some(file.bytes),
            sha256: Some(file.sha256.to_string()),
            licence_is_theirs: false,
        }
    }

    /// A Hugging Face link to one GGUF file, as copied from the browser (`blob` or `resolve`).
    pub fn from_link(link: &str) -> Result<Fetch> {
        let bad = || Error::BadAddress(link.to_string());
        let url = Url::parse(link).map_err(|_| bad())?;
        if url.scheme() != "https" || url.host_str() != Some("huggingface.co") {
            return Err(bad());
        }
        let parts: Vec<&str> = url.path_segments().ok_or_else(bad)?.collect();
        // org / repo / blob|resolve / revision / path...
        let [org, repo, kind, revision, path @ ..] = parts.as_slice() else {
            return Err(bad());
        };
        let file = path.last().ok_or_else(bad)?;
        if !matches!(*kind, "blob" | "resolve")
            || !valid_file_name(file)
            || path.iter().any(|p| p.is_empty() || *p == "..")
        {
            return Err(bad());
        }
        Ok(Fetch {
            url: format!(
                "https://huggingface.co/{org}/{repo}/resolve/{revision}/{}",
                path.join("/")
            ),
            file_name: file.to_string(),
            bytes: None,
            sha256: None,
            licence_is_theirs: true,
        })
    }
}

fn valid_file_name(name: &str) -> bool {
    name.ends_with(".gguf")
        && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
        && name.len() < 200
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub path: PathBuf,
    pub sha256: String,
    /// False when no checksum was known to compare with; `sha256` is then what arrived.
    pub verified: bool,
}

fn client() -> reqwest::Client {
    base_client()
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if secure_or_loopback(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirected to an address without https")
            }
        }))
        .build()
        .expect("http client")
}

fn base_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .use_preconfigured_tls(lazymail_accounts::tls_config())
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
}

/// The hub states a file's checksum and size on its own address, on the redirect to the CDN, and
/// the CDN's answer no longer carries them. So the redirect is read here and not followed.
async fn hub_facts(url: &str) -> (Option<String>, Option<u64>) {
    let Ok(client) = base_client().redirect(Policy::none()).build() else {
        return (None, None);
    };
    let Ok(response) = client.head(url).send().await else {
        return (None, None);
    };
    let headers = response.headers();
    let sha = headers
        .get("x-linked-etag")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim_matches('"'))
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    let size = headers
        .get("x-linked-size")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    (sha, size)
}

fn secure_or_loopback(url: &Url) -> bool {
    url.scheme() == "https"
        || matches!(url.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(), Some(Host::Ipv6(ip)) if ip.is_loopback())
}

fn io(e: std::io::Error) -> Error {
    Error::Download(e.to_string())
}

fn net(e: reqwest::Error) -> Error {
    Error::Download(e.without_url().to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn part_path(final_path: &Path) -> PathBuf {
    let mut name = final_path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    final_path.with_file_name(name)
}

async fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        len += n as u64;
    }
    Ok((hex(&hasher.finalize()), len))
}

/// True when the file is there with the right size and checksum.
pub async fn is_installed(fetch: &Fetch, dir: &Path) -> bool {
    let (Some(sha), Some(bytes)) = (&fetch.sha256, fetch.bytes) else {
        return false;
    };
    let path = dir.join(&fetch.file_name);
    match fs::metadata(&path).await {
        Ok(m) if m.len() == bytes => hash_file(&path).await.is_ok_and(|(h, _)| h == *sha),
        _ => false,
    }
}

/// Downloads into `dir` and returns the finished file. Calling it again after a stop or a
/// dropped connection carries on from the part that is already there.
pub async fn download(
    fetch: &Fetch,
    dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut (dyn FnMut(Progress) + Send),
) -> Result<Downloaded> {
    if !valid_file_name(&fetch.file_name) {
        return Err(Error::Download("the file name is not allowed".into()));
    }
    fs::create_dir_all(dir).await.map_err(io)?;
    let path = dir.join(&fetch.file_name);
    let part = part_path(&path);

    if fs::try_exists(&path).await.map_err(io)? {
        let (sha, len) = hash_file(&path).await.map_err(io)?;
        let known_ok = fetch.sha256.as_deref().is_none_or(|s| s == sha)
            && fetch.bytes.is_none_or(|b| b == len);
        if known_ok {
            return Ok(Downloaded {
                path,
                sha256: sha,
                verified: fetch.sha256.is_some(),
            });
        }
        fs::remove_file(&path).await.map_err(io)?;
    }

    let (linked_sha, linked_size) = if fetch.sha256.is_none() {
        hub_facts(&fetch.url).await
    } else {
        (None, None)
    };
    let expected = fetch.sha256.clone().or(linked_sha);
    let want_bytes = fetch.bytes.or(linked_size);

    // A crash between the last write and the rename leaves a whole part behind.
    if let (Some(sha), Some(bytes)) = (&expected, want_bytes) {
        if fs::metadata(&part).await.is_ok_and(|m| m.len() == bytes) {
            let (found, _) = hash_file(&part).await.map_err(io)?;
            if found == *sha {
                fs::rename(&part, &path).await.map_err(io)?;
                return Ok(Downloaded {
                    path,
                    sha256: found,
                    verified: true,
                });
            }
        }
    }

    let client = client();
    let mut restarted = false;
    loop {
        let mut start = match fs::metadata(&part).await {
            Ok(m) => m.len(),
            Err(_) => 0,
        };
        if want_bytes.is_some_and(|b| start > b) {
            fs::remove_file(&part).await.map_err(io)?;
            start = 0;
        }
        let mut request = client.get(&fetch.url);
        if start > 0 {
            request = request.header(RANGE, format!("bytes={start}-"));
        }
        let mut response = request.send().await.map_err(net)?;
        let status = response.status();
        if status == StatusCode::RANGE_NOT_SATISFIABLE && start > 0 && !restarted {
            fs::remove_file(&part).await.map_err(io)?;
            restarted = true;
            continue;
        }
        if !status.is_success() {
            return Err(Error::Download(format!("the server answered {status}")));
        }
        if status == StatusCode::PARTIAL_CONTENT {
            let from = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes "))
                .and_then(|v| v.split('-').next())
                .and_then(|v| v.parse::<u64>().ok());
            if from != Some(start) {
                return Err(Error::Download(
                    "the server resumed at the wrong place".into(),
                ));
            }
        } else {
            start = 0;
        }
        let total = response.content_length().map(|n| n + start);
        if let (Some(total), Some(bytes)) = (total, want_bytes) {
            if total != bytes {
                let _ = fs::remove_file(&part).await;
                return Err(Error::Download("the file is not the size expected".into()));
            }
        }

        let mut hasher = Sha256::new();
        let mut file = if start > 0 {
            let mut old = File::open(&part).await.map_err(io)?;
            let mut buf = vec![0u8; 1 << 20];
            let mut left = start;
            while left > 0 {
                let want = buf.len().min(left as usize);
                old.read_exact(&mut buf[..want]).await.map_err(io)?;
                hasher.update(&buf[..want]);
                left -= want as u64;
            }
            let mut f = OpenOptions::new()
                .write(true)
                .open(&part)
                .await
                .map_err(io)?;
            f.seek(std::io::SeekFrom::Start(start)).await.map_err(io)?;
            f
        } else {
            File::create(&part).await.map_err(io)?
        };

        let mut done = start;
        let mut last_report = Instant::now();
        on_progress(Progress { done, total });
        while let Some(chunk) = match response.chunk().await {
            Ok(c) => c,
            Err(e) => {
                let _ = file.flush().await;
                return Err(net(e));
            }
        } {
            file.write_all(&chunk).await.map_err(io)?;
            hasher.update(&chunk);
            done += chunk.len() as u64;
            if last_report.elapsed() >= Duration::from_millis(100) {
                on_progress(Progress { done, total });
                last_report = Instant::now();
            }
            if cancel.load(Ordering::Relaxed) {
                file.flush().await.map_err(io)?;
                return Err(Error::Cancelled);
            }
        }
        file.flush().await.map_err(io)?;
        file.sync_all().await.map_err(io)?;
        drop(file);
        on_progress(Progress { done, total });

        if total.is_some_and(|t| done != t) {
            return Err(Error::Download("the connection ended early".into()));
        }
        let sha = hex(&hasher.finalize());
        if expected.as_deref().is_some_and(|e| e != sha) {
            let _ = fs::remove_file(&part).await;
            return Err(Error::Checksum);
        }
        fs::rename(&part, &path).await.map_err(io)?;
        return Ok(Downloaded {
            path,
            sha256: sha,
            verified: expected.is_some(),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::thread;

    use super::*;

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn sha(data: &[u8]) -> String {
        hex(&Sha256::digest(data))
    }

    #[derive(Clone, Copy, Default)]
    struct Behaviour {
        ignore_range: bool,
        /// Close the connection after this many body bytes of the first response.
        cut_first_at: Option<usize>,
        etag: bool,
    }

    /// A one-file server on a thread; returns the address and how many requests it saw.
    fn serve(body: Vec<u8>, b: Behaviour) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.gguf", listener.local_addr().unwrap());
        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    head.push(byte[0]);
                }
                let n = count.fetch_add(1, Ordering::SeqCst);
                let text = String::from_utf8_lossy(&head).to_string();
                let first_line = text.lines().next().unwrap_or("").to_string();
                if b.etag && first_line.contains(" /m.gguf ") {
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 302 Found\r\nconnection: close\r\nlocation: /cdn.gguf\r\nx-linked-etag: \"{}\"\r\nx-linked-size: {}\r\ncontent-length: 0\r\n\r\n",
                            sha(&body),
                            body.len()
                        )
                        .as_bytes(),
                    );
                    continue;
                }
                let from = text
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_string)
                    })
                    .and_then(|v| v.trim_end_matches('-').parse::<usize>().ok())
                    .filter(|_| !b.ignore_range);
                let (status, start) = match from {
                    Some(s) if s >= body.len() => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 416 Range Not Satisfiable\r\nconnection: close\r\ncontent-length: 0\r\n\r\n",
                        );
                        continue;
                    }
                    Some(s) => ("206 Partial Content", s),
                    None => ("200 OK", 0),
                };
                let rest = &body[start..];
                let mut header = format!(
                    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n",
                    rest.len()
                );
                if start > 0 {
                    header += &format!(
                        "content-range: bytes {start}-{}/{}\r\n",
                        body.len() - 1,
                        body.len()
                    );
                }
                header += "\r\n";
                let _ = stream.write_all(header.as_bytes());
                if first_line.starts_with("HEAD ") {
                    continue;
                }
                let limit = if n == 0 {
                    b.cut_first_at.unwrap_or(rest.len())
                } else {
                    rest.len()
                };
                for piece in rest[..limit].chunks(4096) {
                    if stream.write_all(piece).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
            }
        });
        (url, seen)
    }

    fn fetch_of(url: String, body: &[u8], with_sha: bool) -> Fetch {
        Fetch {
            url,
            file_name: "m.gguf".into(),
            bytes: Some(body.len() as u64),
            sha256: with_sha.then(|| sha(body)),
            licence_is_theirs: false,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lazymail-ai-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    async fn run(fetch: &Fetch, dir: &Path) -> Result<Downloaded> {
        download(fetch, dir, &AtomicBool::new(false), &mut |_| {}).await
    }

    #[tokio::test]
    async fn downloads_and_checks_the_file() {
        let body = data(300_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("plain");
        let mut last = None;
        let got = download(
            &fetch_of(url, &body, true),
            &dir,
            &AtomicBool::new(false),
            &mut |p| last = Some(p),
        )
        .await
        .unwrap();
        assert!(got.verified);
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
        assert!(!part_path(&got.path).exists());
        assert_eq!(last.unwrap().done, body.len() as u64);
    }

    #[tokio::test]
    async fn a_wrong_checksum_is_refused_and_leaves_no_file() {
        let body = data(50_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("badsum");
        let mut fetch = fetch_of(url, &body, true);
        fetch.sha256 = Some("0".repeat(64));
        assert_eq!(run(&fetch, &dir).await, Err(Error::Checksum));
        assert!(!dir.join("m.gguf").exists());
        assert!(!part_path(&dir.join("m.gguf")).exists());
    }

    #[tokio::test]
    async fn a_dropped_connection_resumes_where_it_stopped() {
        let body = data(400_000);
        let (url, seen) = serve(
            body.clone(),
            Behaviour {
                cut_first_at: Some(150_000),
                ..Default::default()
            },
        );
        let dir = temp_dir("resume");
        let fetch = fetch_of(url, &body, true);
        assert!(matches!(run(&fetch, &dir).await, Err(Error::Download(_))));
        let part = part_path(&dir.join("m.gguf"));
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 150_000);
        assert!(!dir.join("m.gguf").exists());

        let got = run(&fetch, &dir).await.unwrap();
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_server_that_ignores_the_range_starts_over() {
        let body = data(200_000);
        let (url, _) = serve(
            body.clone(),
            Behaviour {
                ignore_range: true,
                ..Default::default()
            },
        );
        let dir = temp_dir("norange");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_path(&dir.join("m.gguf")), &body[..1000]).unwrap();
        let got = run(&fetch_of(url, &body, true), &dir).await.unwrap();
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
    }

    #[tokio::test]
    async fn a_part_that_is_the_whole_file_is_checked_and_finished() {
        let body = data(20_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("whole");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_path(&dir.join("m.gguf")), &body).unwrap();
        let got = run(&fetch_of(url, &body, true), &dir).await.unwrap();
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
    }

    #[tokio::test]
    async fn a_corrupt_part_is_caught_at_the_end() {
        let body = data(100_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let mut bad = body[..5000].to_vec();
        bad[10] ^= 0xff;
        std::fs::write(part_path(&dir.join("m.gguf")), bad).unwrap();
        assert_eq!(
            run(&fetch_of(url, &body, true), &dir).await,
            Err(Error::Checksum)
        );
        assert!(!dir.join("m.gguf").exists());
    }

    #[tokio::test]
    async fn stopping_keeps_the_part_and_a_second_call_finishes() {
        let body = data(600_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("cancel");
        let fetch = fetch_of(url, &body, true);
        let cancel = AtomicBool::new(false);
        let r = download(&fetch, &dir, &cancel, &mut |p| {
            if p.done > 100_000 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .await;
        assert_eq!(r, Err(Error::Cancelled));
        let part = part_path(&dir.join("m.gguf"));
        let kept = std::fs::metadata(&part).unwrap().len();
        assert!(kept > 100_000 && kept < body.len() as u64);
        assert!(!dir.join("m.gguf").exists());
        let got = run(&fetch, &dir).await.unwrap();
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
    }

    #[tokio::test]
    async fn an_installed_file_is_not_fetched_again() {
        let body = data(30_000);
        let (url, seen) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("again");
        let fetch = fetch_of(url, &body, true);
        run(&fetch, &dir).await.unwrap();
        assert!(is_installed(&fetch, &dir).await);
        run(&fetch, &dir).await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_file_of_the_wrong_size_is_not_taken() {
        let body = data(30_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("size");
        let mut fetch = fetch_of(url, &body, true);
        fetch.bytes = Some(31_000);
        assert!(matches!(run(&fetch, &dir).await, Err(Error::Download(_))));
        assert!(!dir.join("m.gguf").exists());
    }

    #[tokio::test]
    async fn a_link_the_person_added_uses_the_hub_checksum_from_the_redirect() {
        let body = data(40_000);
        let (url, _) = serve(
            body.clone(),
            Behaviour {
                etag: true,
                ..Default::default()
            },
        );
        let dir = temp_dir("etag");
        let mut fetch = fetch_of(url, &body, false);
        fetch.bytes = None;
        let got = run(&fetch, &dir).await.unwrap();
        assert!(got.verified);
        assert_eq!(got.sha256, sha(&body));
    }

    #[tokio::test]
    async fn a_link_whose_file_changed_between_attempts_is_not_joined() {
        let body = data(40_000);
        let (url, _) = serve(
            body.clone(),
            Behaviour {
                etag: true,
                ..Default::default()
            },
        );
        let dir = temp_dir("changed");
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = data(40_000);
        old[3] ^= 1;
        std::fs::write(part_path(&dir.join("m.gguf")), &old[..10_000]).unwrap();
        let mut fetch = fetch_of(url, &body, false);
        fetch.bytes = None;
        assert_eq!(run(&fetch, &dir).await, Err(Error::Checksum));
        assert!(!dir.join("m.gguf").exists());
    }

    #[tokio::test]
    async fn a_part_that_is_whole_and_right_is_renamed_without_a_request() {
        let body = data(20_000);
        let (url, seen) = serve(body.clone(), Behaviour::default());
        let dir = temp_dir("crash");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_path(&dir.join("m.gguf")), &body).unwrap();
        let got = run(&fetch_of(url, &body, true), &dir).await.unwrap();
        assert_eq!(std::fs::read(&got.path).unwrap(), body);
        assert_eq!(seen.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_redirect_loop_ends() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.gguf", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 302 Found\r\nconnection: close\r\nlocation: /m.gguf\r\ncontent-length: 0\r\n\r\n",
                );
            }
        });
        let fetch = Fetch {
            url,
            file_name: "m.gguf".into(),
            bytes: None,
            sha256: Some("0".repeat(64)),
            licence_is_theirs: false,
        };
        assert!(matches!(
            run(&fetch, &temp_dir("loop")).await,
            Err(Error::Download(_))
        ));
    }

    #[tokio::test]
    async fn without_any_checksum_the_result_says_it_was_not_verified() {
        let body = data(10_000);
        let (url, _) = serve(body.clone(), Behaviour::default());
        let mut fetch = fetch_of(url, &body, false);
        fetch.bytes = None;
        let got = run(&fetch, &temp_dir("unverified")).await.unwrap();
        assert!(!got.verified);
        assert_eq!(got.sha256, sha(&body));
    }

    #[tokio::test]
    async fn an_error_status_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.gguf", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
        });
        let fetch = Fetch {
            url,
            file_name: "m.gguf".into(),
            bytes: None,
            sha256: None,
            licence_is_theirs: true,
        };
        assert!(matches!(
            run(&fetch, &temp_dir("404")).await,
            Err(Error::Download(_))
        ));
    }

    #[test]
    fn links_from_the_browser_become_resolve_links() {
        let f = Fetch::from_link(
            "https://huggingface.co/someone/some-model-GGUF/blob/main/model-Q4_K_M.gguf",
        )
        .unwrap();
        assert_eq!(
            f.url,
            "https://huggingface.co/someone/some-model-GGUF/resolve/main/model-Q4_K_M.gguf"
        );
        assert_eq!(f.file_name, "model-Q4_K_M.gguf");
        assert!(f.licence_is_theirs && f.sha256.is_none());
        let sub = Fetch::from_link("https://huggingface.co/a/b/resolve/abc123/dir/x.gguf").unwrap();
        assert_eq!(sub.file_name, "x.gguf");
    }

    #[test]
    fn other_links_are_refused() {
        for bad in [
            "http://huggingface.co/a/b/blob/main/x.gguf",
            "https://example.com/a/b/blob/main/x.gguf",
            "https://huggingface.co.evil.com/a/b/blob/main/x.gguf",
            "https://huggingface.co/a/b",
            "https://huggingface.co/a/b/blob/main/x.bin",
            "https://huggingface.co/a/b/tree/main/x.gguf",
            "https://huggingface.co/a/b/blob/main/../x.gguf",
            "not a link",
        ] {
            assert!(Fetch::from_link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn catalogue_files_become_fetches_with_their_checksums() {
        let m = crate::catalogue::by_id("qwen3-1.7b").unwrap();
        let f = Fetch::from_catalogue(m, m.weights());
        assert_eq!(f.sha256.as_deref(), Some(m.weights().sha256));
        assert_eq!(f.bytes, Some(m.weights().bytes));
        assert!(!f.licence_is_theirs);
    }
}
