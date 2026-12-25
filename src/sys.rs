use crate::interp::{list, rt, type_name, values_equal, MapKey, Value, R};
use crate::ast::Span;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub static SANDBOX: AtomicBool = AtomicBool::new(false);
pub static SCRIPT_ARGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

const MAX_BYTES: u64 = 50_000_000;
const MAX_CELLS: usize = 10_000_000;

pub const NAMES: &[&str] = &[
    "read_file", "write_file", "append_file", "file_exists", "list_dir", "make_dir", "remove_file", "__try",
    "now", "monotonic", "sleep", "format_time", "seed", "random", "randint", "shuffle", "choice",
    "gamma", "lgamma", "erf", "erfc", "regex_match", "regex_find_all", "regex_groups", "regex_replace",
    "regex_split", "json_parse", "json_stringify", "is_null", "args", "env", "exit", "run_process",
    "http_get", "http_post", "dot", "transpose", "matmul", "solve", "inverse", "det", "identity", "zeros",
    "linspace", "mean", "variance", "stdev", "norm", "lines", "words", "assert_eq",
];

const GUARDED: &[&str] = &[
    "read_file", "write_file", "append_file", "file_exists", "list_dir", "make_dir", "remove_file", "env",
    "run_process", "http_get", "http_post",
];

thread_local! {
    static RNG: Cell<u64> = Cell::new(0);
    static START: Instant = Instant::now();
    static REGEXES: RefCell<HashMap<String, regex::Regex>> = RefCell::new(HashMap::new());
}

pub fn call(name: &str, args: &[Value], span: Span) -> Option<R<Value>> {
    if !NAMES.contains(&name) {
        return None;
    }
    if name == "__try" {
        let inner = match args.first() {
            Some(Value::Str(s)) => s.clone(),
            _ => return Some(rt(span, "internal error: bad __try")),
        };
        let (ctor, v) = match run(&inner, &args[1..]) {
            Ok(v) => ("Ok", v),
            Err(m) => ("Err", Value::Str(m)),
        };
        return Some(Ok(Value::Ctor { name: Rc::from(ctor), fields: Rc::new(vec![v]) }));
    }
    Some(match run(name, args) {
        Ok(v) => Ok(v),
        Err(m) => rt(span, m),
    })
}

fn want(name: &str, args: &[Value], n: usize) -> Result<(), String> {
    if args.len() != n {
        return Err(format!("{} expects {} argument(s), got {}", name, n, args.len()));
    }
    Ok(())
}

fn s<'a>(name: &str, v: &'a Value) -> Result<&'a str, String> {
    match v {
        Value::Str(x) => Ok(x),
        o => Err(format!("{} expects a str, found {}", name, type_name(o))),
    }
}

fn int(name: &str, v: &Value) -> Result<i64, String> {
    match v {
        Value::Int(x) => Ok(*x),
        o => Err(format!("{} expects an int, found {}", name, type_name(o))),
    }
}

fn num(name: &str, v: &Value) -> Result<f64, String> {
    match v {
        Value::Int(x) => Ok(*x as f64),
        Value::Float(x) => Ok(*x),
        o => Err(format!("{} expects a number, found {}", name, type_name(o))),
    }
}

fn arr<'a>(name: &str, v: &'a Value) -> Result<&'a [Value], String> {
    match v {
        Value::List(x) => Ok(x),
        o => Err(format!("{} expects an array, found {}", name, type_name(o))),
    }
}

fn vector(name: &str, v: &Value) -> Result<Vec<f64>, String> {
    arr(name, v)?.iter().map(|x| num(name, x)).collect()
}

fn matrix(name: &str, v: &Value) -> Result<Vec<Vec<f64>>, String> {
    let m: Vec<Vec<f64>> = arr(name, v)?.iter().map(|r| vector(name, r)).collect::<Result<_, _>>()?;
    if m.is_empty() || m[0].is_empty() || m.iter().any(|r| r.len() != m[0].len()) {
        return Err(format!("{} needs a non-empty rectangular matrix", name));
    }
    Ok(m)
}

fn floats(v: Vec<f64>) -> Value {
    list(v.into_iter().map(Value::Float).collect())
}

fn rows(m: Vec<Vec<f64>>) -> Value {
    list(m.into_iter().map(floats).collect())
}

fn strs<'a>(it: impl Iterator<Item = &'a str>) -> Value {
    list(it.map(|x| Value::Str(x.to_string())).collect())
}

fn next_u64() -> u64 {
    RNG.with(|r| {
        let mut x = r.get();
        if x == 0 {
            x = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
        }
        x = x.wrapping_add(0x9E3779B97F4A7C15);
        r.set(x);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    })
}

fn below(n: u64) -> u64 {
    let zone = u64::MAX - u64::MAX % n;
    loop {
        let x = next_u64();
        if x < zone {
            return x % n;
        }
    }
}

fn lgamma(x: f64) -> f64 {
    const C: [f64; 9] = [
        0.99999999999980993, 676.5203681218851, -1259.1392167224028, 771.32342877765313, -176.61502916214059,
        12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7,
    ];
    if x < 0.5 {
        let pi = std::f64::consts::PI;
        return (pi / (pi * x).sin().abs()).ln() - lgamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = C[0];
    for (i, c) in C.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    let t = x + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

fn gamma(x: f64) -> Result<f64, String> {
    if x <= 0.0 && x == x.floor() {
        return Err("gamma is undefined at zero and negative whole numbers".into());
    }
    if x == x.floor() && x <= 23.0 {
        return Ok((1..x as u64).map(|i| i as f64).product());
    }
    if x < 0.5 {
        let pi = std::f64::consts::PI;
        return Ok(pi / ((pi * x).sin() * gamma(1.0 - x)?));
    }
    Ok(lgamma(x).exp())
}

fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x < 2.0 {
        let (mut term, mut sum) = (x, x);
        for n in 1..60 {
            term *= -x * x / n as f64;
            sum += term / (2 * n + 1) as f64;
        }
        return 1.0 - sum * 2.0 / std::f64::consts::PI.sqrt();
    }
    let mut f = 0.0;
    for n in (1..=80).rev() {
        f = (n as f64 / 2.0) / (x + f);
    }
    (-x * x).exp() / ((x + f) * std::f64::consts::PI.sqrt())
}

pub fn utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let t = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, t / 3600, t / 60 % 60, t % 60)
}

fn regex_for(pat: &str) -> Result<regex::Regex, String> {
    REGEXES.with(|c| {
        if let Some(r) = c.borrow().get(pat) {
            return Ok(r.clone());
        }
        let r = regex::Regex::new(pat).map_err(|e| format!("bad regular expression: {}", e))?;
        let mut c = c.borrow_mut();
        if c.len() > 256 {
            c.clear();
        }
        c.insert(pat.to_string(), r.clone());
        Ok(r)
    })
}

fn read_text(path: &str) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("cannot read {}: {}", path, e))?;
    let mut out = String::new();
    f.take(MAX_BYTES + 1).read_to_string(&mut out).map_err(|e| format!("cannot read {}: {}", path, e))?;
    if out.len() as u64 > MAX_BYTES {
        return Err(format!("{} is larger than {} bytes", path, MAX_BYTES));
    }
    Ok(out)
}

fn http(url: &str, body: Option<(&str, &str)>) -> Result<String, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("the URL must start with http:// or https://".into());
    }
    let mut c = Command::new("curl");
    c.args(["-sS", "-L", "--fail", "--max-time", "30", "--max-filesize", "50000000", "--proto", "=http,https", "--proto-redir", "=http,https"]);
    if let Some((_, kind)) = body {
        if kind.contains(['\r', '\n']) {
            return Err("the content type must be a single line".into());
        }
        c.arg("-H").arg(format!("Content-Type: {}", kind)).arg("--data-binary").arg("@-");
    }
    c.arg("--").arg(url);
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("cannot start curl (it is needed for HTTP): {}", e))?;
    let input = body.map(|b| b.0.to_string()).unwrap_or_default();
    let mut stdin = child.stdin.take().ok_or("cannot write to curl")?;
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(format!("HTTP request failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn eliminate(mut a: Vec<Vec<f64>>, mut b: Vec<Vec<f64>>) -> (f64, Option<Vec<Vec<f64>>>) {
    let n = a.len();
    let mut det = 1.0;
    let scale = a.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
    for col in 0..n {
        let p = (col..n).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs())).unwrap_or(col);
        if a[p][col].abs() <= scale * n as f64 * f64::EPSILON {
            return (0.0, None);
        }
        if p != col {
            a.swap(p, col);
            b.swap(p, col);
            det = -det;
        }
        let pivot = a[col][col];
        det *= pivot;
        for x in a[col].iter_mut() {
            *x /= pivot;
        }
        for x in b[col].iter_mut() {
            *x /= pivot;
        }
        for r in 0..n {
            let f = a[r][col];
            if r != col && f != 0.0 {
                for k in 0..n {
                    a[r][k] -= f * a[col][k];
                }
                for k in 0..b[r].len() {
                    b[r][k] -= f * b[col][k];
                }
            }
        }
    }
    (det, Some(b))
}

fn square(name: &str, v: &Value) -> Result<Vec<Vec<f64>>, String> {
    let m = matrix(name, v)?;
    if m.len() != m[0].len() {
        return Err(format!("{} needs a square matrix", name));
    }
    Ok(m)
}

fn eye(n: usize) -> Vec<Vec<f64>> {
    (0..n).map(|i| (0..n).map(|j| if i == j { 1.0 } else { 0.0 }).collect()).collect()
}

fn size(name: &str, v: &Value) -> Result<usize, String> {
    let n = int(name, v)?;
    if n < 0 || n as u64 > MAX_CELLS as u64 {
        return Err(format!("{} needs a size from 0 to {}", name, MAX_CELLS));
    }
    Ok(n as usize)
}

fn each(v: &Value, f: &dyn Fn(f64) -> Result<f64, String>, name: &str) -> Result<Value, String> {
    match v {
        Value::List(xs) => Ok(list(xs.iter().map(|x| each(x, f, name)).collect::<Result<_, _>>()?)),
        o => Ok(Value::Float(f(num(name, o)?)?)),
    }
}

fn run(name: &str, a: &[Value]) -> Result<Value, String> {
    if SANDBOX.load(Ordering::Relaxed) && GUARDED.contains(&name) {
        return Err(format!("{} is not allowed in sandbox mode", name));
    }
    let one = |x: f64| Ok(Value::Float(x));
    Ok(match name {
        "read_file" => {
            want(name, a, 1)?;
            Value::Str(read_text(s(name, &a[0])?)?)
        }
        "write_file" | "append_file" => {
            want(name, a, 2)?;
            let (p, t) = (s(name, &a[0])?, s(name, &a[1])?);
            let mut o = std::fs::OpenOptions::new();
            o.create(true);
            if name == "append_file" {
                o.append(true);
            } else {
                o.write(true).truncate(true);
            }
            o.open(p).and_then(|mut f| f.write_all(t.as_bytes())).map_err(|e| format!("cannot write {}: {}", p, e))?;
            Value::Unit
        }
        "file_exists" => {
            want(name, a, 1)?;
            Value::Bool(std::path::Path::new(s(name, &a[0])?).exists())
        }
        "list_dir" => {
            want(name, a, 1)?;
            let p = s(name, &a[0])?;
            let mut names = Vec::new();
            for e in std::fs::read_dir(p).map_err(|e| format!("cannot list {}: {}", p, e))? {
                names.push(e.map_err(|e| e.to_string())?.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            list(names.into_iter().map(Value::Str).collect())
        }
        "make_dir" => {
            want(name, a, 1)?;
            let p = s(name, &a[0])?;
            std::fs::create_dir_all(p).map_err(|e| format!("cannot create {}: {}", p, e))?;
            Value::Unit
        }
        "remove_file" => {
            want(name, a, 1)?;
            let p = s(name, &a[0])?;
            std::fs::remove_file(p).map_err(|e| format!("cannot remove {}: {}", p, e))?;
            Value::Unit
        }
        "now" => {
            want(name, a, 0)?;
            Value::Float(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs_f64())
        }
        "monotonic" => {
            want(name, a, 0)?;
            Value::Float(START.with(|t| t.elapsed().as_secs_f64()))
        }
        "sleep" => {
            want(name, a, 1)?;
            let t = num(name, &a[0])?;
            if !(0.0..=86_400.0).contains(&t) {
                return Err("sleep needs 0 to 86400 seconds".into());
            }
            std::thread::sleep(std::time::Duration::from_secs_f64(t));
            Value::Unit
        }
        "format_time" => {
            want(name, a, 1)?;
            let t = num(name, &a[0])?;
            if !(-62_000_000_000.0..=250_000_000_000.0).contains(&t) {
                return Err("format_time: the time is out of range".into());
            }
            Value::Str(utc(t.floor() as i64))
        }
        "seed" => {
            want(name, a, 1)?;
            let n = int(name, &a[0])? as u64;
            RNG.with(|r| r.set(n.wrapping_mul(2).wrapping_add(1)));
            Value::Unit
        }
        "random" => {
            want(name, a, 0)?;
            Value::Float((next_u64() >> 11) as f64 / (1u64 << 53) as f64)
        }
        "randint" => {
            want(name, a, 2)?;
            let (lo, hi) = (int(name, &a[0])?, int(name, &a[1])?);
            if lo > hi {
                return Err("randint needs lo <= hi".into());
            }
            let span = hi.wrapping_sub(lo) as u64;
            let off = if span == u64::MAX { next_u64() } else { below(span + 1) };
            Value::Int(lo.wrapping_add(off as i64))
        }
        "shuffle" => {
            want(name, a, 1)?;
            let mut v = arr(name, &a[0])?.to_vec();
            for i in (1..v.len()).rev() {
                v.swap(i, below(i as u64 + 1) as usize);
            }
            list(v)
        }
        "choice" => {
            want(name, a, 1)?;
            let v = arr(name, &a[0])?;
            if v.is_empty() {
                return Err("choice needs a non-empty array".into());
            }
            v[below(v.len() as u64) as usize].clone()
        }
        "gamma" => {
            want(name, a, 1)?;
            each(&a[0], &gamma, name)?
        }
        "lgamma" => {
            want(name, a, 1)?;
            each(&a[0], &|x| if x <= 0.0 && x == x.floor() { Err("lgamma is undefined here".into()) } else { Ok(lgamma(x)) }, name)?
        }
        "erf" => {
            want(name, a, 1)?;
            each(&a[0], &|x| Ok(if x < 0.0 { erfc(-x) - 1.0 } else { 1.0 - erfc(x) }), name)?
        }
        "erfc" => {
            want(name, a, 1)?;
            each(&a[0], &|x| Ok(erfc(x)), name)?
        }
        "regex_match" => {
            want(name, a, 2)?;
            Value::Bool(regex_for(s(name, &a[1])?)?.is_match(s(name, &a[0])?))
        }
        "regex_find_all" => {
            want(name, a, 2)?;
            strs(regex_for(s(name, &a[1])?)?.find_iter(s(name, &a[0])?).map(|m| m.as_str()))
        }
        "regex_groups" => {
            want(name, a, 2)?;
            match regex_for(s(name, &a[1])?)?.captures(s(name, &a[0])?) {
                Some(c) => strs(c.iter().map(|g| g.map(|m| m.as_str()).unwrap_or(""))),
                None => list(Vec::new()),
            }
        }
        "regex_replace" => {
            want(name, a, 3)?;
            Value::Str(regex_for(s(name, &a[1])?)?.replace_all(s(name, &a[0])?, s(name, &a[2])?).into_owned())
        }
        "regex_split" => {
            want(name, a, 2)?;
            strs(regex_for(s(name, &a[1])?)?.split(s(name, &a[0])?))
        }
        "lines" => {
            want(name, a, 1)?;
            strs(s(name, &a[0])?.lines())
        }
        "words" => {
            want(name, a, 1)?;
            strs(s(name, &a[0])?.split_whitespace())
        }
        "json_parse" => {
            want(name, a, 1)?;
            crate::json::parse(s(name, &a[0])?)?
        }
        "json_stringify" => {
            want(name, a, 1)?;
            let mut o = String::new();
            crate::json::write(&a[0], &mut o, 0)?;
            Value::Str(o)
        }
        "is_null" => {
            want(name, a, 1)?;
            Value::Bool(matches!(a[0], Value::Unit))
        }
        "args" => {
            want(name, a, 0)?;
            strs(SCRIPT_ARGS.lock().map_err(|e| e.to_string())?.iter().map(String::as_str))
        }
        "env" => {
            want(name, a, 1)?;
            Value::Str(std::env::var(s(name, &a[0])?).unwrap_or_default())
        }
        "exit" => {
            want(name, a, 1)?;
            let code = int(name, &a[0])?;
            if !(0..=255).contains(&code) {
                return Err("exit needs a code from 0 to 255".into());
            }
            let _ = std::io::stdout().flush();
            std::process::exit(code as i32)
        }
        "run_process" => {
            want(name, a, 2)?;
            let cmd = s(name, &a[0])?;
            let argv: Vec<&str> = arr(name, &a[1])?.iter().map(|x| s(name, x)).collect::<Result<_, _>>()?;
            let o = Command::new(cmd).args(argv).output().map_err(|e| format!("cannot run {}: {}", cmd, e))?;
            let mut m = std::collections::BTreeMap::new();
            m.insert(MapKey::Str("code".into()), Value::Int(o.status.code().unwrap_or(-1) as i64));
            m.insert(MapKey::Str("stdout".into()), Value::Str(String::from_utf8_lossy(&o.stdout).into_owned()));
            m.insert(MapKey::Str("stderr".into()), Value::Str(String::from_utf8_lossy(&o.stderr).into_owned()));
            Value::Map(Rc::new(m))
        }
        "http_get" => {
            want(name, a, 1)?;
            Value::Str(http(s(name, &a[0])?, None)?)
        }
        "http_post" => {
            want(name, a, 3)?;
            Value::Str(http(s(name, &a[0])?, Some((s(name, &a[1])?, s(name, &a[2])?)))?)
        }
        "dot" => {
            want(name, a, 2)?;
            let (x, y) = (vector(name, &a[0])?, vector(name, &a[1])?);
            if x.len() != y.len() {
                return Err(format!("dot needs equal lengths, got {} and {}", x.len(), y.len()));
            }
            Value::Float(x.iter().zip(&y).map(|(p, q)| p * q).sum())
        }
        "transpose" => {
            want(name, a, 1)?;
            let m = matrix(name, &a[0])?;
            rows((0..m[0].len()).map(|j| m.iter().map(|r| r[j]).collect()).collect())
        }
        "matmul" => {
            want(name, a, 2)?;
            let (x, y) = (matrix(name, &a[0])?, matrix(name, &a[1])?);
            if x[0].len() != y.len() {
                return Err(format!("matmul shapes do not fit: {}x{} and {}x{}", x.len(), x[0].len(), y.len(), y[0].len()));
            }
            if x.len().saturating_mul(y[0].len()) > MAX_CELLS {
                return Err("matmul result is too large".into());
            }
            let mut out = vec![vec![0.0; y[0].len()]; x.len()];
            for (i, r) in x.iter().enumerate() {
                for (k, &v) in r.iter().enumerate() {
                    for (j, o) in out[i].iter_mut().enumerate() {
                        *o += v * y[k][j];
                    }
                }
            }
            rows(out)
        }
        "solve" => {
            want(name, a, 2)?;
            let m = square(name, &a[0])?;
            let b = vector(name, &a[1])?;
            if b.len() != m.len() {
                return Err("solve needs one right-hand value per row".into());
            }
            match eliminate(m, b.into_iter().map(|x| vec![x]).collect()).1 {
                Some(x) => floats(x.into_iter().map(|r| r[0]).collect()),
                None => return Err("solve: the matrix is singular".into()),
            }
        }
        "inverse" => {
            want(name, a, 1)?;
            let m = square(name, &a[0])?;
            let n = m.len();
            match eliminate(m, eye(n)).1 {
                Some(x) => rows(x),
                None => return Err("inverse: the matrix is singular".into()),
            }
        }
        "det" => {
            want(name, a, 1)?;
            let m = square(name, &a[0])?;
            let n = m.len();
            return one(eliminate(m, vec![Vec::new(); n]).0);
        }
        "identity" => {
            want(name, a, 1)?;
            let n = size(name, &a[0])?;
            if n.saturating_mul(n) > MAX_CELLS {
                return Err("identity is too large".into());
            }
            rows(eye(n))
        }
        "zeros" => {
            want(name, a, 1)?;
            floats(vec![0.0; size(name, &a[0])?])
        }
        "linspace" => {
            want(name, a, 3)?;
            let (lo, hi, n) = (num(name, &a[0])?, num(name, &a[1])?, size(name, &a[2])?);
            floats((0..n).map(|i| if n == 1 { lo } else if i == n - 1 { hi } else { lo + (hi - lo) * i as f64 / (n - 1) as f64 }).collect())
        }
        "mean" | "variance" | "stdev" => {
            want(name, a, 1)?;
            let v = vector(name, &a[0])?;
            let need = if name == "mean" { 1 } else { 2 };
            if v.len() < need {
                return Err(format!("{} needs at least {} value(s)", name, need));
            }
            let m = v.iter().sum::<f64>() / v.len() as f64;
            if name == "mean" {
                return one(m);
            }
            let var = v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (v.len() - 1) as f64;
            return one(if name == "stdev" { var.sqrt() } else { var });
        }
        "norm" => {
            want(name, a, 1)?;
            return one(vector(name, &a[0])?.into_iter().fold(0.0, f64::hypot));
        }
        "assert_eq" => {
            want(name, a, 2)?;
            if !values_equal(&a[0], &a[1]) {
                return Err(format!("assert_eq failed: left is {}, right is {}", a[0].display(), a[1].display()));
            }
            Value::Unit
        }
        _ => return Err(format!("unknown builtin '{}'", name)),
    })
}
