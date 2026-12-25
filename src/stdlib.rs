use crate::ast::Span;
use crate::interp::{as_bool, as_f64, list, map_scalar, rt, type_name, values_equal, Host, MapKey, Value, R};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const MAX_STR: usize = 50_000_000;

pub const MATH_UNARY: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "ln", "log10", "log2",
];

fn arity(name: &str, n: usize, lo: usize, hi: usize, span: Span) -> R<()> {
    if n < lo || n > hi {
        let want = if lo == hi { format!("{}", lo) } else { format!("{} to {}", lo, hi) };
        return rt(span, format!("{} expects {} argument(s), got {}", name, want, n));
    }
    Ok(())
}

pub struct Spec {
    fill: char,
    align: Option<char>,
    plus: bool,
    zero: bool,
    width: usize,
    prec: Option<usize>,
    ty: Option<char>,
}

pub fn parse_spec(s: &str) -> Result<Spec, String> {
    let c: Vec<char> = s.chars().collect();
    let mut sp = Spec { fill: ' ', align: None, plus: false, zero: false, width: 0, prec: None, ty: None };
    let mut i = 0;
    if c.len() >= 2 && "<>^".contains(c[1]) {
        sp.fill = c[0];
        sp.align = Some(c[1]);
        i = 2;
    } else if !c.is_empty() && "<>^".contains(c[0]) {
        sp.align = Some(c[0]);
        i = 1;
    }
    if i < c.len() && c[i] == '+' {
        sp.plus = true;
        i += 1;
    }
    if i < c.len() && c[i] == '0' {
        sp.zero = true;
        i += 1;
    }
    let mut w = String::new();
    while i < c.len() && c[i].is_ascii_digit() {
        w.push(c[i]);
        i += 1;
    }
    if !w.is_empty() {
        sp.width = w.parse::<usize>().map_err(|_| "the width is too large".to_string())?;
        if sp.width > 10_000 {
            return Err("the width is too large (at most 10000)".to_string());
        }
    }
    if i < c.len() && c[i] == '.' {
        i += 1;
        let mut p = String::new();
        while i < c.len() && c[i].is_ascii_digit() {
            p.push(c[i]);
            i += 1;
        }
        if p.is_empty() {
            return Err("expected digits after '.'".to_string());
        }
        let pv = p.parse::<usize>().map_err(|_| "the precision is too large".to_string())?;
        if pv > 400 {
            return Err("the precision is too large (at most 400)".to_string());
        }
        sp.prec = Some(pv);
    }
    if i < c.len() {
        if "dfexXbos%".contains(c[i]) {
            sp.ty = Some(c[i]);
            i += 1;
        }
    }
    if i < c.len() {
        return Err(format!("unexpected '{}'", c[i]));
    }
    Ok(sp)
}

pub fn check_spec(s: &str) -> Result<(), String> {
    parse_spec(s).map(|_| ())
}

fn pad(body: String, sp: &Spec, numeric: bool) -> String {
    let len = body.chars().count();
    if len >= sp.width {
        return body;
    }
    let fill = sp.width - len;
    if sp.zero && numeric && sp.align.is_none() {
        let (sign, digits) = match body.chars().next() {
            Some(c) if c == '-' || c == '+' => (c.to_string(), body[1..].to_string()),
            _ => (String::new(), body.clone()),
        };
        return format!("{}{}{}", sign, "0".repeat(fill), digits);
    }
    let align = sp.align.unwrap_or(if numeric { '>' } else { '<' });
    let f = |n: usize| sp.fill.to_string().repeat(n);
    match align {
        '<' => format!("{}{}", body, f(fill)),
        '>' => format!("{}{}", f(fill), body),
        _ => format!("{}{}{}", f(fill / 2), body, f(fill - fill / 2)),
    }
}

pub fn format_value(v: &Value, sp: &Spec) -> Result<String, String> {
    let numeric_value = matches!(v, Value::Int(_) | Value::Float(_));
    let as_float = |v: &Value, what: char| -> Result<f64, String> {
        as_f64(v).ok_or_else(|| format!("format '{}' needs a number, found {}", what, type_name(v)))
    };
    let (body, numeric) = match sp.ty {
        None => match (v, sp.prec) {
            (Value::Float(f), Some(p)) => (format!("{:.*}", p, f), true),
            (Value::Str(s), Some(p)) => (s.chars().take(p).collect::<String>(), false),
            (_, Some(_)) => return Err(format!("a precision needs a float or a str, found {}", type_name(v))),
            _ => (v.display(), numeric_value),
        },
        Some('s') => (v.display(), false),
        Some('d') => match v {
            Value::Int(i) => (i.to_string(), true),
            other => return Err(format!("format 'd' needs an int, found {}", type_name(other))),
        },
        Some('f') => {
            let f = as_float(v, 'f')?;
            (format!("{:.*}", sp.prec.unwrap_or(6), f), true)
        }
        Some('e') => {
            let f = as_float(v, 'e')?;
            (match sp.prec {
                Some(p) => format!("{:.*e}", p, f),
                None => format!("{:e}", f),
            }, true)
        }
        Some('%') => {
            let f = as_float(v, '%')?;
            (format!("{:.*}%", sp.prec.unwrap_or(0), f * 100.0), true)
        }
        Some(t @ ('x' | 'X' | 'o' | 'b')) => match v {
            Value::Int(i) => {
                let m = i.unsigned_abs();
                let digits = match t {
                    'x' => format!("{:x}", m),
                    'X' => format!("{:X}", m),
                    'o' => format!("{:o}", m),
                    _ => format!("{:b}", m),
                };
                (if *i < 0 { format!("-{}", digits) } else { digits }, true)
            }
            other => return Err(format!("format '{}' needs an int, found {}", t, type_name(other))),
        },
        Some(_) => unreachable!(),
    };
    let body = if sp.plus && numeric && !body.starts_with('-') { format!("+{}", body) } else { body };
    Ok(pad(body, sp, numeric))
}

pub fn unary_float(name: &str, x: f64) -> Result<f64, String> {
    match name {
        "sin" => Ok(x.sin()),
        "cos" => Ok(x.cos()),
        "tan" => Ok(x.tan()),
        "atan" => Ok(x.atan()),
        "sinh" => Ok(x.sinh()),
        "cosh" => Ok(x.cosh()),
        "tanh" => Ok(x.tanh()),
        "exp" => Ok(x.exp()),
        "asin" | "acos" => {
            if (-1.0..=1.0).contains(&x) {
                Ok(if name == "asin" { x.asin() } else { x.acos() })
            } else {
                Err(format!("{} needs a value between -1 and 1", name))
            }
        }
        "ln" | "log10" | "log2" => {
            if x > 0.0 {
                Ok(match name {
                    "ln" => x.ln(),
                    "log10" => x.log10(),
                    _ => x.log2(),
                })
            } else {
                Err(format!("{} of a non-positive number", name))
            }
        }
        _ => Err(format!("unknown math function '{}'", name)),
    }
}

fn str_arg<'a>(name: &str, v: &'a Value, what: &str, span: Span) -> R<&'a str> {
    match v {
        Value::Str(s) => Ok(s.as_str()),
        other => rt(span, format!("{} expects {} to be a str, found {}", name, what, type_name(other))),
    }
}

fn int_arg(name: &str, v: &Value, what: &str, span: Span) -> R<i64> {
    match v {
        Value::Int(i) => Ok(*i),
        other => rt(span, format!("{} expects {} to be an int, found {}", name, what, type_name(other))),
    }
}

fn num_arg(name: &str, v: &Value, span: Span) -> R<f64> {
    match as_f64(v) {
        Some(f) => Ok(f),
        None => rt(span, format!("{} expects a number, found {}", name, type_name(v))),
    }
}

fn char_range(name: &str, len: usize, a: i64, b: i64, span: Span) -> R<(usize, usize)> {
    if a < 0 || b < a || b as i128 > len as i128 {
        return rt(span, format!("{} {}..{} is out of range for length {}", name, a, b, len));
    }
    Ok((a as usize, b as usize))
}

pub fn call(host: &mut dyn Host, name: &str, args: Vec<Value>, span: Span) -> Option<R<Value>> {
    let name = if name == "__slice" { "slice" } else { name };
    let n = args.len();
    let r: R<Value> = match name {
        _ if MATH_UNARY.contains(&name) => (|| {
            arity(name, n, 1, 1, span)?;
            map_scalar(args[0].clone(), &|x| match as_f64(&x) {
                Some(f) => match unary_float(name, f) {
                    Ok(r) => Ok(Value::Float(r)),
                    Err(m) => rt(span, m),
                },
                None => rt(span, format!("{} expects a number, found {}", name, type_name(&x))),
            })
        })(),
        "atan2" | "hypot" => (|| {
            arity(name, n, 2, 2, span)?;
            let a = num_arg(name, &args[0], span)?;
            let b = num_arg(name, &args[1], span)?;
            Ok(Value::Float(if name == "atan2" { a.atan2(b) } else { a.hypot(b) }))
        })(),
        "trunc" => (|| {
            arity(name, n, 1, 1, span)?;
            map_scalar(args[0].clone(), &|x| match &x {
                Value::Int(_) => Ok(x.clone()),
                Value::Float(f) if f.is_finite() => Ok(Value::Int(f.trunc() as i64)),
                Value::Float(_) => rt(span, "cannot round float"),
                other => rt(span, format!("trunc expects a number, found {}", type_name(other))),
            })
        })(),
        "sign" => (|| {
            arity(name, n, 1, 1, span)?;
            map_scalar(args[0].clone(), &|x| match &x {
                Value::Int(i) => Ok(Value::Int(i.signum())),
                Value::Float(f) if f.is_nan() => rt(span, "sign needs a number that is not NaN"),
                Value::Float(f) => Ok(Value::Int(if *f > 0.0 { 1 } else if *f < 0.0 { -1 } else { 0 })),
                other => rt(span, format!("sign expects a number, found {}", type_name(other))),
            })
        })(),
        "clamp" => (|| {
            arity(name, n, 3, 3, span)?;
            if let (Value::Int(x), Value::Int(lo), Value::Int(hi)) = (&args[0], &args[1], &args[2]) {
                if lo > hi {
                    return rt(span, "clamp needs lo <= hi");
                }
                return Ok(Value::Int(*x.max(lo).min(hi)));
            }
            let x = num_arg(name, &args[0], span)?;
            let lo = num_arg(name, &args[1], span)?;
            let hi = num_arg(name, &args[2], span)?;
            if x.is_nan() || lo.is_nan() || hi.is_nan() {
                return rt(span, "clamp needs values that can be compared");
            }
            if lo > hi {
                return rt(span, "clamp needs lo <= hi");
            }
            Ok(Value::Float(if x < lo { lo } else if x > hi { hi } else { x }))
        })(),
        "upper" | "lower" | "trim" => (|| {
            arity(name, n, 1, 1, span)?;
            let s = str_arg(name, &args[0], "its argument", span)?;
            Ok(Value::Str(match name {
                "upper" => s.to_uppercase(),
                "lower" => s.to_lowercase(),
                _ => s.trim().to_string(),
            }))
        })(),
        "split" => (|| {
            arity(name, n, 2, 2, span)?;
            let s = str_arg(name, &args[0], "the first argument", span)?;
            let sep = str_arg(name, &args[1], "the separator", span)?;
            if sep.is_empty() {
                return rt(span, "split needs a non-empty separator");
            }
            Ok(list(s.split(sep).map(|p| Value::Str(p.to_string())).collect()))
        })(),
        "join" => (|| {
            arity(name, n, 2, 2, span)?;
            let sep = str_arg(name, &args[1], "the separator", span)?;
            match &args[0] {
                Value::List(xs) => {
                    let mut parts: Vec<&str> = Vec::with_capacity(xs.len());
                    for x in xs.iter() {
                        match x {
                            Value::Str(s) => parts.push(s.as_str()),
                            other => return rt(span, format!("join expects an array of str, found {} inside", type_name(other))),
                        }
                    }
                    Ok(Value::Str(parts.join(sep)))
                }
                other => rt(span, format!("join expects an array first, found {}", type_name(other))),
            }
        })(),
        "replace" => (|| {
            arity(name, n, 3, 3, span)?;
            let s = str_arg(name, &args[0], "the first argument", span)?;
            let from = str_arg(name, &args[1], "the second argument", span)?;
            let to = str_arg(name, &args[2], "the third argument", span)?;
            if from.is_empty() {
                return rt(span, "replace needs a non-empty text to look for");
            }
            Ok(Value::Str(s.replace(from, to)))
        })(),
        "contains" => (|| {
            arity(name, n, 2, 2, span)?;
            match &args[0] {
                Value::Str(s) => {
                    let sub = str_arg(name, &args[1], "the second argument", span)?;
                    Ok(Value::Bool(s.contains(sub)))
                }
                Value::List(xs) => Ok(Value::Bool(xs.iter().any(|x| values_equal(x, &args[1])))),
                other => rt(span, format!("contains expects a str or an array first, found {}", type_name(other))),
            }
        })(),
        "starts_with" | "ends_with" => (|| {
            arity(name, n, 2, 2, span)?;
            let s = str_arg(name, &args[0], "the first argument", span)?;
            let t = str_arg(name, &args[1], "the second argument", span)?;
            Ok(Value::Bool(if name == "starts_with" { s.starts_with(t) } else { s.ends_with(t) }))
        })(),
        "find" => (|| {
            arity(name, n, 2, 2, span)?;
            let s = str_arg(name, &args[0], "the first argument", span)?;
            let t = str_arg(name, &args[1], "the second argument", span)?;
            Ok(Value::Int(match s.find(t) {
                Some(b) => s[..b].chars().count() as i64,
                None => -1,
            }))
        })(),
        "repeat" => (|| {
            arity(name, n, 2, 2, span)?;
            let s = str_arg(name, &args[0], "the first argument", span)?;
            let k = int_arg(name, &args[1], "the count", span)?;
            if k < 0 {
                return rt(span, "repeat needs a count of at least 0");
            }
            if (s.chars().count() as u128) * (k as u128) > MAX_STR as u128 {
                return rt(span, "repeat would make a string that is too large");
            }
            Ok(Value::Str(s.repeat(k as usize)))
        })(),
        "chars" => (|| {
            arity(name, n, 1, 1, span)?;
            let s = str_arg(name, &args[0], "its argument", span)?;
            Ok(list(s.chars().map(|c| Value::Str(c.to_string())).collect()))
        })(),
        "parse_int" => (|| {
            arity(name, n, 1, 1, span)?;
            let s = str_arg(name, &args[0], "its argument", span)?;
            match s.trim().parse::<i64>() {
                Ok(i) => Ok(Value::Int(i)),
                Err(_) => rt(span, format!("cannot parse {:?} as an int", s)),
            }
        })(),
        "parse_float" => (|| {
            arity(name, n, 1, 1, span)?;
            let s = str_arg(name, &args[0], "its argument", span)?;
            match s.trim().parse::<f64>() {
                Ok(f) => Ok(Value::Float(f)),
                Err(_) => rt(span, format!("cannot parse {:?} as a float", s)),
            }
        })(),
        "__map" => (|| {
            let mut m: BTreeMap<MapKey, Value> = BTreeMap::new();
            for pair in args.chunks(2) {
                if pair.len() != 2 {
                    return rt(span, "a map literal needs a value after every key");
                }
                let k = MapKey::from_value(&pair[0]).or_else(|e| rt(span, e))?;
                m.insert(k, pair[1].clone());
            }
            Ok(Value::Map(Rc::new(m)))
        })(),
        "__set" | "set" => (|| {
            let items: Vec<Value> = if name == "set" {
                arity(name, n, 1, 1, span)?;
                match &args[0] {
                    Value::List(xs) => xs.iter().cloned().collect(),
                    other => return rt(span, format!("set expects an array, found {}", type_name(other))),
                }
            } else {
                args.clone()
            };
            let mut s: BTreeSet<MapKey> = BTreeSet::new();
            for v in &items {
                s.insert(MapKey::from_value(v).or_else(|e| rt(span, e))?);
            }
            Ok(Value::Set(Rc::new(s)))
        })(),
        "has" => (|| {
            arity(name, n, 2, 2, span)?;
            match &args[0] {
                Value::Map(m) => Ok(Value::Bool(match MapKey::from_value(&args[1]) {
                    Ok(k) => m.contains_key(&k),
                    Err(_) => false,
                })),
                Value::Set(s) => Ok(Value::Bool(match MapKey::from_value(&args[1]) {
                    Ok(k) => s.contains(&k),
                    Err(_) => false,
                })),
                Value::List(xs) => Ok(Value::Bool(xs.iter().any(|x| values_equal(x, &args[1])))),
                Value::Str(s) => Ok(Value::Bool(s.contains(str_arg(name, &args[1], "the second argument", span)?))),
                other => rt(span, format!("has expects a map, set, array or str first, found {}", type_name(other))),
            }
        })(),
        "keys" | "values" | "items" | "to_list" => (|| {
            arity(name, n, 1, 1, span)?;
            match (name, &args[0]) {
                ("keys", Value::Map(m)) => Ok(list(m.keys().map(|k| k.to_value()).collect())),
                ("values", Value::Map(m)) => Ok(list(m.values().cloned().collect())),
                ("items", Value::Map(m)) => Ok(list(
                    m.iter()
                        .map(|(k, v)| Value::Ctor { name: Rc::from("(tuple2)"), fields: Rc::new(vec![k.to_value(), v.clone()]) })
                        .collect(),
                )),
                ("to_list", Value::Set(s)) => Ok(list(s.iter().map(|k| k.to_value()).collect())),
                (_, other) => rt(span, format!("{} expects a {}, found {}", name, if name == "to_list" { "set" } else { "map" }, type_name(other))),
            }
        })(),
        "remove" => (|| {
            arity(name, n, 2, 2, span)?;
            match &args[0] {
                Value::Map(m) => {
                    let k = MapKey::from_value(&args[1]).or_else(|e| rt(span, e))?;
                    let mut m2: BTreeMap<MapKey, Value> = (**m).clone();
                    m2.remove(&k);
                    Ok(Value::Map(Rc::new(m2)))
                }
                Value::Set(s) => {
                    let k = MapKey::from_value(&args[1]).or_else(|e| rt(span, e))?;
                    let mut s2: BTreeSet<MapKey> = (**s).clone();
                    s2.remove(&k);
                    Ok(Value::Set(Rc::new(s2)))
                }
                other => rt(span, format!("remove expects a map or a set, found {}", type_name(other))),
            }
        })(),
        "put" => (|| {
            arity(name, n, 3, 3, span)?;
            match &args[0] {
                Value::Map(m) => {
                    let k = MapKey::from_value(&args[1]).or_else(|e| rt(span, e))?;
                    let mut m2: BTreeMap<MapKey, Value> = (**m).clone();
                    m2.insert(k, args[2].clone());
                    Ok(Value::Map(Rc::new(m2)))
                }
                other => rt(span, format!("put expects a map, found {}", type_name(other))),
            }
        })(),
        "get_or" => (|| {
            arity(name, n, 3, 3, span)?;
            match &args[0] {
                Value::Map(m) => {
                    let k = MapKey::from_value(&args[1]).or_else(|e| rt(span, e))?;
                    Ok(m.get(&k).cloned().unwrap_or_else(|| args[2].clone()))
                }
                other => rt(span, format!("get_or expects a map, found {}", type_name(other))),
            }
        })(),
        "merge" => (|| {
            arity(name, n, 2, 2, span)?;
            match (&args[0], &args[1]) {
                (Value::Map(a), Value::Map(b)) => {
                    let mut m: BTreeMap<MapKey, Value> = (**a).clone();
                    for (k, v) in b.iter() {
                        m.insert(k.clone(), v.clone());
                    }
                    Ok(Value::Map(Rc::new(m)))
                }
                (a, b) => rt(span, format!("merge expects two maps, found {} and {}", type_name(a), type_name(b))),
            }
        })(),
        "add" => (|| {
            arity(name, n, 2, 2, span)?;
            match &args[0] {
                Value::Set(s) => {
                    let k = MapKey::from_value(&args[1]).or_else(|e| rt(span, e))?;
                    let mut s2: BTreeSet<MapKey> = (**s).clone();
                    s2.insert(k);
                    Ok(Value::Set(Rc::new(s2)))
                }
                other => rt(span, format!("add expects a set, found {}", type_name(other))),
            }
        })(),
        "union" | "intersect" | "difference" => (|| {
            arity(name, n, 2, 2, span)?;
            match (&args[0], &args[1]) {
                (Value::Set(a), Value::Set(b)) => {
                    let r: BTreeSet<MapKey> = match name {
                        "union" => a.union(b).cloned().collect(),
                        "intersect" => a.intersection(b).cloned().collect(),
                        _ => a.difference(b).cloned().collect(),
                    };
                    Ok(Value::Set(Rc::new(r)))
                }
                (a, b) => rt(span, format!("{} expects two sets, found {} and {}", name, type_name(a), type_name(b))),
            }
        })(),
        "__is_kind" => (|| {
            arity(name, n, 2, 2, span)?;
            let want = str_arg(name, &args[1], "the kind", span)?;
            Ok(Value::Bool(match &args[0] {
                Value::Ctor { name: c, .. } => &**c == want,
                other => type_name(other) == want,
            }))
        })(),
        "__kind" => (|| {
            arity(name, n, 1, 1, span)?;
            Ok(Value::Str(type_name(&args[0])))
        })(),
        "__any" => (|| {
            arity(name, n, 1, 1, span)?;
            Ok(args[0].clone())
        })(),
        "__set_field" => (|| {
            arity(name, n, 3, 3, span)?;
            let field = str_arg(name, &args[1], "the field name", span)?;
            match &args[0] {
                Value::Ctor { name: c, fields } => match host.field_pos(c, field) {
                    Some(pos) => {
                        let mut f: Vec<Value> = (**fields).clone();
                        f[pos] = args[2].clone();
                        Ok(Value::Ctor { name: c.clone(), fields: std::rc::Rc::new(f) })
                    }
                    None => rt(span, format!("{} has no field '{}'", c, field)),
                },
                other => rt(span, format!("{} has no field '{}'", type_name(other), field)),
            }
        })(),
        "__set_index" => (|| {
            arity(name, n, 3, 3, span)?;
            match (&args[0], &args[1]) {
                (Value::List(xs), Value::Int(i)) => {
                    if *i < 0 || (*i as usize) >= xs.len() {
                        return rt(span, format!("index {} out of range for array of length {}", i, xs.len()));
                    }
                    let mut v: Vec<Value> = (**xs).clone();
                    v[*i as usize] = args[2].clone();
                    Ok(list(v))
                }
                (Value::Map(m), k) => {
                    let key = MapKey::from_value(k).or_else(|e| rt(span, e))?;
                    let mut m2: BTreeMap<MapKey, Value> = (**m).clone();
                    m2.insert(key, args[2].clone());
                    Ok(Value::Map(Rc::new(m2)))
                }
                (a, b) => rt(span, format!("cannot index {} with {}", type_name(a), type_name(b))),
            }
        })(),
        "panic" => (|| {
            arity(name, n, 1, 1, span)?;
            rt(span, args[0].display())
        })(),
        "__can_int" | "__can_float" => (|| {
            arity(name, n, 1, 1, span)?;
            let s = str_arg(name, &args[0], "its argument", span)?;
            Ok(Value::Bool(if name == "__can_int" { s.trim().parse::<i64>().is_ok() } else { s.trim().parse::<f64>().is_ok() }))
        })(),
        "__is_fail" => (|| {
            arity(name, n, 1, 1, span)?;
            match &args[0] {
                Value::Ctor { name: c, .. } if &**c == "Err" || &**c == "None" => Ok(Value::Bool(true)),
                Value::Ctor { name: c, .. } if &**c == "Ok" || &**c == "Some" => Ok(Value::Bool(false)),
                other => rt(span, format!("'?' needs a Result or an Option, found {}", type_name(other))),
            }
        })(),
        "__payload" => (|| {
            arity(name, n, 1, 1, span)?;
            match &args[0] {
                Value::Ctor { fields, .. } if !fields.is_empty() => Ok(fields[0].clone()),
                other => rt(span, format!("'?' needs a Result or an Option, found {}", type_name(other))),
            }
        })(),
        "__fmt" => (|| {
            arity(name, n, 2, 2, span)?;
            let spec = str_arg(name, &args[1], "the format", span)?;
            let sp = match parse_spec(spec) {
                Ok(s) => s,
                Err(m) => return rt(span, format!("bad format '{}': {}", spec, m)),
            };
            match format_value(&args[0], &sp) {
                Ok(s) => Ok(Value::Str(s)),
                Err(m) => rt(span, m),
            }
        })(),
        "slice" => (|| {
            arity(name, n, 2, 3, span)?;
            let len = match &args[0] {
                Value::List(xs) => xs.len(),
                Value::Str(s) => s.chars().count(),
                other => return rt(span, format!("slice expects an array or str first, found {}", type_name(other))),
            };
            let a = int_arg(name, &args[1], "the start", span)?;
            let b = if n == 3 { int_arg(name, &args[2], "the end", span)? } else { len as i64 };
            let (a, b) = char_range("slice", len, a, b, span)?;
            match &args[0] {
                Value::List(xs) => Ok(list(xs[a..b].to_vec())),
                Value::Str(s) => Ok(Value::Str(s.chars().skip(a).take(b - a).collect())),
                _ => unreachable!(),
            }
        })(),
        "concat" => (|| {
            arity(name, n, 2, 2, span)?;
            match (&args[0], &args[1]) {
                (Value::List(a), Value::List(b)) => {
                    let mut out = Vec::with_capacity(a.len() + b.len());
                    out.extend(a.iter().cloned());
                    out.extend(b.iter().cloned());
                    Ok(list(out))
                }
                (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", a, b))),
                (a, b) => rt(span, format!("concat expects two arrays or two str, found {} and {}", type_name(a), type_name(b))),
            }
        })(),
        "index_of" => (|| {
            arity(name, n, 2, 2, span)?;
            match &args[0] {
                Value::List(xs) => Ok(Value::Int(match xs.iter().position(|x| values_equal(x, &args[1])) {
                    Some(i) => i as i64,
                    None => -1,
                })),
                other => rt(span, format!("index_of expects an array first, found {}", type_name(other))),
            }
        })(),
        "fold" => (|| {
            arity(name, n, 3, 3, span)?;
            let mut it = args.into_iter();
            let (xs, init, f) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
            match xs {
                Value::List(xs) => {
                    let mut acc = init;
                    for x in xs.iter() {
                        acc = host.call(f.clone(), vec![acc, x.clone()], span)?;
                    }
                    Ok(acc)
                }
                other => rt(span, format!("fold expects an array first, found {}", type_name(&other))),
            }
        })(),
        "any" | "all" => (|| {
            arity(name, n, 2, 2, span)?;
            let mut it = args.into_iter();
            let (xs, f) = (it.next().unwrap(), it.next().unwrap());
            match xs {
                Value::List(xs) => {
                    let want_any = name == "any";
                    for x in xs.iter() {
                        let r = host.call(f.clone(), vec![x.clone()], span)?;
                        let b = match as_bool(&r, span) {
                            Ok(b) => b,
                            Err(_) => return rt(span, format!("{} needs a function that returns a bool, got {}", name, type_name(&r))),
                        };
                        if b == want_any {
                            return Ok(Value::Bool(want_any));
                        }
                    }
                    Ok(Value::Bool(!want_any))
                }
                other => rt(span, format!("{} expects an array first, found {}", name, type_name(&other))),
            }
        })(),
        _ => return None,
    };
    Some(r)
}
