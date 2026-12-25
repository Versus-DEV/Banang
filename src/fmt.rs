use crate::lexer::{lex, Tok};

#[derive(PartialEq, Clone, Copy)]
enum K {
    Word,
    Lit,
    Comment,
    Op,
    Open,
    Close,
    Comma,
    Dot,
}

struct Atom<'a> {
    k: K,
    t: &'a str,
    gap: &'a str,
}

fn string_end(s: &str) -> usize {
    let mut depth = 0usize;
    let mut inner = false;
    let mut esc = false;
    for (i, c) in s.char_indices().skip(1) {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '{' if !inner => depth += 1,
            '}' if !inner && depth > 0 => depth -= 1,
            '"' if depth == 0 => return i + 1,
            '"' => inner = !inner,
            _ => {}
        }
    }
    s.len()
}

fn atoms(line: &str) -> Vec<Atom<'_>> {
    const LONG: [&str; 10] = ["..=", "->", "=>", "==", "!=", "<=", ">=", "|>", "..", "+="];
    let mut out = Vec::new();
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start();
        let gap = &rest[..rest.len() - trimmed.len()];
        let c = match trimmed.chars().next() {
            Some(c) => c,
            None => return out,
        };
        let (k, n) = if c == '#' {
            (K::Comment, trimmed.len())
        } else if c == '"' {
            (K::Lit, string_end(trimmed))
        } else if c.is_ascii_digit() {
            let b = trimmed.as_bytes();
            let mut i = 1;
            while i < b.len() {
                let d = b[i];
                let dot = d == b'.' && b.get(i + 1).map_or(false, u8::is_ascii_digit);
                let sign = (d == b'+' || d == b'-') && matches!(b[i - 1], b'e' | b'E') && !trimmed.starts_with("0x");
                if d.is_ascii_alphanumeric() || d == b'_' || dot || sign {
                    i += 1;
                } else {
                    break;
                }
            }
            (K::Lit, i)
        } else if c.is_alphabetic() || c == '_' {
            let n = trimmed.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(trimmed.len());
            (K::Word, n)
        } else if let Some(op) = LONG.iter().find(|o| trimmed.starts_with(**o)) {
            (K::Op, op.len())
        } else {
            let k = match c {
                '(' | '[' | '{' => K::Open,
                ')' | ']' | '}' => K::Close,
                ',' => K::Comma,
                '.' => K::Dot,
                _ => K::Op,
            };
            (k, c.len_utf8())
        };
        out.push(Atom { k, t: &trimmed[..n], gap });
        rest = &trimmed[n..];
    }
}

fn keyword(w: &str) -> bool {
    matches!(w, "return" | "if" | "else" | "match" | "in" | "while" | "for" | "and" | "or" | "not")
}

fn value_end(a: &Atom) -> bool {
    match a.k {
        K::Lit | K::Close => true,
        K::Word => !keyword(a.t),
        _ => matches!(a.t, "²" | "³" | "?"),
    }
}

fn spaced(line: &[Atom]) -> String {
    let mut out = String::new();
    let mut unary = false;
    for (i, a) in line.iter().enumerate() {
        let prev = if i > 0 { Some(&line[i - 1]) } else { None };
        let is_unary = a.t == "-" && prev.map_or(true, |p| !value_end(p));
        if let Some(p) = prev {
            let binary = |t: &str| matches!(t, "=" | "==" | "!=" | "<=" | ">=" | "=>" | "->" | "|>" | "+" | "-" | "*" | "/" | "%" | "+=" | "×" | "÷" | "≤" | "≥" | "≠" | "∧" | "∨");
            let space = if a.k == K::Comment {
                out.push_str(a.gap);
                false
            } else if matches!(a.k, K::Comma | K::Close) && a.t != "}" {
                false
            } else if p.k == K::Open && p.t != "{" {
                false
            } else if p.k == K::Comma {
                true
            } else if unary {
                false
            } else if (a.k == K::Op && binary(a.t) && !is_unary) || (p.k == K::Op && binary(p.t)) {
                true
            } else {
                !a.gap.is_empty()
            };
            if space {
                out.push(' ');
            }
        }
        unary = is_unary;
        out.push_str(a.t);
    }
    out
}

pub fn format(src: &str) -> Result<String, String> {
    let before = lex(src).map_err(|e| format!("{}:{}: {}", e.line, e.col, e.msg))?;
    let mut out: Vec<String> = Vec::new();
    let mut stack: Vec<usize> = vec![0];
    let mut depth = 0i32;
    let mut shift = 0isize;
    for raw in src.lines() {
        let body = raw.trim_start();
        let indent = raw.len() - body.len();
        let a = atoms(body.trim_end());
        if a.is_empty() {
            if out.last().map_or(false, |l| !l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        let new_indent = if depth > 0 {
            (indent as isize + shift).max(0) as usize
        } else {
            let level = if a[0].k == K::Comment || a[0].t == "|>" {
                let base = stack.iter().rposition(|&x| x <= indent).unwrap_or(0);
                if indent > stack[base] { base + 1 } else { base }
            } else {
                while *stack.last().unwrap_or(&0) > indent {
                    stack.pop();
                }
                if indent > *stack.last().unwrap_or(&0) {
                    stack.push(indent);
                }
                stack.len() - 1
            };
            shift = (level * 4) as isize - indent as isize;
            level * 4
        };
        for x in &a {
            match x.k {
                K::Open => depth += 1,
                K::Close => depth -= 1,
                _ => {}
            }
        }
        out.push(format!("{}{}", " ".repeat(new_indent), spaced(&a)));
    }
    while out.last().map_or(false, |l| l.is_empty()) {
        out.pop();
    }
    let mut text = out.join("\n");
    text.push('\n');
    let after = lex(&text).map_err(|e| format!("formatter would break line {}: {}", e.line, e.msg))?;
    let kinds = |v: &[crate::lexer::Token]| v.iter().map(|t| t.tok.clone()).filter(|t| *t != Tok::Eof).collect::<Vec<_>>();
    if kinds(&before) != kinds(&after) {
        return Err("formatter would change the meaning of this file; left unchanged".into());
    }
    Ok(if src.contains("\r\n") { text.replace('\n', "\r\n") } else { text })
}
