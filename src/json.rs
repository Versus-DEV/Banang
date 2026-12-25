use crate::interp::{list, type_name, MapKey, Value};
use std::collections::BTreeMap;
use std::rc::Rc;

const MAX_DEPTH: usize = 200;

pub fn parse(s: &str) -> Result<Value, String> {
    let mut p = P { s, i: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.i != s.len() {
        return Err(p.fail("unexpected text after the value"));
    }
    Ok(v)
}

struct P<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> P<'a> {
    fn fail(&self, m: &str) -> String {
        format!("invalid JSON at byte {}: {}", self.i, m)
    }
    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn word(&mut self, w: &str, v: Value) -> Result<Value, String> {
        if self.s[self.i..].starts_with(w) {
            self.i += w.len();
            Ok(v)
        } else {
            Err(self.fail("unknown word"))
        }
    }
    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.fail("nested too deeply"));
        }
        self.ws();
        match self.peek() {
            Some(b'{') => {
                self.i += 1;
                let mut m = BTreeMap::new();
                if !self.eat(b'}') {
                    loop {
                        self.ws();
                        if self.peek() != Some(b'"') {
                            return Err(self.fail("expected a string key"));
                        }
                        let k = self.string()?;
                        if !self.eat(b':') {
                            return Err(self.fail("expected ':'"));
                        }
                        let v = self.value(depth + 1)?;
                        m.insert(MapKey::Str(k), v);
                        if self.eat(b'}') {
                            break;
                        }
                        if !self.eat(b',') {
                            return Err(self.fail("expected ',' or '}'"));
                        }
                    }
                }
                Ok(Value::Map(Rc::new(m)))
            }
            Some(b'[') => {
                self.i += 1;
                let mut xs = Vec::new();
                if !self.eat(b']') {
                    loop {
                        xs.push(self.value(depth + 1)?);
                        if self.eat(b']') {
                            break;
                        }
                        if !self.eat(b',') {
                            return Err(self.fail("expected ',' or ']'"));
                        }
                    }
                }
                Ok(list(xs))
            }
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Unit),
            Some(b'-' | b'0'..=b'9') => {
                let start = self.i;
                while matches!(self.peek(), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
                    self.i += 1;
                }
                let t = &self.s[start..self.i];
                if let Ok(n) = t.parse::<i64>() {
                    return Ok(Value::Int(n));
                }
                match t.parse::<f64>() {
                    Ok(f) if f.is_finite() => Ok(Value::Float(f)),
                    _ => Err(self.fail("bad number")),
                }
            }
            _ => Err(self.fail("expected a value")),
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.s.get(self.i..self.i + 4).ok_or_else(|| self.fail("bad \\u escape"))?;
        let n = u32::from_str_radix(h, 16).map_err(|_| self.fail("bad \\u escape"))?;
        self.i += 4;
        Ok(n)
    }
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.s[self.i..].chars().next().ok_or_else(|| self.fail("unterminated string"))?;
            self.i += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let e = self.peek().ok_or_else(|| self.fail("unterminated string"))?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut n = self.hex4()?;
                            if (0xD800..0xDC00).contains(&n) && self.s[self.i..].starts_with("\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err(self.fail("bad surrogate pair"));
                                }
                                n = 0x10000 + ((n - 0xD800) << 10) + (lo - 0xDC00);
                            }
                            out.push(char::from_u32(n).ok_or_else(|| self.fail("bad \\u escape"))?);
                        }
                        _ => return Err(self.fail("unknown escape")),
                    }
                }
                c if (c as u32) < 0x20 => return Err(self.fail("control character in string")),
                c => out.push(c),
            }
        }
    }
}

pub fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn write(v: &Value, out: &mut String, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("value is nested too deeply for JSON".into());
    }
    match v {
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) if f.is_finite() => out.push_str(&format!("{:?}", f)),
        Value::Float(_) => return Err("JSON has no NaN or infinity".into()),
        Value::Str(s) => quote(s, out),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Unit => out.push_str("null"),
        Value::List(xs) => seq(xs.iter(), out, depth)?,
        Value::Set(s) => {
            let xs: Vec<Value> = s.iter().map(key_value).collect();
            seq(xs.iter(), out, depth)?
        }
        Value::Ctor { name, fields } if **name == *crate::parser::tuple_name(fields.len()) => seq(fields.iter(), out, depth)?,
        Value::Map(m) => {
            out.push('{');
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                match k {
                    MapKey::Str(s) => quote(s, out),
                    MapKey::Int(n) => quote(&n.to_string(), out),
                    MapKey::Bool(b) => quote(&b.to_string(), out),
                    MapKey::Tuple(..) => return Err("a tuple cannot be a JSON key".into()),
                }
                out.push(':');
                write(v, out, depth + 1)?;
            }
            out.push('}');
        }
        other => return Err(format!("cannot turn {} into JSON", type_name(other))),
    }
    Ok(())
}

fn seq<'a>(xs: impl Iterator<Item = &'a Value>, out: &mut String, depth: usize) -> Result<(), String> {
    out.push('[');
    for (i, x) in xs.enumerate() {
        if i > 0 {
            out.push(',');
        }
        write(x, out, depth + 1)?;
    }
    out.push(']');
    Ok(())
}

pub fn key_value(k: &MapKey) -> Value {
    match k {
        MapKey::Bool(b) => Value::Bool(*b),
        MapKey::Int(i) => Value::Int(*i),
        MapKey::Str(s) => Value::Str(s.clone()),
        MapKey::Tuple(n, ks) => Value::Ctor { name: Rc::from(n.as_str()), fields: Rc::new(ks.iter().map(key_value).collect()) },
    }
}
