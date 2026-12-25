use crate::interp::{MapKey, Value, BUILTINS};
use crate::json::{quote, write};
use crate::{load, modules, types};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};

fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, k| match v {
        Value::Map(m) => m.get(&MapKey::Str(k.to_string())),
        _ => None,
    })
}

fn text<'a>(v: &'a Value, path: &str) -> &'a str {
    match get(v, path) {
        Some(Value::Str(s)) => s,
        _ => "",
    }
}

fn number(v: &Value, path: &str) -> usize {
    match get(v, path) {
        Some(Value::Int(n)) => (*n).max(0) as usize,
        _ => 0,
    }
}

fn q(s: &str) -> String {
    let mut o = String::new();
    quote(s, &mut o);
    o
}

fn file_path(uri: &str) -> String {
    let raw = uri.strip_prefix("file://").unwrap_or(uri).as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let hex = raw.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) if raw[i] == b'%' => {
                out.push(b);
                i += 3;
            }
            _ => {
                out.push(raw[i]);
                i += 1;
            }
        }
    }
    let p = String::from_utf8_lossy(&out).into_owned();
    if p.len() > 2 && p.starts_with('/') && p.as_bytes()[2] == b':' {
        p[1..].to_string()
    } else {
        p
    }
}

fn utf16_col(line: &str, chars: usize) -> usize {
    line.chars().take(chars).map(char::len_utf16).sum()
}

fn range(src: &str, line: usize, col: usize) -> String {
    let l = src.lines().nth(line.saturating_sub(1)).unwrap_or("");
    let start = utf16_col(l, col.saturating_sub(1));
    let len: usize = l.chars().skip(col.saturating_sub(1)).take_while(|c| c.is_alphanumeric() || *c == '_').map(char::len_utf16).sum();
    let n = line.saturating_sub(1);
    format!("{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}", n, start, n, start + len.max(1))
}

fn diagnostics(uri: &str, src: &str) -> String {
    let item = |line: usize, col: usize, sev: u8, code: &str, msg: &str| {
        format!("{{\"range\":{},\"severity\":{},\"code\":{},\"source\":\"bn\",\"message\":{}}}", range(src, line, col), sev, q(code), q(msg))
    };
    let items: Vec<String> = match load(&file_path(uri), src, &modules::DiskFs) {
        Err((c, l, col, m)) => {
            let (f, l) = modules::split_line(l);
            vec![item(if f == 0 { l } else { 1 }, col, 1, c, &m)]
        }
        Ok(p) => types::check(&p)
            .diags
            .iter()
            .filter_map(|d| {
                let (f, l) = modules::split_line(d.line);
                (f == 0).then(|| item(l, d.col, if d.code.starts_with('W') { 2 } else { 1 }, d.code, &d.msg))
            })
            .collect(),
    };
    format!("{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":[{}]}}}}", q(uri), items.join(","))
}

fn definitions(src: &str) -> Vec<(String, &'static str, usize, usize)> {
    let mut out = Vec::new();
    for (i, line) in src.lines().enumerate() {
        for kind in ["fn", "type", "const", "trait"] {
            if let Some(rest) = line.strip_prefix(kind).and_then(|r| r.strip_prefix(' ')) {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !name.is_empty() {
                    out.push((name, kind, i + 1, kind.len() + 2));
                }
            }
        }
    }
    out
}

fn word_at(src: &str, line: usize, ch: usize) -> String {
    let l: Vec<char> = src.lines().nth(line).unwrap_or("").chars().collect();
    let mut units = 0;
    let mut i = 0;
    while i < l.len() && units < ch {
        units += l[i].len_utf16();
        i += 1;
    }
    let part = |c: &char| c.is_alphanumeric() || *c == '_';
    let start = l[..i].iter().rposition(|c| !part(c)).map_or(0, |p| p + 1);
    let end = l[i..].iter().position(|c| !part(c)).map_or(l.len(), |p| i + p);
    l[start..end].iter().collect()
}

fn respond(method: &str, msg: &Value, docs: &HashMap<String, String>) -> Option<String> {
    let uri = text(msg, "params.textDocument.uri");
    let empty = String::new();
    let src = docs.get(uri).unwrap_or(&empty);
    let (line, ch) = (number(msg, "params.position.line"), number(msg, "params.position.character"));
    Some(match method {
        "initialize" => "{\"capabilities\":{\"textDocumentSync\":1,\"completionProvider\":{},\"hoverProvider\":true,\"definitionProvider\":true,\"documentSymbolProvider\":true,\"documentFormattingProvider\":true},\"serverInfo\":{\"name\":\"bn\"}}".to_string(),
        "shutdown" => "null".to_string(),
        "textDocument/completion" => {
            let mut items: Vec<(String, u8)> = definitions(src).into_iter().map(|d| (d.0, if d.1 == "fn" { 3 } else { 7 })).collect();
            items.extend(BUILTINS.iter().filter(|b| !b.starts_with('_')).map(|b| (b.to_string(), 3)));
            items.extend("fn let if else match return for in while break continue type const trait impl import true false and or not".split(' ').map(|k| (k.to_string(), 14)));
            let items: Vec<String> = items.iter().map(|(n, k)| format!("{{\"label\":{},\"kind\":{}}}", q(n), k)).collect();
            format!("[{}]", items.join(","))
        }
        "textDocument/hover" => {
            let word = word_at(src, line, ch);
            let found = load(&file_path(uri), src, &modules::DiskFs).ok().and_then(|p| {
                let r = types::check(&p);
                r.sigs.into_iter().chain(r.globals).find(|x| x.0 == word).map(|x| x.1)
            });
            match found {
                Some(t) => format!("{{\"contents\":{}}}", q(&format!("{}: {}", word, t))),
                None if BUILTINS.contains(&word.as_str()) => format!("{{\"contents\":{}}}", q(&format!("{} (builtin)", word))),
                None => "null".to_string(),
            }
        }
        "textDocument/definition" => {
            let word = word_at(src, line, ch);
            match definitions(src).into_iter().find(|d| d.0 == word) {
                Some(d) => format!("{{\"uri\":{},\"range\":{}}}", q(uri), range(src, d.2, d.3)),
                None => "null".to_string(),
            }
        }
        "textDocument/documentSymbol" => {
            let items: Vec<String> = definitions(src)
                .iter()
                .map(|d| {
                    let kind = if d.1 == "fn" { 12 } else if d.1 == "const" { 14 } else { 5 };
                    let r = range(src, d.2, d.3);
                    format!("{{\"name\":{},\"kind\":{},\"range\":{},\"selectionRange\":{}}}", q(&d.0), kind, r, r)
                })
                .collect();
            format!("[{}]", items.join(","))
        }
        "textDocument/formatting" => match crate::fmt::format(src) {
            Ok(new) => format!(
                "[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":0}}}},\"newText\":{}}}]",
                src.lines().count() + 1,
                q(&new)
            ),
            Err(_) => "[]".to_string(),
        },
        _ => return None,
    })
}

pub fn serve() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut docs: HashMap<String, String> = HashMap::new();
    let send = |body: String| {
        let out = io::stdout();
        let mut out = out.lock();
        let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = out.flush();
    };
    loop {
        let mut len = 0usize;
        loop {
            let mut header = String::new();
            if input.read_line(&mut header).unwrap_or(0) == 0 {
                return;
            }
            if header.trim().is_empty() {
                break;
            }
            if let Some(v) = header.strip_prefix("Content-Length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        if len > 20_000_000 {
            return;
        }
        let mut body = vec![0; len];
        if input.read_exact(&mut body).is_err() {
            return;
        }
        let msg = match crate::json::parse(&String::from_utf8_lossy(&body)) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let method = text(&msg, "method").to_string();
        let uri = text(&msg, "params.textDocument.uri").to_string();
        match method.as_str() {
            "exit" => return,
            "textDocument/didOpen" => {
                docs.insert(uri.clone(), text(&msg, "params.textDocument.text").to_string());
                send(diagnostics(&uri, &docs[&uri]));
            }
            "textDocument/didChange" => {
                if let Some(Value::List(changes)) = get(&msg, "params.contentChanges") {
                    if let Some(c) = changes.last() {
                        docs.insert(uri.clone(), text(c, "text").to_string());
                        send(diagnostics(&uri, &docs[&uri]));
                    }
                }
            }
            "textDocument/didClose" => {
                docs.remove(&uri);
            }
            _ => {
                if let Some(id) = get(&msg, "id") {
                    let mut idt = String::new();
                    if write(id, &mut idt, 0).is_err() {
                        continue;
                    }
                    send(match respond(&method, &msg, &docs) {
                        Some(r) => format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}", idt, r),
                        None => format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32601,\"message\":\"method not found\"}}}}", idt),
                    });
                }
            }
        }
    }
}
