use crate::ast::*;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;

const MAX_DEPTH: usize = 10_000;
const MAX_RANGE: usize = 10_000_000;

pub const BUILTINS: &[&str] = &[
    "print", "write", "eprint", "input", "dbg", "assert", "len", "sum", "map", "filter", "range",
    "str", "int", "float", "abs", "min", "max", "sqrt", "pow", "floor", "ceil", "round", "idiv",
    "sort", "reverse", "append", "todo",
    "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "ln", "log10", "log2",
    "atan2", "hypot", "trunc", "sign", "clamp",
    "upper", "lower", "trim", "split", "join", "replace", "contains", "starts_with", "ends_with", "find",
    "repeat", "chars", "parse_int", "parse_float", "slice", "concat", "index_of", "fold", "any", "all",
    "__bind", "__slice", "__fmt", "panic", "__can_int", "__can_float", "__is_fail", "__payload",
    "__set_field", "__set_index",
    "__map", "__set", "set", "has", "keys", "values", "items", "remove", "put", "get_or", "merge", "add", "union",
    "intersect", "difference", "to_list", "__is_kind", "__kind", "__any",
    "read_file", "write_file", "append_file", "file_exists", "list_dir", "make_dir", "remove_file", "__try",
    "now", "monotonic", "sleep", "format_time", "seed", "random", "randint", "shuffle", "choice",
    "gamma", "lgamma", "erf", "erfc", "regex_match", "regex_find_all", "regex_groups", "regex_replace",
    "regex_split", "json_parse", "json_stringify", "is_null", "args", "env", "exit", "run_process",
    "http_get", "http_post", "dot", "transpose", "matmul", "solve", "inverse", "det", "identity", "zeros",
    "linspace", "mean", "variance", "stdev", "norm", "lines", "words", "assert_eq",
];

#[derive(Debug, Clone)]
pub enum Value {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Unit,
    List(Rc<Vec<Value>>),
    Ctor { name: Rc<str>, fields: Rc<Vec<Value>> },
    Func(Rc<str>),
    Closure { func: Rc<str>, bound: Rc<Vec<Value>> },
    Map(Rc<std::collections::BTreeMap<MapKey, Value>>),
    Set(Rc<std::collections::BTreeSet<MapKey>>),
    Builtin(String),
    CtorFn(String),
}

#[derive(Debug)]
pub struct RtError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
}

pub(crate) enum Signal {
    Return(Value),
    Break(Span),
    Continue(Span),
    Fail(RtError),
}

pub(crate) type R<T> = Result<T, Signal>;

pub(crate) fn rt<T>(span: Span, msg: impl Into<String>) -> R<T> {
    Err(Signal::Fail(RtError { msg: msg.into(), line: span.line, col: span.col }))
}

struct CtorInfo {
    fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MapKey {
    Bool(bool),
    Int(i64),
    Str(String),
    Tuple(String, Vec<MapKey>),
}

impl MapKey {
    pub(crate) fn from_value(v: &Value) -> Result<MapKey, String> {
        match v {
            Value::Int(i) => Ok(MapKey::Int(*i)),
            Value::Str(s) => Ok(MapKey::Str(s.clone())),
            Value::Bool(b) => Ok(MapKey::Bool(*b)),
            Value::Ctor { name, fields } if name.starts_with("(tuple") => {
                let mut ks = Vec::with_capacity(fields.len());
                for f in fields.iter() {
                    ks.push(MapKey::from_value(f)?);
                }
                Ok(MapKey::Tuple(name.to_string(), ks))
            }
            other => Err(format!("a key must be an int, a str, a bool or a tuple of those, found {}", type_name(other))),
        }
    }

    pub(crate) fn to_value(&self) -> Value {
        match self {
            MapKey::Int(i) => Value::Int(*i),
            MapKey::Str(s) => Value::Str(s.clone()),
            MapKey::Bool(b) => Value::Bool(*b),
            MapKey::Tuple(n, ks) => Value::Ctor { name: Rc::from(n.as_str()), fields: Rc::new(ks.iter().map(|k| k.to_value()).collect()) },
        }
    }
}

pub(crate) fn loop_items(v: Value) -> Result<Rc<Vec<Value>>, Value> {
    match v {
        Value::List(xs) => Ok(xs),
        Value::Str(s) => Ok(Rc::new(s.chars().map(|c| Value::Str(c.to_string())).collect())),
        Value::Map(m) => Ok(Rc::new(m.keys().map(|k| k.to_value()).collect())),
        Value::Set(s) => Ok(Rc::new(s.iter().map(|k| k.to_value()).collect())),
        other => Err(other),
    }
}

pub(crate) fn type_name(v: &Value) -> String {
    match v {
        Value::Map(_) => "map".into(),
        Value::Set(_) => "set".into(),
        Value::Int(_) => "int".into(),
        Value::Float(_) => "float".into(),
        Value::Str(_) => "str".into(),
        Value::Bool(_) => "bool".into(),
        Value::Unit => "unit".into(),
        Value::List(_) => "array".into(),
        Value::Ctor { name, .. } => name.to_string(),
        Value::Func(_) | Value::Closure { .. } | Value::Builtin(_) | Value::CtorFn(_) => "function".into(),
    }
}

pub(crate) fn fmt_float(v: f64) -> String {
    if v.is_nan() {
        "nan".into()
    } else if v.is_infinite() {
        if v > 0.0 { "inf".into() } else { "-inf".into() }
    } else if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{:.1}", v)
    } else {
        format!("{}", v)
    }
}

impl Value {
    pub fn display(&self) -> String {
        match self {
            Value::Str(s) => s.clone(),
            other => other.repr(),
        }
    }

    pub fn repr(&self) -> String {
        match self {
            Value::Int(i) => i.to_string(),
            Value::Float(f) => fmt_float(*f),
            Value::Str(s) => format!("{:?}", s),
            Value::Bool(b) => b.to_string(),
            Value::Unit => "()".into(),
            Value::List(xs) => {
                let parts: Vec<String> = xs.iter().map(|x| x.repr()).collect();
                format!("[{}]", parts.join(", "))
            }
            Value::Ctor { name, fields } => {
                if name.starts_with("(tuple") {
                    let parts: Vec<String> = fields.iter().map(|x| x.repr()).collect();
                    if parts.len() == 1 {
                        format!("({},)", parts[0])
                    } else {
                        format!("({})", parts.join(", "))
                    }
                } else if fields.is_empty() {
                    name.to_string()
                } else {
                    let parts: Vec<String> = fields.iter().map(|x| x.repr()).collect();
                    format!("{}({})", name, parts.join(", "))
                }
            }
            Value::Map(m) => {
                let parts: Vec<String> = m.iter().map(|(k, v)| format!("{}: {}", k.to_value().repr(), v.repr())).collect();
                format!("{{{}}}", parts.join(", "))
            }
            Value::Set(s) => {
                if s.is_empty() {
                    "set()".to_string()
                } else {
                    let parts: Vec<String> = s.iter().map(|k| k.to_value().repr()).collect();
                    format!("{{{}}}", parts.join(", "))
                }
            }
            Value::Func(n) => format!("<fn {}>", n.replace("__lambda_", "lambda_")),
            Value::Closure { func, .. } => format!("<closure {}>", func.replace("__lambda_", "lambda_")),
            Value::Builtin(n) => format!("<builtin {}>", n),
            Value::CtorFn(n) => format!("<constructor {}>", n),
        }
    }
}

pub(crate) fn into_vec(xs: Rc<Vec<Value>>) -> Vec<Value> {
    Rc::try_unwrap(xs).unwrap_or_else(|rc| (*rc).clone())
}

pub(crate) fn list(xs: Vec<Value>) -> Value {
    Value::List(Rc::new(xs))
}

pub(crate) fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

pub(crate) fn cmp_values(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        _ => match (as_f64(a), as_f64(b)) {
            (Some(x), Some(y)) => x.partial_cmp(&y),
            _ => None,
        },
    }
}

pub(crate) fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Int(_), Value::Float(_)) | (Value::Float(_), Value::Int(_)) | (Value::Float(_), Value::Float(_)) => {
            as_f64(a) == as_f64(b)
        }
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Unit, Value::Unit) => true,
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| values_equal(p, q))
        }
        (Value::Ctor { name: n1, fields: f1 }, Value::Ctor { name: n2, fields: f2 }) => {
            n1 == n2 && f1.len() == f2.len() && f1.iter().zip(f2.iter()).all(|(p, q)| values_equal(p, q))
        }
        (Value::Map(x), Value::Map(y)) => x.len() == y.len() && x.iter().zip(y.iter()).all(|((k1, v1), (k2, v2))| k1 == k2 && values_equal(v1, v2)),
        (Value::Set(x), Value::Set(y)) => x == y,
        (Value::Func(x), Value::Func(y)) => x == y,
        (Value::Closure { func: f1, bound: b1 }, Value::Closure { func: f2, bound: b2 }) => {
            f1 == f2 && b1.len() == b2.len() && b1.iter().zip(b2.iter()).all(|(x, y)| values_equal(x, y))
        }
        (Value::Builtin(x), Value::Builtin(y)) => x == y,
        _ => false,
    }
}

pub(crate) fn map_scalar(v: Value, f: &dyn Fn(Value) -> R<Value>) -> R<Value> {
    match v {
        Value::List(xs) => {
            let mut out = Vec::with_capacity(xs.len());
            for x in xs.iter() {
                out.push(map_scalar(x.clone(), f)?);
            }
            Ok(list(out))
        }
        other => f(other),
    }
}

pub(crate) fn float_op(op: BinOp, a: f64, b: f64) -> f64 {
    match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        _ => a % b,
    }
}

pub struct Interp {
    frames: Vec<HashMap<String, Value>>,
    fns: HashMap<String, Rc<FnDecl>>,
    ctors: HashMap<String, CtorInfo>,
    depth: usize,
    capture: Option<String>,
    hook: Option<Hook>,
    stack: Vec<String>,
    done: std::collections::HashSet<(usize, usize)>,
}

pub type Hook = Box<dyn FnMut(Span, &HashMap<String, Value>, &HashMap<String, Value>, &[String])>;

fn stmt_span(s: &Stmt) -> Span {
    match s {
        Stmt::Let { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::Break { span }
        | Stmt::Continue { span }
        | Stmt::AssignIndex { span, .. }
        | Stmt::While { span, .. }
        | Stmt::For { span, .. } => *span,
        Stmt::Expr(e) => e.span,
    }
}

impl Interp {
    pub fn new(capture: bool) -> Interp {
        Interp {
            frames: vec![HashMap::new()],
            fns: HashMap::new(),
            ctors: HashMap::new(),
            depth: 0,
            capture: if capture { Some(String::new()) } else { None },
            hook: None,
            stack: Vec::new(),
            done: Default::default(),
        }
    }

    pub fn set_hook(&mut self, hook: Hook) {
        self.hook = Some(hook);
    }

    pub fn run_more(&mut self, p: &Program) -> Result<Value, RtError> {
        for item in &p.items {
            match item {
                Item::Type(t) => {
                    for v in &t.variants {
                        let fields = v.fields.iter().map(|f| f.name.clone()).collect();
                        self.ctors.insert(v.name.clone(), CtorInfo { fields });
                    }
                }
                Item::Fn(f) => {
                    self.fns.insert(f.name.clone(), Rc::new(f.clone()));
                }
                Item::Stmt(_) => {}
            }
        }
        let mut last = Value::Unit;
        let mut ran = Vec::new();
        for item in &p.items {
            if let Item::Stmt(s) = item {
                let sp = stmt_span(s);
                if self.done.contains(&(sp.line, sp.col)) {
                    continue;
                }
                match self.exec(s) {
                    Ok(v) => last = if matches!(s, Stmt::Expr(_)) { v } else { Value::Unit },
                    Err(e) => {
                        self.frames.truncate(1);
                        self.stack.clear();
                        self.depth = 0;
                        return Err(match e {
                            Signal::Fail(e) => e,
                            _ => RtError { msg: "'return', 'break' or 'continue' is not allowed here".into(), line: sp.line, col: sp.col },
                        });
                    }
                }
                ran.push((sp.line, sp.col));
            }
        }
        self.done.extend(ran);
        Ok(last)
    }

    pub fn take_output_any(&mut self) -> String {
        self.capture.as_mut().map(std::mem::take).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn take_output(&mut self) -> String {
        self.capture.as_mut().map(std::mem::take).unwrap_or_default()
    }

    pub fn run(&mut self, p: &Program) -> Result<(), RtError> {
        for item in &p.items {
            match item {
                Item::Type(t) => {
                    for v in &t.variants {
                        if self.ctors.contains_key(&v.name) {
                            return Err(RtError {
                                msg: format!("constructor '{}' is defined twice", v.name),
                                line: v.span.line,
                                col: v.span.col,
                            });
                        }
                        let fields = v.fields.iter().map(|f| f.name.clone()).collect();
                        self.ctors.insert(v.name.clone(), CtorInfo { fields });
                    }
                }
                Item::Fn(f) => {
                    if self.fns.contains_key(&f.name) {
                        return Err(RtError {
                            msg: format!("function '{}' is defined twice", f.name),
                            line: f.span.line,
                            col: f.span.col,
                        });
                    }
                    self.fns.insert(f.name.clone(), Rc::new(f.clone()));
                }
                Item::Stmt(_) => {}
            }
        }
        for item in &p.items {
            if let Item::Stmt(s) = item {
                match self.exec(s) {
                    Ok(_) => {}
                    Err(Signal::Fail(e)) => return Err(e),
                    Err(Signal::Break(sp)) | Err(Signal::Continue(sp)) => {
                        return Err(RtError {
                            msg: "'break' or 'continue' outside of a loop".into(),
                            line: sp.line,
                            col: sp.col,
                        });
                    }
                    Err(Signal::Return(_)) => {
                        let sp = stmt_span(s);
                        return Err(RtError {
                            msg: "'return' outside of a function".into(),
                            line: sp.line,
                            col: sp.col,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn emit(&mut self, s: &str) {
        if let Some(buf) = &mut self.capture {
            buf.push_str(s);
        } else {
            let out = io::stdout();
            let mut lock = out.lock();
            let _ = lock.write_all(s.as_bytes());
            let _ = lock.flush();
        }
    }

    fn set(&mut self, name: &str, v: Value) {
        self.frames.last_mut().unwrap().insert(name.to_string(), v);
    }

    fn lookup(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.frames.last().and_then(|f| f.get(name)) {
            return Some(v.clone());
        }
        if let Some(v) = self.frames[0].get(name) {
            return Some(v.clone());
        }
        if self.fns.contains_key(name) {
            return Some(Value::Func(Rc::from(name)));
        }
        if BUILTINS.contains(&name) {
            return Some(Value::Builtin(name.to_string()));
        }
        if let Some(info) = self.ctors.get(name) {
            return Some(if info.fields.is_empty() {
                Value::Ctor { name: Rc::from(name), fields: Rc::new(Vec::new()) }
            } else {
                Value::CtorFn(name.to_string())
            });
        }
        None
    }

    fn exec_block(&mut self, b: &Block) -> R<Value> {
        let mut last = Value::Unit;
        for s in b {
            last = self.exec(s)?;
        }
        Ok(last)
    }

    fn exec(&mut self, s: &Stmt) -> R<Value> {
        if let Some(hook) = &mut self.hook {
            if let Some(locals) = self.frames.last() {
                hook(stmt_span(s), locals, &self.frames[0], &self.stack);
            }
        }
        match s {
            Stmt::Let { name, value, .. } | Stmt::Assign { name, value, .. } => {
                let v = self.eval(value)?;
                self.set(name, v);
                Ok(Value::Unit)
            }
            Stmt::Return { value, .. } => {
                let v = match value {
                    Some(e) => self.eval(e)?,
                    None => Value::Unit,
                };
                Err(Signal::Return(v))
            }
            Stmt::AssignIndex { name, indices, value, span } => {
                let v = self.eval(value)?;
                let mut idx = Vec::with_capacity(indices.len());
                for i in indices {
                    idx.push(self.eval(i)?);
                }
                let base = self.eval(&Expr { kind: ExprKind::Ident(name.clone()), span: *span })?;
                let spans: Vec<Span> = indices.iter().map(|i| i.span).collect();
                let new = set_path(base, &idx, &spans, v, spans.first().copied().unwrap_or(*span))?;
                self.set(name, new);
                Ok(Value::Unit)
            }
            Stmt::Break { span } => Err(Signal::Break(*span)),
            Stmt::Continue { span } => Err(Signal::Continue(*span)),
            Stmt::While { cond, body, .. } => {
                loop {
                    let c = self.eval(cond)?;
                    if !as_bool(&c, cond.span)? {
                        break;
                    }
                    match self.exec_block(body) {
                        Err(Signal::Break(_)) => break,
                        Err(Signal::Continue(_)) | Ok(_) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(Value::Unit)
            }
            Stmt::For { var, iter, body, .. } => {
                let it = self.eval(iter)?;
                let items: Rc<Vec<Value>> = match loop_items(it) {
                    Ok(xs) => xs,
                    Err(other) => {
                        return rt(iter.span, format!("cannot loop over {}", type_name(&other)));
                    }
                };
                for x in items.iter() {
                    self.set(var, x.clone());
                    match self.exec_block(body) {
                        Err(Signal::Break(_)) => break,
                        Err(Signal::Continue(_)) | Ok(_) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(Value::Unit)
            }
            Stmt::Expr(e) => self.eval(e),
        }
    }

    fn eval(&mut self, e: &Expr) -> R<Value> {
        let span = e.span;
        match &e.kind {
            ExprKind::Lambda { .. } | ExprKind::Record { .. } | ExprKind::Try(_) => rt(span, "internal error: a construct was not lowered"),
            ExprKind::Int(v) => Ok(Value::Int(*v)),
            ExprKind::Float(v) => Ok(Value::Float(*v)),
            ExprKind::Str(s) => Ok(Value::Str(s.clone())),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Interp(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        InterpPart::Lit(t) => out.push_str(t),
                        InterpPart::Expr(e) => {
                            let v = self.eval(e)?;
                            out.push_str(&v.display());
                        }
                    }
                }
                Ok(Value::Str(out))
            }
            ExprKind::Ident(n) => match self.lookup(n) {
                Some(v) => Ok(v),
                None => rt(span, format!("undefined name '{}'", n)),
            },
            ExprKind::List(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs {
                    out.push(self.eval(x)?);
                }
                Ok(list(out))
            }
            ExprKind::Unary { op, expr } => {
                let v = self.eval(expr)?;
                match op {
                    UnOp::Not => match v {
                        Value::Bool(b) => Ok(Value::Bool(!b)),
                        other => rt(span, format!("'not' expects bool, found {}", type_name(&other))),
                    },
                    UnOp::Neg => neg_value(v, span),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => {
                    let l = self.eval(lhs)?;
                    if !as_bool(&l, lhs.span)? {
                        return Ok(Value::Bool(false));
                    }
                    let r = self.eval(rhs)?;
                    Ok(Value::Bool(as_bool(&r, rhs.span)?))
                }
                BinOp::Or => {
                    let l = self.eval(lhs)?;
                    if as_bool(&l, lhs.span)? {
                        return Ok(Value::Bool(true));
                    }
                    let r = self.eval(rhs)?;
                    Ok(Value::Bool(as_bool(&r, rhs.span)?))
                }
                _ => {
                    let l = self.eval(lhs)?;
                    let r = self.eval(rhs)?;
                    binary(*op, l, r, span)
                }
            },
            ExprKind::Pipe { lhs, rhs } => {
                let l = self.eval(lhs)?;
                match &rhs.kind {
                    ExprKind::Call { callee, args } => {
                        let f = self.eval(callee)?;
                        let mut av = vec![l];
                        for a in args {
                            av.push(self.eval(a)?);
                        }
                        self.call_value(f, av, rhs.span)
                    }
                    _ => {
                        let f = self.eval(rhs)?;
                        self.call_value(f, vec![l], rhs.span)
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let f = self.eval(callee)?;
                let mut av = Vec::with_capacity(args.len());
                for a in args {
                    av.push(self.eval(a)?);
                }
                self.call_value(f, av, span)
            }
            ExprKind::Index { target, index } => {
                let t = self.eval(target)?;
                let i = self.eval(index)?;
                index_value(t, i, span, index.span)
            }
            ExprKind::Field { target, name } => {
                let t = self.eval(target)?;
                match &t {
                    Value::Ctor { name: cname, fields } => {
                        if let Some(info) = self.ctors.get(&**cname) {
                            if let Some(pos) = info.fields.iter().position(|f| f == name) {
                                return Ok(fields[pos].clone());
                            }
                        }
                        rt(span, format!("{} has no field '{}'", cname, name))
                    }
                    other => rt(span, format!("{} has no field '{}'", type_name(other), name)),
                }
            }
            ExprKind::If { cond, then, otherwise } => {
                let c = self.eval(cond)?;
                if as_bool(&c, cond.span)? {
                    self.exec_block(then)
                } else if let Some(o) = otherwise {
                    self.exec_block(o)
                } else {
                    Ok(Value::Unit)
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let v = self.eval(scrutinee)?;
                for arm in arms {
                    let mut binds = Vec::new();
                    if self.match_pat(&arm.pat, &v, &mut binds) {
                        let saved: Vec<(String, Option<Value>)> = binds
                            .iter()
                            .map(|(n, _)| (n.clone(), self.frames.last().unwrap().get(n).cloned()))
                            .collect();
                        for (n, val) in binds {
                            self.set(&n, val);
                        }
                        let res = self.exec_block(&arm.body);
                        for (n, old) in saved.into_iter().rev() {
                            match old {
                                Some(o) => self.set(&n, o),
                                None => {
                                    self.frames.last_mut().unwrap().remove(&n);
                                }
                            }
                        }
                        return res;
                    }
                }
                rt(span, format!("no match arm matched {}", v.repr()))
            }
        }
    }

    fn match_pat(&self, pat: &Pattern, v: &Value, binds: &mut Vec<(String, Value)>) -> bool {
        match &pat.kind {
            PatKind::Wild => true,
            PatKind::Bind(n) => {
                binds.push((n.clone(), v.clone()));
                true
            }
            PatKind::Int(i) => matches!(v, Value::Int(x) if x == i),
            PatKind::Float(f) => matches!(v, Value::Float(x) if x == f),
            PatKind::Str(s) => matches!(v, Value::Str(x) if x == s),
            PatKind::Bool(b) => matches!(v, Value::Bool(x) if x == b),
            PatKind::Ctor(n, subs) => match v {
                Value::Ctor { name, fields } if &**name == n.as_str() && fields.len() == subs.len() => {
                    for (p, f) in subs.iter().zip(fields.iter()) {
                        if !self.match_pat(p, f, binds) {
                            return false;
                        }
                    }
                    true
                }
                _ => false,
            },
            PatKind::Or(alts) => {
                for a in alts {
                    let mark = binds.len();
                    if self.match_pat(a, v, binds) {
                        return true;
                    }
                    binds.truncate(mark);
                }
                false
            }
        }
    }

    fn call_value(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value> {
        let traced = self.hook.is_some();
        if traced {
            self.stack.push(match &f {
                Value::Func(n) => n.to_string(),
                Value::Closure { func, .. } => func.to_string(),
                other => other.display(),
            });
        }
        let result = self.call_inner(f, args, span);
        if traced {
            self.stack.pop();
        }
        result
    }

    fn call_inner(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value> {
        match f {
            Value::Func(name) => {
                let decl = self.fns.get(&*name).cloned().unwrap();
                self.call_user(&decl, args, span)
            }
            Value::Closure { func, bound } => {
                let mut all: Vec<Value> = bound.iter().cloned().collect();
                all.extend(args);
                let decl = self.fns.get(&*func).cloned().unwrap();
                self.call_user(&decl, all, span)
            }
            Value::Builtin(name) => self.call_builtin(&name, args, span),
            Value::CtorFn(name) => {
                let want = self.ctors.get(&name).map(|c| c.fields.len()).unwrap_or(0);
                if args.len() != want {
                    return rt(span, format!("{} expects {} field(s), got {}", name, want, args.len()));
                }
                Ok(Value::Ctor { name: Rc::from(name.as_str()), fields: Rc::new(args) })
            }
            other => rt(span, format!("cannot call a value of type {}", type_name(&other))),
        }
    }

    fn call_user(&mut self, f: &FnDecl, args: Vec<Value>, span: Span) -> R<Value> {
        if args.len() != f.params.len() {
            return rt(span, format!("{} expects {} argument(s), got {}", f.name, f.params.len(), args.len()));
        }
        if self.depth >= MAX_DEPTH {
            return rt(span, "recursion limit exceeded");
        }
        let mut frame = HashMap::new();
        for (p, a) in f.params.iter().zip(args) {
            frame.insert(p.name.clone(), a);
        }
        self.frames.push(frame);
        self.depth += 1;
        let res = self.exec_block(&f.body);
        self.depth -= 1;
        self.frames.pop();
        match res {
            Ok(v) => Ok(v),
            Err(Signal::Return(v)) => Ok(v),
            Err(Signal::Break(sp)) | Err(Signal::Continue(sp)) => rt(sp, "'break' or 'continue' outside of a loop"),
            Err(e) => Err(e),
        }
    }

    fn call_builtin(&mut self, name: &str, args: Vec<Value>, span: Span) -> R<Value> {
        builtin(self, name, args, span)
    }
}

pub(crate) trait Host {
    fn call(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value>;
    fn emit(&mut self, s: &str);
    fn field_pos(&self, ctor: &str, field: &str) -> Option<usize>;
}

impl Host for Interp {
    fn call(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value> {
        self.call_value(f, args, span)
    }
    fn emit(&mut self, s: &str) {
        Interp::emit(self, s)
    }
    fn field_pos(&self, ctor: &str, field: &str) -> Option<usize> {
        self.ctors.get(ctor).and_then(|i| i.fields.iter().position(|f| f == field))
    }
}

pub(crate) fn as_bool(v: &Value, span: Span) -> R<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        other => rt(span, format!("expected bool, found {}", type_name(other))),
    }
}

pub(crate) fn neg_value(v: Value, span: Span) -> R<Value> {
    map_scalar(v, &|x| match x {
        Value::Int(i) => match i.checked_neg() {
            Some(n) => Ok(Value::Int(n)),
            None => rt(span, "integer overflow"),
        },
        Value::Float(f) => Ok(Value::Float(-f)),
        other => rt(span, format!("cannot negate {}", type_name(&other))),
    })
}

pub(crate) fn index_value(t: Value, i: Value, span: Span, err_span: Span) -> R<Value> {
    match (t, i) {
        (Value::List(xs), Value::Int(i)) => {
            if i >= 0 && (i as usize) < xs.len() {
                Ok(xs[i as usize].clone())
            } else {
                rt(err_span, format!("index {} out of range for array of length {}", i, xs.len()))
            }
        }
        (Value::Str(s), Value::Int(i)) => {
            let n = s.chars().count();
            if i >= 0 && (i as usize) < n {
                Ok(Value::Str(s.chars().nth(i as usize).unwrap().to_string()))
            } else {
                rt(err_span, format!("index {} out of range for str of length {}", i, n))
            }
        }
        (Value::Map(m), k) => match MapKey::from_value(&k) {
            Ok(key) => match m.get(&key) {
                Some(v) => Ok(v.clone()),
                None => rt(err_span, format!("key not found: {}", k.repr())),
            },
            Err(msg) => rt(span, msg),
        },
        (t, i) => rt(span, format!("cannot index {} with {}", type_name(&t), type_name(&i))),
    }
}

pub(crate) fn set_path(base: Value, idx: &[Value], spans: &[Span], value: Value, span: Span) -> R<Value> {
    match base {
        Value::List(mut rc) => match &idx[0] {
            Value::Int(i) => {
                let len = rc.len();
                if *i < 0 || (*i as usize) >= len {
                    return rt(spans[0], format!("index {} out of range for array of length {}", i, len));
                }
                let items = Rc::make_mut(&mut rc);
                let slot = &mut items[*i as usize];
                if idx.len() == 1 {
                    *slot = value;
                } else {
                    let inner = std::mem::replace(slot, Value::Unit);
                    *slot = set_path(inner, &idx[1..], &spans[1..], value, span)?;
                }
                Ok(Value::List(rc))
            }
            other => rt(span, format!("cannot index array with {}", type_name(other))),
        },
        Value::Map(mut rc) => {
            let key = match MapKey::from_value(&idx[0]) {
                Ok(k) => k,
                Err(msg) => return rt(spans[0], msg),
            };
            let m = Rc::make_mut(&mut rc);
            if idx.len() == 1 {
                m.insert(key, value);
            } else {
                match m.get_mut(&key) {
                    Some(slot) => {
                        let inner = std::mem::replace(slot, Value::Unit);
                        *slot = set_path(inner, &idx[1..], &spans[1..], value, span)?;
                    }
                    None => return rt(spans[0], format!("key not found: {}", idx[0].repr())),
                }
            }
            Ok(Value::Map(rc))
        }
        other => rt(span, format!("cannot assign into {}", type_name(&other))),
    }
}

pub(crate) fn binary(op: BinOp, l: Value, r: Value, span: Span) -> R<Value> {
    match op {
        BinOp::Eq => Ok(Value::Bool(values_equal(&l, &r))),
        BinOp::Ne => Ok(Value::Bool(!values_equal(&l, &r))),
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => arith(op, l, r, span),
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => match cmp_values(&l, &r) {
            Some(o) => Ok(Value::Bool(match op {
                BinOp::Lt => o == Ordering::Less,
                BinOp::Le => o != Ordering::Greater,
                BinOp::Gt => o == Ordering::Greater,
                _ => o != Ordering::Less,
            })),
            None => {
                if as_f64(&l).is_some() && as_f64(&r).is_some() {
                    return Ok(Value::Bool(false));
                }
                rt(span, format!("cannot compare {} and {}", type_name(&l), type_name(&r)))
            }
        },
        BinOp::And | BinOp::Or => unreachable!(),
    }
}

pub(crate) fn arith(op: BinOp, l: Value, r: Value, span: Span) -> R<Value> {
    match (l, r) {
        (Value::List(a), Value::List(b)) => {
            if a.len() != b.len() {
                return rt(span, format!("cannot combine arrays of length {} and {}", a.len(), b.len()));
            }
            let mut out = Vec::with_capacity(a.len());
            for (x, y) in a.iter().zip(b.iter()) {
                out.push(arith(op, x.clone(), y.clone(), span)?);
            }
            Ok(list(out))
        }
        (Value::List(a), b) => {
            let mut out = Vec::with_capacity(a.len());
            for x in a.iter() {
                out.push(arith(op, x.clone(), b.clone(), span)?);
            }
            Ok(list(out))
        }
        (a, Value::List(b)) => {
            let mut out = Vec::with_capacity(b.len());
            for y in b.iter() {
                out.push(arith(op, a.clone(), y.clone(), span)?);
            }
            Ok(list(out))
        }
        (Value::Str(a), Value::Str(b)) if op == BinOp::Add => Ok(Value::Str(a + &b)),
        (Value::Int(a), Value::Int(b)) => {
            if op == BinOp::Div {
                return Ok(Value::Float(a as f64 / b as f64));
            }
            let r = match op {
                BinOp::Add => a.checked_add(b),
                BinOp::Sub => a.checked_sub(b),
                BinOp::Mul => a.checked_mul(b),
                _ => {
                    if b == 0 {
                        return rt(span, "modulo by zero");
                    }
                    a.checked_rem(b)
                }
            };
            match r {
                Some(v) => Ok(Value::Int(v)),
                None => rt(span, "integer overflow"),
            }
        }
        (Value::Int(a), Value::Float(b)) => Ok(Value::Float(float_op(op, a as f64, b))),
        (Value::Float(a), Value::Int(b)) => Ok(Value::Float(float_op(op, a, b as f64))),
        (Value::Float(a), Value::Float(b)) => Ok(Value::Float(float_op(op, a, b))),
        (l, r) => rt(
            span,
            format!("cannot apply '{}' to {} and {}", op.symbol(), type_name(&l), type_name(&r)),
        ),
    }
}



pub(crate) fn builtin(host: &mut dyn Host, name: &str, args: Vec<Value>, span: Span) -> R<Value> {
    let n = args.len();
    macro_rules! arity {
        ($k:expr) => {
            if n != $k {
                return rt(span, format!("{} expects {} argument(s), got {}", name, $k, n));
            }
        };
    }
    match name {
        "print" => {
            let s = args.iter().map(|a| a.display()).collect::<Vec<_>>().join(" ");
            host.emit(&format!("{}\n", s));
            Ok(Value::Unit)
        }
        "write" => {
            arity!(1);
            let s = args[0].display();
            host.emit(&s);
            Ok(Value::Unit)
        }
        "eprint" => {
            let s = args.iter().map(|a| a.display()).collect::<Vec<_>>().join(" ");
            eprintln!("{}", s);
            Ok(Value::Unit)
        }
        "input" => {
            if n > 1 {
                return rt(span, format!("input expects 0 or 1 argument(s), got {}", n));
            }
            if n == 1 {
                let p = args[0].display();
                host.emit(&p);
            }
            let mut line = String::new();
            let _ = io::stdin().read_line(&mut line);
            while line.ends_with('\n') || line.ends_with('\r') {
                line.pop();
            }
            Ok(Value::Str(line))
        }
        "dbg" => {
            arity!(1);
            eprintln!("[{}:{}] {}", span.line, span.col, args[0].repr());
            Ok(args.into_iter().next().unwrap())
        }
        "assert" => {
            if n == 0 || n > 2 {
                return rt(span, format!("assert expects 1 or 2 argument(s), got {}", n));
            }
            if !as_bool(&args[0], span)? {
                let msg = if n == 2 { args[1].display() } else { "assertion failed".to_string() };
                return rt(span, msg);
            }
            Ok(Value::Unit)
        }
        "todo" => {
            if n > 1 {
                return rt(span, format!("todo expects 0 or 1 argument(s), got {}", n));
            }
            if n == 1 {
                rt(span, format!("not yet implemented: {}", args[0].display()))
            } else {
                rt(span, "not yet implemented")
            }
        }
        "len" => {
            arity!(1);
            match &args[0] {
                Value::List(xs) => Ok(Value::Int(xs.len() as i64)),
                Value::Str(s) => Ok(Value::Int(s.chars().count() as i64)),
                Value::Map(m) => Ok(Value::Int(m.len() as i64)),
                Value::Set(s) => Ok(Value::Int(s.len() as i64)),
                other => rt(span, format!("len expects an array, str, map or set, found {}", type_name(other))),
            }
        }
        "sum" => {
            arity!(1);
            match args.into_iter().next().unwrap() {
                Value::List(xs) => {
                    let mut acc = Value::Int(0);
                    for x in xs.iter() {
                        acc = arith(BinOp::Add, acc, x.clone(), span)?;
                    }
                    Ok(acc)
                }
                other => rt(span, format!("sum expects an array, found {}", type_name(&other))),
            }
        }
        "map" => {
            arity!(2);
            let mut it = args.into_iter();
            let (xs, f) = (it.next().unwrap(), it.next().unwrap());
            match xs {
                Value::List(xs) => {
                    let mut out = Vec::with_capacity(xs.len());
                    for x in xs.iter() {
                        out.push(host.call(f.clone(), vec![x.clone()], span)?);
                    }
                    Ok(list(out))
                }
                other => rt(span, format!("map expects an array first, found {}", type_name(&other))),
            }
        }
        "filter" => {
            arity!(2);
            let mut it = args.into_iter();
            let (xs, f) = (it.next().unwrap(), it.next().unwrap());
            match xs {
                Value::List(xs) => {
                    let mut out = Vec::new();
                    for x in xs.iter() {
                        let keep = host.call(f.clone(), vec![x.clone()], span)?;
                        if as_bool(&keep, span)? {
                            out.push(x.clone());
                        }
                    }
                    Ok(list(out))
                }
                other => rt(span, format!("filter expects an array first, found {}", type_name(&other))),
            }
        }
        "range" => {
            let mut ints = Vec::new();
            for a in &args {
                match a {
                    Value::Int(i) => ints.push(*i),
                    other => return rt(span, format!("range expects ints, found {}", type_name(other))),
                }
            }
            let (start, stop, step) = match ints.as_slice() {
                [a] => (0, *a, 1),
                [a, b] => (*a, *b, 1),
                [a, b, c] => (*a, *b, *c),
                _ => return rt(span, "range expects 1 to 3 arguments"),
            };
            if step == 0 {
                return rt(span, "range step cannot be zero");
            }
            let mut out = Vec::new();
            let mut i = start;
            while (step > 0 && i < stop) || (step < 0 && i > stop) {
                out.push(Value::Int(i));
                if out.len() > MAX_RANGE {
                    return rt(span, "range is too large");
                }
                match i.checked_add(step) {
                    Some(v) => i = v,
                    None => break,
                }
            }
            Ok(list(out))
        }
        "str" => {
            arity!(1);
            Ok(Value::Str(args[0].display()))
        }
        "int" => {
            arity!(1);
            match &args[0] {
                Value::Int(i) => Ok(Value::Int(*i)),
                Value::Float(f) if f.is_finite() => Ok(Value::Int(f.trunc() as i64)),
                Value::Bool(b) => Ok(Value::Int(*b as i64)),
                Value::Str(s) => match s.trim().parse::<i64>() {
                    Ok(i) => Ok(Value::Int(i)),
                    Err(_) => rt(span, format!("cannot convert {:?} to int", s)),
                },
                other => rt(span, format!("cannot convert {} to int", type_name(other))),
            }
        }
        "float" => {
            arity!(1);
            match &args[0] {
                Value::Int(i) => Ok(Value::Float(*i as f64)),
                Value::Float(f) => Ok(Value::Float(*f)),
                Value::Str(s) => match s.trim().parse::<f64>() {
                    Ok(f) => Ok(Value::Float(f)),
                    Err(_) => rt(span, format!("cannot convert {:?} to float", s)),
                },
                other => rt(span, format!("cannot convert {} to float", type_name(other))),
            }
        }
        "abs" => {
            arity!(1);
            map_scalar(args.into_iter().next().unwrap(), &|x| match x {
                Value::Int(i) => match i.checked_abs() {
                    Some(v) => Ok(Value::Int(v)),
                    None => rt(span, "integer overflow"),
                },
                Value::Float(f) => Ok(Value::Float(f.abs())),
                other => rt(span, format!("abs expects a number, found {}", type_name(&other))),
            })
        }
        "sqrt" => {
            arity!(1);
            map_scalar(args.into_iter().next().unwrap(), &|x| match as_f64(&x) {
                Some(f) if f >= 0.0 => Ok(Value::Float(f.sqrt())),
                Some(_) => rt(span, "sqrt of a negative number"),
                None => rt(span, format!("sqrt expects a number, found {}", type_name(&x))),
            })
        }
        "floor" | "ceil" | "round" => {
            arity!(1);
            let which = name.to_string();
            map_scalar(args.into_iter().next().unwrap(), &|x| match x {
                Value::Int(i) => Ok(Value::Int(i)),
                Value::Float(f) if f.is_finite() => {
                    let r = match which.as_str() {
                        "floor" => f.floor(),
                        "ceil" => f.ceil(),
                        _ => f.round(),
                    };
                    Ok(Value::Int(r as i64))
                }
                other => rt(span, format!("cannot round {}", type_name(&other))),
            })
        }
        "pow" => {
            arity!(2);
            match (&args[0], &args[1]) {
                (Value::Int(a), Value::Int(b)) if *b >= 0 => {
                    if *b > u32::MAX as i64 {
                        return rt(span, "integer overflow");
                    }
                    match a.checked_pow(*b as u32) {
                        Some(v) => Ok(Value::Int(v)),
                        None => rt(span, "integer overflow"),
                    }
                }
                (a, b) => match (as_f64(a), as_f64(b)) {
                    (Some(x), Some(y)) => Ok(Value::Float(x.powf(y))),
                    _ => rt(span, format!("pow expects numbers, found {} and {}", type_name(a), type_name(b))),
                },
            }
        }
        "idiv" => {
            arity!(2);
            match (&args[0], &args[1]) {
                (Value::Int(_), Value::Int(0)) => rt(span, "division by zero"),
                (Value::Int(a), Value::Int(b)) => match a.checked_div(*b) {
                    Some(v) => Ok(Value::Int(v)),
                    None => rt(span, "integer overflow"),
                },
                (a, b) => rt(span, format!("idiv expects ints, found {} and {}", type_name(a), type_name(b))),
            }
        }
        "min" | "max" => {
            let items: Vec<Value> = if n == 1 {
                match &args[0] {
                    Value::List(xs) => xs.to_vec(),
                    _ => return rt(span, format!("{} expects two values or one array", name)),
                }
            } else if n == 2 {
                args.clone()
            } else {
                return rt(span, format!("{} expects two values or one array", name));
            };
            if items.is_empty() {
                return rt(span, format!("{} of an empty array", name));
            }
            let mut best = items[0].clone();
            for x in &items[1..] {
                match cmp_values(x, &best) {
                    Some(o) => {
                        if (name == "min" && o == Ordering::Less) || (name == "max" && o == Ordering::Greater) {
                            best = x.clone();
                        }
                    }
                    None => return rt(span, format!("{} needs values that can be compared", name)),
                }
            }
            Ok(best)
        }
        "sort" => {
            arity!(1);
            match args.into_iter().next().unwrap() {
                Value::List(xs) => {
                    let mut xs = into_vec(xs);
                    let mut bad = false;
                    xs.sort_by(|a, b| match cmp_values(a, b) {
                        Some(o) => o,
                        None => {
                            bad = true;
                            Ordering::Equal
                        }
                    });
                    if bad {
                        return rt(span, "sort needs numbers or strings that can be compared");
                    }
                    Ok(list(xs))
                }
                other => rt(span, format!("sort expects an array, found {}", type_name(&other))),
            }
        }
        "reverse" => {
            arity!(1);
            match args.into_iter().next().unwrap() {
                Value::List(xs) => {
                    let mut xs = into_vec(xs);
                    xs.reverse();
                    Ok(list(xs))
                }
                other => rt(span, format!("reverse expects an array, found {}", type_name(&other))),
            }
        }
        "append" => {
            arity!(2);
            let mut it = args.into_iter();
            let (xs, x) = (it.next().unwrap(), it.next().unwrap());
            match xs {
                Value::List(xs) => {
                    let mut xs = into_vec(xs);
                    xs.push(x);
                    Ok(list(xs))
                }
                other => rt(span, format!("append expects an array first, found {}", type_name(&other))),
            }
        }
        "__bind" => {
            let mut it = args.into_iter();
            match it.next() {
                Some(Value::Func(f)) => Ok(Value::Closure { func: f, bound: Rc::new(it.collect()) }),
                _ => rt(span, "internal error: bad closure"),
            }
        }
        _ => {
            if let Some(r) = crate::sys::call(name, &args, span) {
                return r;
            }
            match crate::stdlib::call(host, name, args, span) {
                Some(r) => r,
                None => rt(span, format!("unknown builtin '{}'", name)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;
    use crate::parser::parse;

    fn run(src: &str) -> Result<String, String> {
        let src = src.to_string();
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn(move || {
                let toks = lex(&src).map_err(|e| e.msg)?;
                let prog = parse(toks).map_err(|e| e.msg)?;
                let mut it = Interp::new(true);
                match it.run(&prog) {
                    Ok(()) => Ok(it.take_output()),
                    Err(e) => Err(e.msg),
                }
            })
            .unwrap()
            .join()
            .unwrap()
    }

    fn out(src: &str) -> String {
        run(src).expect("program should run")
    }

    fn err(src: &str) -> String {
        run(src).expect_err("program should fail")
    }

    #[test]
    fn print_formats() {
        assert_eq!(out("print(\"hi\", 1, 2.0, true)\n"), "hi 1 2.0 true\n");
        assert_eq!(out("print()\n"), "\n");
        assert_eq!(out("write(\"a\")\nwrite(\"b\")\n"), "ab");
        assert_eq!(out("print([1, \"x\", 2.5])\n"), "[1, \"x\", 2.5]\n");
    }

    #[test]
    fn interpolation() {
        assert_eq!(out("x = 3\nprint(\"x is {x}, double {x * 2}\")\n"), "x is 3, double 6\n");
        assert_eq!(out("print(\"{[1, 2] * 2}|\\{ok\\}\")\n"), "[2, 4]|{ok}\n");
        assert_eq!(out("n = \"bn\"\nprint(\"hi {n}!\", \"{1.5 + 1}\")\n"), "hi bn! 2.5\n");
        assert!(err("print(\"{nope}\")\n").contains("undefined name 'nope'"));
    }

    #[test]
    fn arithmetic() {
        assert_eq!(out("print(1 + 2 * 3)\n"), "7\n");
        assert_eq!(out("print(7 / 2)\n"), "3.5\n");
        assert_eq!(out("print(7 % 3)\n"), "1\n");
        assert_eq!(out("print(idiv(7, 2))\n"), "3\n");
        assert_eq!(out("print(1 + 2.5)\n"), "3.5\n");
        assert_eq!(out("print(-3 + 1)\n"), "-2\n");
        assert_eq!(out("print(\"a\" + \"b\")\n"), "ab\n");
    }

    #[test]
    fn broadcasting() {
        assert_eq!(out("print([1, 2, 3] * 2)\n"), "[2, 4, 6]\n");
        assert_eq!(out("print(10 - [1, 2])\n"), "[9, 8]\n");
        assert_eq!(out("print([1, 2] + [10, 20])\n"), "[11, 22]\n");
        assert_eq!(out("print(-[1, 2])\n"), "[-1, -2]\n");
        assert!(err("print([1, 2] + [1, 2, 3])\n").contains("length"));
    }

    #[test]
    fn pipes_and_builtins() {
        let src = "fn sq(x)\n    x * x\n\nfn even(x)\n    x % 2 == 0\n\nprint(range(1, 7) |> filter(even) |> map(sq) |> sum)\n";
        assert_eq!(out(src), "56\n");
        assert_eq!(out("print([1, 2, 3] * 2 |> sum)\n"), "12\n");
        assert_eq!(out("print(range(3))\n"), "[0, 1, 2]\n");
        assert_eq!(out("print(range(10, 0, -4))\n"), "[10, 6, 2]\n");
    }

    #[test]
    fn vertical_pipeline() {
        let src = "r = [1, 2, 3]\n    |> map(abs)\n    |> sum\nprint(r)\n";
        assert_eq!(out(src), "6\n");
    }

    #[test]
    fn recursion_and_return() {
        let src = "fn fib(n)\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)\n\nprint(fib(20))\n";
        assert_eq!(out(src), "6765\n");
    }

    #[test]
    fn deep_recursion_hits_limit_not_crash() {
        let src = "fn down(n)\n    if n == 0\n        return 0\n    down(n - 1)\n\nprint(down(5000))\n";
        assert_eq!(out(src), "0\n");
        let inf = "fn f(n)\n    f(n + 1)\n\nf(0)\n";
        assert!(err(inf).contains("recursion limit"));
    }

    #[test]
    fn adt_and_match() {
        let src = "type Shape = Circle(r) | Square(s) | Point\n\nfn area(s)\n    match s\n        Circle(r) => 3 * r * r\n        Square(x) => x * x\n        Point => 0\n\nprint(area(Square(3)), area(Circle(2)), area(Point))\nprint(Circle(2.0))\nprint(Point)\n";
        assert_eq!(out(src), "9 12 0\nCircle(2.0)\nPoint\n");
    }

    #[test]
    fn match_literals_or_and_wildcard() {
        let src = "fn d(n)\n    match n\n        0 => \"zero\"\n        1 | 2 | 3 => \"small\"\n        _ => \"many\"\n\nprint(d(0), d(2), d(9))\n";
        assert_eq!(out(src), "zero small many\n");
    }

    #[test]
    fn match_block_arm_and_nested_patterns() {
        let src = "type Opt = Some(v) | None\n\nfn f(o)\n    match o\n        Some(Some(x)) => x\n        Some(_) =>\n            y = 100\n            y + 1\n        None => 0\n\nprint(f(Some(Some(7))), f(Some(1)), f(None))\n";
        assert_eq!(out(src), "7 101 0\n");
    }

    #[test]
    fn field_access() {
        let src = "type P = P(x, y)\np = P(1, 2)\nprint(p.y)\n";
        assert_eq!(out(src), "2\n");
        assert!(err("type P = P(x)\np = P(1)\nprint(p.z)\n").contains("no field"));
    }

    #[test]
    fn loops_and_if_values() {
        let src = "i = 0\nwhile i < 3\n    write(str(i))\n    i = i + 1\nprint()\nfor c in \"ab\"\n    write(c)\nprint()\nm = if i > 2\n    \"big\"\nelse\n    \"small\"\nprint(m)\n";
        assert_eq!(out(src), "012\nab\nbig\n");
    }

    #[test]
    fn short_circuit_and_strict_bool() {
        assert_eq!(out("print(false and nope)\nprint(true or nope)\n"), "false\ntrue\n");
        assert!(err("if 1\n    print(1)\n").contains("expected bool"));
    }

    #[test]
    fn hoisting_functions() {
        let src = "print(later(2))\n\nfn later(x)\n    x + 1\n";
        assert_eq!(out(src), "3\n");
    }

    #[test]
    fn function_scope() {
        let src = "x = 1\n\nfn f()\n    x = 5\n    x\n\nprint(f(), x)\n";
        assert_eq!(out(src), "5 1\n");
        let src2 = "g = 10\n\nfn f()\n    g + 1\n\nprint(f())\n";
        assert_eq!(out(src2), "11\n");
    }

    #[test]
    fn math_builtins() {
        assert_eq!(out("print(sqrt(16), pow(2, 10), min(3, 1), max([4, 9, 2]))\n"), "4.0 1024 1 9\n");
        assert_eq!(out("print(floor(2.7), ceil(2.1), round(2.5), abs(-4))\n"), "2 3 3 4\n");
        assert_eq!(out("print(sort([3, 1, 2]), reverse([1, 2]), append([1], 2), len(\"hey\"))\n"), "[1, 2, 3] [2, 1] [1, 2] 3\n");
        assert_eq!(out("print(int(\"42\") + 1, float(2), str(3) + \"!\")\n"), "43 2.0 3!\n");
    }

    #[test]
    fn errors_have_clear_messages() {
        assert!(err("print(nope)\n").contains("undefined name 'nope'"));
        assert!(err("xs = [1, 2]\nprint(xs[5])\n").contains("out of range"));
        assert!(err("print(1 % 0)\n").contains("modulo by zero"));
        assert!(err("print(1 + \"a\")\n").contains("cannot apply '+' to int and str"));
        assert!(err("fn f(x)\n    x\n\nf(1, 2)\n").contains("expects 1 argument"));
        assert!(err("return 1\n").contains("outside of a function"));
        assert!(err("assert(1 == 2, \"math broke\")\n").contains("math broke"));
        assert!(err("print(9223372036854775807 + 1)\n").contains("overflow"));
    }

    #[test]
    fn pattern_variables_do_not_leak_out_of_their_arm() {
        let src = "type T = A(v) | B\n\nr = 100\nmatch A(1)\n    A(r) => print(r)\n    B => print(0)\nprint(r)\n";
        assert_eq!(out(src), "1\n100\n");
        let leak = "type T = A(v)\n\nmatch A(1)\n    A(fresh) => print(fresh)\nprint(fresh)\n";
        assert!(err(leak).contains("undefined name 'fresh'"));
    }

    #[test]
    fn todo_stops_the_program() {
        assert!(err("print(todo(\"parser\"))\n").contains("not yet implemented: parser"));
        assert!(err("todo()\n").contains("not yet implemented"));
    }

    #[test]
    fn no_arm_matches() {
        let src = "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n\nprint(f(B))\n";
        assert!(err(src).contains("no match arm matched B"));
    }
}
