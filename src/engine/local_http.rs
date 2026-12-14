// Freeing GPU memory: Ollama keep_alive 0 for each loaded model and ComfyUI POST /free.
// This is the only module with network code. The address is always 127.0.0.1 (Ipv4Addr::LOCALHOST); the config gives
// only the port, and every request checks the address again (`loopback_only`), so nothing can be sent out of the PC.
// HTTP via std::net::TcpStream with a total time limit; an error never crashes the app, it is returned as an HttpError.
// The engine calls this module only with `local_models.enabled`.
use crate::json;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::time::{Duration, Instant};

pub const OLLAMA_PORT: u16 = 11434;
pub const COMFY_PORT: u16 = 8188;
pub const COMFY_FREE: &str = r#"{"unload_models":true,"free_memory":true}"#;
/// Largest accepted response (headers and body); /api/ps and /free are small.
pub const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Connection refused: the server is not running (not an error for the user).
    Refused,
    Timeout,
    TooLarge,
    BadResponse,
    /// The address is not exactly 127.0.0.1.
    NotLoopback,
    /// The server answered with another status than 200.
    Status(u16),
    /// Any other connection or socket error.
    Failed(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Refused => write!(f, "connection refused"),
            HttpError::Timeout => write!(f, "no answer in time"),
            HttpError::TooLarge => write!(f, "response too large"),
            HttpError::BadResponse => write!(f, "bad response"),
            HttpError::NotLoopback => write!(f, "only 127.0.0.1 is allowed"),
            HttpError::Status(s) => write!(f, "status {s}"),
            HttpError::Failed(e) => write!(f, "{e}"),
        }
    }
}

/// The only address the app ever connects to: 127.0.0.1 with the given port.
pub fn local(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
}

/// Accepts only exactly 127.0.0.1 (not the rest of 127.0.0.0/8, not ::1, not 0.0.0.0).
pub fn loopback_only(addr: SocketAddr) -> Result<SocketAddrV4, HttpError> {
    match addr {
        SocketAddr::V4(a) if *a.ip() == Ipv4Addr::LOCALHOST => Ok(a),
        _ => Err(HttpError::NotLoopback),
    }
}

fn io_error(e: &std::io::Error) -> HttpError {
    match e.kind() {
        std::io::ErrorKind::ConnectionRefused => HttpError::Refused,
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => HttpError::Timeout,
        _ => HttpError::Failed(e.to_string()),
    }
}

/// HTTP/1.1 request to 127.0.0.1:`port` with Connection: close. Returns status and body.
pub fn request(port: u16, method: &str, path: &str, body: Option<&str>, limit: Duration) -> Result<(u16, String), HttpError> {
    request_to(SocketAddr::V4(local(port)), method, path, body, limit)
}

/// Like `request`, for any address; refuses everything except 127.0.0.1 before any socket is created.
pub fn request_to(addr: SocketAddr, method: &str, path: &str, body: Option<&str>, limit: Duration) -> Result<(u16, String), HttpError> {
    let address = loopback_only(addr)?;
    let target = SocketAddr::V4(address);
    // The first connection of a new process to 127.0.0.1 took more than 800 ms in a test (probably
    // a network protection check), hence 3 s and one more attempt on timeout. A refused connection = the server is not running.
    let mut s = match TcpStream::connect_timeout(&target, Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => TcpStream::connect_timeout(&target, Duration::from_secs(3)).map_err(|e| io_error(&e))?,
        Err(e) => return Err(io_error(&e)),
    };
    // A total deadline for writing and reading the response (the limit is not per read only): a server that sends one
    // byte at a time does not hold the thread longer.
    let deadline = Instant::now() + limit;
    s.set_read_timeout(Some(limit)).ok();
    s.set_write_timeout(Some(limit)).ok();
    let body = body.unwrap_or("");
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        address.port(),
        body.len()
    );
    s.write_all(head.as_bytes()).map_err(|e| io_error(&e))?;
    s.write_all(body.as_bytes()).map_err(|e| io_error(&e))?;
    let mut buf = Vec::new();
    let mut piece = [0u8; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(HttpError::Timeout);
        }
        s.set_read_timeout(Some(remaining.max(Duration::from_millis(1)))).ok();
        match s.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&piece[..n]);
                if buf.len() > MAX_RESPONSE {
                    return Err(HttpError::TooLarge);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io_error(&e)),
        }
    }
    let finish = buf.windows(4).position(|o| o == b"\r\n\r\n").ok_or(HttpError::BadResponse)?;
    let headers = String::from_utf8_lossy(&buf[..finish]).to_string();
    let state: u16 = headers.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    let mut body = buf[finish + 4..].to_vec();
    if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        body = unchunk(&body);
    }
    Ok((state, String::from_utf8_lossy(&body).to_string()))
}

fn unchunk(b: &[u8]) -> Vec<u8> {
    let mut o = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(row) = b[i..].windows(2).position(|w| w == b"\r\n") else { break };
        let length = usize::from_str_radix(String::from_utf8_lossy(&b[i..i + row]).trim(), 16).unwrap_or(0);
        i += row + 2;
        if length == 0 || i + length > b.len() {
            break;
        }
        o.extend_from_slice(&b[i..i + length]);
        i += length + 2;
    }
    o
}

/// Model names from the GET /api/ps response ({"models":[{"name":..,"model":..}]}).
pub fn models_from_ps(body: &str) -> Vec<String> {
    let Some(j) = json::parse(body) else { return Vec::new() };
    j.get("models")
        .arr()
        .iter()
        .filter_map(|m| m.get("model").s().or_else(|| m.get("name").s()))
        .filter(|s| !s.is_empty() && s.len() < 300)
        .map(String::from)
        .collect()
}

/// Loaded Ollama models (GET only).
pub fn ollama_models(port: u16) -> Result<Vec<String>, HttpError> {
    match request(port, "GET", "/api/ps", None, Duration::from_secs(3))? {
        (200, t) => Ok(models_from_ps(&t)),
        (s, _) => Err(HttpError::Status(s)),
    }
}

/// Frees each loaded Ollama model (keep_alive 0). Returns the number freed.
pub fn free_ollama(port: u16) -> Result<usize, HttpError> {
    let models = ollama_models(port)?;
    let mut n = 0;
    let mut first_error = None;
    for m in &models {
        let body = format!("{{\"model\":{},\"keep_alive\":0}}", json::string(m));
        match request(port, "POST", "/api/generate", Some(&body), Duration::from_secs(30)) {
            Ok((200, _)) => n += 1,
            Ok((s, _)) => {
                first_error.get_or_insert(HttpError::Status(s));
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    match first_error {
        Some(e) if n == 0 => Err(e),
        _ => Ok(n),
    }
}

/// ComfyUI POST /free (frees models and memory). Ok(false) = ComfyUI is not running.
pub fn free_comfy(port: u16) -> Result<bool, HttpError> {
    match request(port, "POST", "/free", Some(COMFY_FREE), Duration::from_secs(30)) {
        Ok((200, _)) => Ok(true),
        Ok((s, _)) => Err(HttpError::Status(s)),
        Err(HttpError::Refused) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Result of freeing and whether anything was freed.
#[derive(Clone, Debug, PartialEq)]
pub struct FreeOutcome {
    pub ollama: usize,
    pub comfy: bool,
    /// What failed, in English for the log and the message ("Ollama: refused; ComfyUI: timeout").
    pub error: Option<String>,
}

/// Frees Ollama and ComfyUI on the given ports (None = that service is not asked at all).
pub fn free_everything(ollama: Option<u16>, comfy: Option<u16>) -> FreeOutcome {
    let mut errors = Vec::new();
    let o = match ollama.map(free_ollama) {
        None | Some(Err(HttpError::Refused)) => 0,
        Some(Ok(n)) => n,
        Some(Err(e)) => {
            errors.push(format!("Ollama: {e}"));
            0
        }
    };
    let c = match comfy.map(free_comfy) {
        None => false,
        Some(Ok(b)) => b,
        Some(Err(e)) => {
            errors.push(format!("ComfyUI: {e}"));
            false
        }
    };
    FreeOutcome { ollama: o, comfy: c, error: (!errors.is_empty()).then(|| errors.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv6Addr, TcpListener};
    use std::sync::{Arc, Mutex};

    /// Test server on 127.0.0.1 with a random port: records received requests and replies by path.
    fn server(responses: Vec<(&'static str, &'static str)>, count: usize) -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let p2 = received.clone();
        let h = std::thread::spawn(move || {
            for _ in 0..count {
                let (mut s, _) = l.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = Vec::new();
                let mut piece = [0u8; 4096];
                loop {
                    let n = s.read(&mut piece).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&piece[..n]);
                    if let Some(k) = buf.windows(4).position(|o| o == b"\r\n\r\n") {
                        let h = String::from_utf8_lossy(&buf[..k]).to_lowercase();
                        let length: usize = h.lines().find_map(|r| r.strip_prefix("content-length: ").and_then(|v| v.trim().parse().ok())).unwrap_or(0);
                        if buf.len() >= k + 4 + length {
                            break;
                        }
                    }
                }
                let t = String::from_utf8_lossy(&buf).to_string();
                let path = t.split(' ').nth(1).unwrap_or("").to_string();
                p2.lock().unwrap().push(t);
                let body = responses.iter().find(|(c, _)| *c == path).map(|x| x.1).unwrap_or("{}");
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (port, received, h)
    }

    #[test]
    fn ollama_keep_alive_0_for_each_model() {
        let ps = r#"{"models":[{"name":"qwen4:32b","model":"qwen4:32b","size_vram":5000000000},{"name":"nomic","model":"nomic-embed:latest"}]}"#;
        let (port, received, h) = server(vec![("/api/ps", ps)], 3);
        assert_eq!(free_ollama(port), Ok(2));
        h.join().unwrap();
        let p = received.lock().unwrap();
        assert!(p[0].starts_with("GET /api/ps HTTP/1.1\r\n"));
        assert!(p[1].starts_with("POST /api/generate HTTP/1.1\r\n"));
        assert!(p[1].ends_with(r#"{"model":"qwen4:32b","keep_alive":0}"#), "{}", p[1]);
        assert!(p[2].ends_with(r#"{"model":"nomic-embed:latest","keep_alive":0}"#));
        assert!(p.iter().all(|x| x.contains("Connection: close") && x.contains(&format!("Host: 127.0.0.1:{port}"))));
    }

    #[test]
    fn comfy_free_request() {
        let (port, received, h) = server(vec![], 1);
        assert_eq!(free_comfy(port), Ok(true));
        h.join().unwrap();
        let p = received.lock().unwrap();
        assert!(p[0].starts_with("POST /free HTTP/1.1\r\n"));
        assert!(p[0].ends_with(r#"{"unload_models":true,"free_memory":true}"#));
    }

    #[test]
    fn only_exactly_127_0_0_1() {
        let refused = [
            SocketAddr::from((Ipv4Addr::new(127, 0, 0, 2), 80)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, 80)),
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, 80)),
            SocketAddr::from((Ipv4Addr::new(192, 168, 0, 1), 80)),
            SocketAddr::from((Ipv4Addr::new(10, 0, 0, 1), 80)),
        ];
        for a in refused {
            assert_eq!(loopback_only(a), Err(HttpError::NotLoopback), "{a}");
            assert_eq!(request_to(a, "GET", "/", None, Duration::from_secs(1)), Err(HttpError::NotLoopback), "{a} is refused before connecting");
        }
        assert_eq!(loopback_only(SocketAddr::from((Ipv4Addr::LOCALHOST, 8188))), Ok(local(8188)));
        assert_eq!(*local(1).ip(), Ipv4Addr::LOCALHOST);
    }

    #[test]
    fn stopped_server_does_not_crash() {
        // A port nobody listens on (the listener closes at once).
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(free_comfy(port), Ok(false));
        assert_eq!(free_ollama(port), Err(HttpError::Refused));
        let u = free_everything(Some(port), Some(port));
        assert_eq!(u, FreeOutcome { ollama: 0, comfy: false, error: None }, "services that do not run are not an error");
        assert_eq!(free_everything(None, None), FreeOutcome { ollama: 0, comfy: false, error: None });
        assert_eq!(models_from_ps("not json"), Vec::<String>::new());
        assert_eq!(models_from_ps(r#"{"models":[]}"#), Vec::<String>::new());
    }

    #[test]
    fn slow_server_does_not_exceed_total_deadline() {
        // Regression: the limit used to be per read only, a server sending one byte at a time held the thread for any time.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut piece = [0u8; 1024];
            let _ = s.read(&mut piece);
            for b in b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".iter().cycle().take(60) {
                if s.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let t0 = Instant::now();
        let r = request(port, "GET", "/api/ps", None, Duration::from_secs(1));
        let duration = t0.elapsed();
        assert_eq!(r, Err(HttpError::Timeout));
        assert!(duration < Duration::from_millis(2500), "total deadline 1 s, took {duration:?}");
        h.join().unwrap();
    }

    #[test]
    fn response_over_64_kb_is_refused() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut piece = [0u8; 1024];
            let _ = s.read(&mut piece);
            let body = "x".repeat(MAX_RESPONSE + 10);
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        });
        assert_eq!(request(port, "GET", "/api/ps", None, Duration::from_secs(5)), Err(HttpError::TooLarge));
        h.join().unwrap();
    }

    #[test]
    fn json_depth_limit_fits_free_thread_stack() {
        // The free thread has a 128 kB stack and the JSON parser recurses to depth 64 at most.
        let h = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let deep_one = format!("{{\"models\":{}{}}}", "[".repeat(20_000), "]".repeat(20_000));
                let _ = models_from_ps(&deep_one);
                models_from_ps(&format!("{}1{}", "[".repeat(63), "]".repeat(63))).len()
            })
            .unwrap();
        assert_eq!(h.join().unwrap(), 0, "no stack overflow");
    }

    #[test]
    fn chunked_response() {
        assert_eq!(unchunk(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n"), b"Wikipedia");
    }
}
