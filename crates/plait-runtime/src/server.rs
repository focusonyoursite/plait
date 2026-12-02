//! Hardened zero-dependency HTTP/1.1 worker-pool server for any `DomainKernel`.

use plait_kernel::{DomainKernel, ExportOpts, Session};
use plait_lang::eval_script;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;

enum LineReadError {
    TooLong,
    Io,
}

fn read_line_bounded<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Option<String>, LineReadError> {
    let mut line = String::new();
    match reader.take((max_bytes + 1) as u64).read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(n) if n > max_bytes => Err(LineReadError::TooLong),
        Ok(_) => Ok(Some(line)),
        Err(_) => Err(LineReadError::Io),
    }
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err(format!("invalid base64 byte 0x{b:02x}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status: u16, reason: &'static str, val: Value) -> Self {
        Self {
            status,
            reason,
            content_type: "application/json; charset=utf-8",
            headers: Vec::new(),
            body: val.to_string().into_bytes(),
        }
    }

    fn text(status: u16, reason: &'static str, body: String) -> Self {
        Self {
            status,
            reason,
            content_type: "text/plain; charset=utf-8",
            headers: Vec::new(),
            body: body.into_bytes(),
        }
    }

    fn write_to(&self, stream: &mut TcpStream) {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.status,
            self.reason,
            self.content_type,
            self.body.len()
        );
        for (k, v) in &self.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&self.body);
        let _ = stream.flush();
    }
}

fn handle_eval<K: DomainKernel>(kernel: &K, body: &[u8]) -> HttpResponse {
    let t0 = Instant::now();
    let req: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return HttpResponse::json(400, "Bad Request", json!({ "ok": false, "error": format!("invalid JSON: {e}") })),
    };
    let Some(code) = req.get("code").and_then(|v| v.as_str()) else {
        return HttpResponse::json(400, "Bad Request", json!({ "ok": false, "error": "missing 'code' string" }));
    };
    let strict = req.get("strict").and_then(|v| v.as_bool()).unwrap_or(true);
    let format = req
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("json")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let bundle = req.get("bundle").and_then(|v| v.as_bool()).unwrap_or(false);
    let size = req.get("size").and_then(|v| v.as_u64()).unwrap_or(512) as usize;
    let target = req.get("target").and_then(|v| v.as_str());

    let mut session = Session::new();
    session.strict_mode = strict;
    session.allow_fs_import = false;
    session.max_statements = 1_024;

    if let Some(assets) = req.get("assets").and_then(|v| v.as_object()) {
        for (k, v) in assets {
            if let Some(b64) = v.as_str() {
                match base64_decode(b64) {
                    Ok(bytes) => session.insert_asset(k.clone(), bytes),
                    Err(e) => {
                        return HttpResponse::json(
                            400,
                            "Bad Request",
                            json!({ "ok": false, "error": format!("asset '{k}' base64 decode: {e}") }),
                        )
                    }
                }
            }
        }
    }

    let mut obs = match eval_script(kernel, &mut session, code) {
        Ok(o) => o,
        Err(e) => return HttpResponse::json(422, "Unprocessable Entity", json!({ "ok": false, "error": e })),
    };
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    obs.elapsed_ms = (ms * 100.0).round() / 100.0;

    if format == "json" || format == "text" {
        let mut resp = HttpResponse::json(
            200,
            "OK",
            json!({
                "ok": obs.ok,
                "elapsed_ms": obs.elapsed_ms,
                "text": obs.text,
                "items": obs.items,
            }),
        );
        resp.headers.push(("X-Plait-Exec-Ms".into(), format!("{ms:.2}")));
        return resp;
    }

    let opts = ExportOpts { size, bundle };
    match kernel.export_bytes(&session, &format, target, &opts) {
        Ok(bytes) => HttpResponse {
            status: 200,
            reason: "OK",
            content_type: kernel.content_type(&format),
            headers: vec![
                ("X-Plait-Exec-Ms".into(), format!("{:.2}", t0.elapsed().as_secs_f64() * 1000.0)),
                ("X-Plait-Ok".into(), obs.ok.to_string()),
            ],
            body: bytes,
        },
        Err(e) => HttpResponse::json(400, "Bad Request", json!({ "ok": false, "error": e })),
    }
}

pub fn handle_connection<K: DomainKernel>(kernel: &K, mut stream: TcpStream, workers: usize) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let req_line = match read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES) {
        Ok(Some(s)) => s,
        Ok(None) | Err(LineReadError::Io) => return,
        Err(LineReadError::TooLong) => {
            HttpResponse::json(414, "URI Too Long", json!({ "error": "request line too long" }))
                .write_to(&mut stream);
            return;
        }
    };
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        HttpResponse::json(400, "Bad Request", json!({ "error": "malformed HTTP request" })).write_to(&mut stream);
        return;
    }
    let method = parts[0];
    let target = parts[1];

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let line = match read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES) {
            Ok(Some(s)) => s,
            Ok(None) => break,
            Err(LineReadError::Io) => return,
            Err(LineReadError::TooLong) => {
                HttpResponse::json(431, "Request Header Fields Too Large", json!({ "error": "header line too long" }))
                    .write_to(&mut stream);
                return;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            HttpResponse::json(431, "Request Header Fields Too Large", json!({ "error": "too many headers" }))
                .write_to(&mut stream);
            return;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        HttpResponse::json(501, "Not Implemented", json!({ "error": "chunked transfer encoding is not supported" }))
            .write_to(&mut stream);
        return;
    }

    let content_len: usize = match headers.get("content-length") {
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) => n,
            Err(_) => {
                HttpResponse::json(400, "Bad Request", json!({ "error": "invalid Content-Length header" }))
                    .write_to(&mut stream);
                return;
            }
        },
        None => 0,
    };
    if content_len > MAX_BODY_BYTES {
        HttpResponse::json(413, "Payload Too Large", json!({ "error": format!("payload exceeds {MAX_BODY_BYTES} bytes") }))
            .write_to(&mut stream);
        return;
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() {
        HttpResponse::json(400, "Bad Request", json!({ "error": "incomplete request body" })).write_to(&mut stream);
        return;
    }

    let resp = catch_unwind(AssertUnwindSafe(|| match (method, target) {
        ("GET", "/health") => HttpResponse::json(
            200,
            "OK",
            json!({
                "status": "ok",
                "domain": kernel.name(),
                "version": VERSION,
                "workers": workers,
            }),
        ),
        ("GET", t) if t.starts_with("/spec") => {
            if t.contains("gbnf=1") {
                HttpResponse::text(200, "OK", kernel.spec_gbnf().to_string())
            } else if let Some(topic) = t.split("topic=").nth(1).map(|s| s.split('&').next().unwrap_or("")) {
                match kernel.spec_topic(topic) {
                    Ok(s) => HttpResponse::text(200, "OK", s.to_string()),
                    Err(e) => HttpResponse::json(400, "Bad Request", json!({ "error": e })),
                }
            } else {
                HttpResponse::text(200, "OK", kernel.spec().to_string())
            }
        }
        ("POST", "/v1/eval") => handle_eval(kernel, &body),
        _ => HttpResponse::json(404, "Not Found", json!({ "error": format!("unknown route {method} {target}") })),
    }))
    .unwrap_or_else(|_| {
        HttpResponse::json(500, "Internal Server Error", json!({ "ok": false, "error": "internal worker panic recovered" }))
    });

    resp.write_to(&mut stream);
}

pub fn run_server<K: DomainKernel>(kernel: Arc<K>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut bind = std::env::var("PLAIT_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let default_workers = thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(4);
    let mut workers = std::env::var("PLAIT_WORKERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default_workers);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bind" | "-b" if i + 1 < args.len() => {
                bind = args[i + 1].clone();
                i += 2;
            }
            "--workers" | "-w" if i + 1 < args.len() => {
                workers = args[i + 1].parse().unwrap_or(default_workers).clamp(1, 64);
                i += 2;
            }
            "-h" | "--help" => {
                println!(
                    "{}-server {VERSION} — hardened HTTP/1.1 worker pool\n\
                     USAGE: {}-server [--bind 127.0.0.1:8080] [--workers 4]\n\
                     ENDPOINTS: GET /health, GET /spec[?gbnf=1|topic=...], POST /v1/eval",
                    kernel.name(),
                    kernel.name()
                );
                return;
            }
            _ => i += 1,
        }
    }

    let listener = TcpListener::bind(&bind).unwrap_or_else(|e| {
        eprintln!("ERR: failed to bind {bind}: {e}");
        std::process::exit(1);
    });
    eprintln!("{} server {VERSION} listening on http://{bind} (workers={workers})", kernel.name());

    let (tx, rx) = mpsc::sync_channel::<TcpStream>(workers * 8);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..workers {
        let r = Arc::clone(&rx);
        let k = Arc::clone(&kernel);
        thread::spawn(move || loop {
            let conn = {
                let guard = match r.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                match guard.recv() {
                    Ok(s) => s,
                    Err(_) => break,
                }
            };
            handle_connection(k.as_ref(), conn, workers);
        });
    }

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                if let Err(mpsc::TrySendError::Full(mut s)) = tx.try_send(stream) {
                    HttpResponse::json(503, "Service Unavailable", json!({ "error": "worker queue saturated" }))
                        .write_to(&mut s);
                }
            }
            Err(e) => eprintln!("WARN: accept failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{handle_jsonrpc_line, handle_tool_call};
    use plait_kernel::{DomainItem, EvalCtx, Val};
    use std::net::Shutdown;

    #[derive(Debug, Clone)]
    struct MockDoc(String);

    impl DomainItem for MockDoc {
        fn invariants(&self) -> Value {
            json!({ "len": self.0.len(), "valid": self.is_valid() })
        }
        fn summary(&self) -> String {
            format!("len={} valid={}", self.0.len(), self.is_valid())
        }
        fn is_valid(&self) -> bool {
            !self.0.is_empty()
        }
    }

    struct MockKernel;

    impl DomainKernel for MockKernel {
        type Item = MockDoc;
        fn name(&self) -> &'static str { "mock-doc" }
        fn spec(&self) -> &'static str { "doc(s) | upper()" }
        fn spec_gbnf(&self) -> &'static str { "root ::= expr" }
        fn spec_topic(&self, t: &str) -> Result<&'static str, String> {
            match t {
                "fmt" => Ok("fmt topic"),
                _ => Err("unknown topic".into()),
            }
        }
        fn eval_ctor(
            &self,
            name: &str,
            pos: &[Val<Self::Item>],
            _kw: &HashMap<String, Val<Self::Item>>,
            ctx: &mut EvalCtx<'_, Self::Item>,
        ) -> Result<Val<Self::Item>, String> {
            match name {
                "doc" => Ok(Val::Item(MockDoc(pos.first().ok_or("missing s")?.as_str("doc")?.to_string()))),
                "load" => {
                    let key = pos.first().ok_or("missing key")?.as_str("load")?;
                    let bytes = ctx.session.load_asset_bytes(key).map_err(|e| e.to_string())?;
                    Ok(Val::Item(MockDoc(String::from_utf8_lossy(&bytes).to_string())))
                }
                _ => Err(format!("unknown ctor '{name}'")),
            }
        }
        fn apply_op(
            &self,
            item: Self::Item,
            op: &str,
            _pos: &[Val<Self::Item>],
            _kw: &HashMap<String, Val<Self::Item>>,
            _ctx: &mut EvalCtx<'_, Self::Item>,
        ) -> Result<Self::Item, String> {
            match op {
                "upper" => Ok(MockDoc(item.0.to_uppercase())),
                _ => Err(format!("unknown op '{op}'")),
            }
        }
        fn export_bytes(
            &self,
            session: &Session<Self::Item>,
            format: &str,
            target: Option<&str>,
            _opts: &ExportOpts,
        ) -> Result<Vec<u8>, String> {
            let (_, doc) = session.resolve_target(target).map_err(|e| e.to_string())?;
            match format {
                "txt" => Ok(doc.0.as_bytes().to_vec()),
                _ => Err("unsupported format".into()),
            }
        }
    }

    struct RawResp {
        status: u16,
        body: Vec<u8>,
    }

    fn send_raw(raw: &[u8]) -> RawResp {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let t = thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            handle_connection(&MockKernel, s, 2);
        });
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(raw).unwrap();
        c.flush().unwrap();
        let _ = c.shutdown(Shutdown::Write);
        let mut resp = Vec::new();
        c.read_to_end(&mut resp).unwrap();
        t.join().unwrap();

        let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = std::str::from_utf8(&resp[..split]).unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        RawResp { status, body: resp[split + 4..].to_vec() }
    }

    fn req(method: &str, target: &str, extra: &[(&str, &str)], body: &[u8]) -> RawResp {
        let mut s = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\n");
        for (k, v) in extra {
            s.push_str(&format!("{k}: {v}\r\n"));
        }
        if !body.is_empty() && !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length")) {
            s.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        s.push_str("\r\n");
        let mut b = s.into_bytes();
        b.extend_from_slice(body);
        send_raw(&b)
    }

    #[test]
    fn test_runtime_mcp_with_mock_kernel() {
        let mut session = Session::new();
        let init = handle_jsonrpc_line(&MockKernel, &mut session, r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "mock-doc");

        assert!(handle_jsonrpc_line(&MockKernel, &mut session, "null").unwrap()["error"]["code"] == -32600);

        let (err, txt) = handle_tool_call(&MockKernel, &mut session, "eval", &json!({ "code": "d = doc(\"hi\") | upper()" }));
        assert!(!err);
        assert!(txt.contains("len=2"));

        let (err_t, topic) = handle_tool_call(&MockKernel, &mut session, "inspect", &json!({ "topic": "fmt" }));
        assert!(!err_t);
        assert_eq!(topic, "fmt topic");

        let (err_c, _) = handle_tool_call(&MockKernel, &mut session, "tx", &json!({ "action": "checkpoint", "tag": "s1" }));
        assert!(!err_c);
        let _ = handle_tool_call(&MockKernel, &mut session, "eval", &json!({ "code": "d2 = doc(\"bye\")" }));
        let _ = handle_tool_call(&MockKernel, &mut session, "tx", &json!({ "action": "rollback", "tag": "s1" }));
        assert_eq!(session.item_names(), vec!["d"]);
    }

    #[test]
    fn test_runtime_http_routes_sandbox_and_hardening() {
        let h = req("GET", "/health", &[], &[]);
        assert_eq!(h.status, 200);
        let hj: Value = serde_json::from_slice(&h.body).unwrap();
        assert_eq!(hj["domain"], "mock-doc");

        assert_eq!(req("GET", "/spec?topic=fmt", &[], &[]).status, 200);
        assert_eq!(req("GET", "/spec?topic=bad", &[], &[]).status, 400);
        assert_eq!(req("GET", "/nope", &[], &[]).status, 404);

        let ok_txt = req(
            "POST",
            "/v1/eval",
            &[("Content-Type", "application/json")],
            br#"{"code":"d = doc(\"hello\") | upper()","format":"txt"}"#,
        );
        assert_eq!(ok_txt.status, 200);
        assert_eq!(ok_txt.body, b"HELLO");

        // In-memory asset works, host fs blocked
        let asset_ok = req(
            "POST",
            "/v1/eval",
            &[("Content-Type", "application/json")],
            br#"{"code":"d = load(\"k\")","format":"txt","assets":{"k":"aGk="}}"#,
        );
        assert_eq!(asset_ok.status, 200);
        assert_eq!(asset_ok.body, b"hi");

        let fs_err = req(
            "POST",
            "/v1/eval",
            &[("Content-Type", "application/json")],
            br#"{"code":"d = load(\"/etc/passwd\")","format":"json"}"#,
        );
        assert_eq!(fs_err.status, 422);

        // Hardening bounds
        let long_req = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(MAX_HEADER_LINE_BYTES + 16));
        assert_eq!(send_raw(long_req.as_bytes()).status, 414);

        let long_hdr = format!("GET /health HTTP/1.1\r\nX-Big: {}\r\n\r\n", "x".repeat(MAX_HEADER_LINE_BYTES + 16));
        assert_eq!(send_raw(long_hdr.as_bytes()).status, 431);

        let mut many_hdrs = String::from("GET /health HTTP/1.1\r\n");
        for i in 0..=MAX_HEADERS {
            many_hdrs.push_str(&format!("X-H{i}: 1\r\n"));
        }
        many_hdrs.push_str("\r\n");
        assert_eq!(send_raw(many_hdrs.as_bytes()).status, 431);

        assert_eq!(req("POST", "/v1/eval", &[("Transfer-Encoding", "chunked")], &[]).status, 501);
        assert_eq!(req("POST", "/v1/eval", &[("Content-Length", "nope")], &[]).status, 400);
        assert_eq!(req("POST", "/v1/eval", &[("Content-Length", "99999999")], &[]).status, 413);
    }
}
