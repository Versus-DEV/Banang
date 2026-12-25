use crate::interp::{Interp, Value};
use crate::{load, modules, types};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process;
use std::time::Duration;

struct Session {
    interp: Interp,
    history: String,
}

impl Session {
    fn new() -> Self {
        Session { interp: Interp::new(true), history: String::new() }
    }

    fn eval(&mut self, code: &str) -> (bool, String) {
        let candidate = format!("{}{}\n", self.history, code.replace('\r', ""));
        let program = match load("lab.bn", &candidate, &modules::DiskFs) {
            Ok(p) => p,
            Err((c, _, col, m)) => return (false, format!("error[{}] col {}: {}", c, col, m)),
        };
        let errors: Vec<String> = types::check(&program).diags.iter().filter(|d| !d.code.starts_with('W')).map(|d| format!("error[{}]: {}", d.code, d.msg)).collect();
        if !errors.is_empty() {
            return (false, errors.join("\n"));
        }
        let result = self.interp.run_more(&program);
        let mut out = self.interp.take_output_any();
        match result {
            Ok(v) => {
                self.history = candidate;
                if !matches!(v, Value::Unit) {
                    out.push_str(&v.display());
                    out.push('\n');
                }
                (true, out)
            }
            Err(e) => (false, format!("{}runtime error: {}", out, e.msg)),
        }
    }
}

fn token() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

fn reply(stream: &mut TcpStream, status: &str, kind: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        status,
        kind,
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body.as_bytes()));
}

fn handle(mut stream: TcpStream, port: u16, key: &str, session: &mut Session) -> Option<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?).take(2_000_000);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    let (mut length, mut host, mut sent) = (0usize, String::new(), String::new());
    for _ in 0..100 {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().ok()?,
                "host" => host = value.trim().to_string(),
                "x-token" => sent = value.trim().to_string(),
                _ => {}
            }
        }
    }
    if host != format!("127.0.0.1:{}", port) && host != format!("localhost:{}", port) {
        reply(&mut stream, "403 Forbidden", "text/plain", "wrong host");
        return Some(());
    }
    if method == "GET" && target == format!("/?t={}", key) {
        reply(&mut stream, "200 OK", "text/html", include_str!("lab.html"));
        return Some(());
    }
    if method != "POST" || sent != key {
        reply(&mut stream, "403 Forbidden", "text/plain", "open the address that bn lab printed");
        return Some(());
    }
    if length > 1_000_000 {
        reply(&mut stream, "413 Payload Too Large", "text/plain", "cell is too large");
        return Some(());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let code = String::from_utf8(body).ok()?;
    match target {
        "/run" => {
            let (ok, out) = session.eval(&code);
            reply(&mut stream, if ok { "200 OK" } else { "422 Unprocessable Entity" }, "text/plain", &out);
        }
        "/reset" => {
            *session = Session::new();
            reply(&mut stream, "200 OK", "text/plain", "");
        }
        _ => reply(&mut stream, "404 Not Found", "text/plain", "not found"),
    }
    Some(())
}

pub fn serve(args: &[String]) {
    let mut port: u16 = 8765;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => {
                port = it.next().and_then(|p| p.parse().ok()).unwrap_or_else(|| {
                    eprintln!("error: --port needs a number");
                    process::exit(1);
                })
            }
            "--sandbox" => crate::sys::SANDBOX.store(true, std::sync::atomic::Ordering::Relaxed),
            other => {
                eprintln!("error: unknown option {}", other);
                process::exit(1);
            }
        }
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot listen on port {}: {}", port, e);
            process::exit(1);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let key = token();
    let _ = writeln!(std::io::stdout(), "Banang lab: http://127.0.0.1:{}/?t={}", port, key);
    let _ = writeln!(std::io::stdout(), "Press Ctrl+C to stop.");
    let _ = std::io::stdout().flush();
    let mut session = Session::new();
    for stream in listener.incoming().flatten() {
        let _ = handle(stream, port, &key, &mut session);
    }
}
