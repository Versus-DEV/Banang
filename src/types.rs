use crate::ast::*;
use crate::interp::BUILTINS;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Str,
    Bool,
    Unit,
    Any,
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Adt(String),
    Tuple(Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Var(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Free,
    NumOrStr,
    Num,
    Lit,
}

fn rank(k: Kind) -> u8 {
    match k {
        Kind::Free => 0,
        Kind::NumOrStr => 1,
        Kind::Num => 2,
        Kind::Lit => 3,
    }
}

struct VarInfo {
    bound: Option<Ty>,
    kind: Kind,
}

#[derive(Debug, Clone)]
pub struct Scheme {
    vars: Vec<usize>,
    ty: Ty,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub enum FixKind {
    Replace { line: usize, col: usize, len: usize, text: String },
    AddArm { arm_line: usize, arm_col: usize, text: String },
    DeleteArm { arm_line: usize, arm_col: usize },
}

#[derive(Debug, Clone)]
pub struct Fix {
    pub description: String,
    pub machine_applicable: bool,
    pub kind: FixKind,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub code: &'static str,
    pub msg: String,
    pub line: usize,
    pub col: usize,
    pub help: Option<String>,
    pub severity: Severity,
    pub fixes: Vec<Fix>,
}

pub struct Report {
    pub diags: Vec<Diag>,
    pub sigs: Vec<(String, String)>,
    pub globals: Vec<(String, String)>,
}

struct CtorSig {
    ty: String,
    fields: Vec<(String, Ty)>,
}

#[derive(Clone, Debug)]
enum P {
    Wild,
    Ctor(String, Vec<P>),
    Lit(String),
}

pub struct Checker {
    vars: Vec<VarInfo>,
    diags: Vec<Diag>,
    adts: HashMap<String, Vec<String>>,
    ctors: HashMap<String, CtorSig>,
    fn_schemes: HashMap<String, Scheme>,
    fn_mono: HashMap<String, Ty>,
    globals: HashMap<String, Ty>,
    global_order: Vec<String>,
    defined: HashSet<String>,
    frame: HashMap<String, Ty>,
    scopes: Vec<HashMap<String, Ty>>,
    ret: Option<Ty>,
    in_fn: bool,
    tparam_env: HashMap<String, Ty>,
    const_names: HashSet<String>,
    const_pending: HashSet<(String, usize, usize)>,
    loop_depth: usize,
    cur_fn: String,
    pat_error: bool,
    bounds: HashMap<String, Vec<(usize, String)>>,
    obligations: Vec<(Ty, String, Span)>,
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        d[i][0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

pub(crate) fn walk_block(b: &Block, fe: &mut dyn FnMut(&Expr), fs: &mut dyn FnMut(&Stmt)) {
    for s in b {
        walk_stmt(s, fe, fs);
    }
}

pub(crate) fn walk_stmt(s: &Stmt, fe: &mut dyn FnMut(&Expr), fs: &mut dyn FnMut(&Stmt)) {
    fs(s);
    match s {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => walk_expr(value, fe, fs),
        Stmt::AssignIndex { indices, value, .. } => {
            for i in indices {
                walk_expr(i, fe, fs);
            }
            walk_expr(value, fe, fs);
        }
        Stmt::Return { value, .. } => {
            if let Some(v) = value {
                walk_expr(v, fe, fs);
            }
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::While { cond, body, .. } => {
            walk_expr(cond, fe, fs);
            walk_block(body, fe, fs);
        }
        Stmt::For { iter, body, .. } => {
            walk_expr(iter, fe, fs);
            walk_block(body, fe, fs);
        }
        Stmt::Expr(e) => walk_expr(e, fe, fs),
    }
}

pub(crate) fn walk_expr(e: &Expr, fe: &mut dyn FnMut(&Expr), fs: &mut dyn FnMut(&Stmt)) {
    fe(e);
    match &e.kind {
        ExprKind::List(xs) => {
            for x in xs {
                walk_expr(x, fe, fs);
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    walk_expr(x, fe, fs);
                }
            }
        }
        ExprKind::Unary { expr, .. } => walk_expr(expr, fe, fs),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Pipe { lhs, rhs } => {
            walk_expr(lhs, fe, fs);
            walk_expr(rhs, fe, fs);
        }
        ExprKind::Call { callee, args } => {
            walk_expr(callee, fe, fs);
            for a in args {
                walk_expr(a, fe, fs);
            }
        }
        ExprKind::Index { target, index } => {
            walk_expr(target, fe, fs);
            walk_expr(index, fe, fs);
        }
        ExprKind::Field { target, .. } => walk_expr(target, fe, fs),
        ExprKind::If { cond, then, otherwise } => {
            walk_expr(cond, fe, fs);
            walk_block(then, fe, fs);
            if let Some(o) = otherwise {
                walk_block(o, fe, fs);
            }
        }
        ExprKind::Lambda { .. } => {}
        ExprKind::Try(inner) => walk_expr(inner, fe, fs),
        ExprKind::Record { fields, .. } => {
            for (_, v) in fields {
                walk_expr(v, fe, fs);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            walk_expr(scrutinee, fe, fs);
            for a in arms {
                walk_block(&a.body, fe, fs);
            }
        }
        _ => {}
    }
}

fn is_builtin(n: &str) -> bool {
    BUILTINS.contains(&n)
}

pub fn check(p: &Program) -> Report {
    let mut c = Checker::new();
    for (n, sp) in &p.consts {
        c.const_names.insert(n.clone());
        c.const_pending.insert((n.clone(), sp.line, sp.col));
    }
    c.collect_decls(p);
    c.collect_globals(p);
    for item in &p.items {
        if let Item::Fn(f) = item {
            let list: Vec<(usize, String)> = f
                .params
                .iter()
                .enumerate()
                .flat_map(|(i, param)| {
                    f.bounds.iter().filter(move |b| param.ty.as_ref().map_or(false, |t| t.name == b.0)).map(move |b| (i, b.1.clone()))
                })
                .collect();
            if !list.is_empty() {
                c.bounds.insert(f.name.clone(), list);
            }
        }
    }
    let order = c.fn_order(p);
    for group in order {
        c.infer_group(&group);
    }
    c.in_fn = false;
    for item in &p.items {
        if let Item::Stmt(s) = item {
            c.infer_stmt(s, false);
        }
    }
    c.check_bounds(p);
    for (span, msg) in crate::effects::check(p) {
        c.diag(span, "E0113", msg, Some("add the effect to 'uses', or remove the call".into()));
    }
    for (span, msg) in crate::units::check(p) {
        c.diag(span, "E0115", msg, Some("convert one side so both have the same unit".into()));
    }
    c.finish(p)
}

impl Checker {
    fn new() -> Checker {
        Checker {
            vars: Vec::new(),
            diags: Vec::new(),
            adts: HashMap::new(),
            ctors: HashMap::new(),
            fn_schemes: HashMap::new(),
            fn_mono: HashMap::new(),
            globals: HashMap::new(),
            global_order: Vec::new(),
            defined: HashSet::new(),
            frame: HashMap::new(),
            scopes: Vec::new(),
            ret: None,
            in_fn: false,
            tparam_env: HashMap::new(),
            const_names: HashSet::new(),
            const_pending: HashSet::new(),
            loop_depth: 0,
            cur_fn: String::new(),
            pat_error: false,
            bounds: HashMap::new(),
            obligations: Vec::new(),
        }
    }

    fn diag(&mut self, span: Span, code: &'static str, msg: impl Into<String>, help: Option<String>) {
        self.diag_full(span, code, msg, help, Severity::Error, vec![]);
    }

    fn diag_full(
        &mut self,
        span: Span,
        code: &'static str,
        msg: impl Into<String>,
        help: Option<String>,
        severity: Severity,
        fixes: Vec<Fix>,
    ) {
        self.diags.push(Diag { code, msg: msg.into(), line: span.line, col: span.col, help, severity, fixes });
    }

    fn fresh(&mut self, kind: Kind) -> Ty {
        self.vars.push(VarInfo { bound: None, kind });
        Ty::Var(self.vars.len() - 1)
    }

    fn resolve(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        loop {
            match &t {
                Ty::Var(v) => match &self.vars[*v].bound {
                    Some(b) => t = b.clone(),
                    None => return t,
                },
                _ => return t,
            }
        }
    }

    fn zonk(&self, t: &Ty) -> Ty {
        match self.resolve(t) {
            Ty::List(e) => Ty::List(Box::new(self.zonk(&e))),
            Ty::Map(k, v) => Ty::Map(Box::new(self.zonk(&k)), Box::new(self.zonk(&v))),
            Ty::Set(e) => Ty::Set(Box::new(self.zonk(&e))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.zonk(t)).collect()),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|p| self.zonk(p)).collect(), Box::new(self.zonk(&r))),
            o => o,
        }
    }

    fn collect_vars(&self, t: &Ty, out: &mut Vec<usize>) {
        match self.resolve(t) {
            Ty::Var(v) => {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
            Ty::List(e) | Ty::Set(e) => self.collect_vars(&e, out),
            Ty::Tuple(ts) => ts.iter().for_each(|t| self.collect_vars(t, out)),
            Ty::Map(k, v) => {
                self.collect_vars(&k, out);
                self.collect_vars(&v, out);
            }
            Ty::Fn(ps, r) => {
                for p in &ps {
                    self.collect_vars(p, out);
                }
                self.collect_vars(&r, out);
            }
            _ => {}
        }
    }

    fn occurs(&self, v: usize, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Var(x) => x == v,
            Ty::List(e) | Ty::Set(e) => self.occurs(v, &e),
            Ty::Tuple(ts) => ts.iter().any(|t| self.occurs(v, t)),
            Ty::Map(k, w) => self.occurs(v, &k) || self.occurs(v, &w),
            Ty::Fn(ps, r) => ps.iter().any(|p| self.occurs(v, p)) || self.occurs(v, &r),
            _ => false,
        }
    }

    fn show(&self, t: &Ty) -> String {
        match self.resolve(t) {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "str".into(),
            Ty::Bool => "bool".into(),
            Ty::Unit => "unit".into(),
            Ty::Any => "any".into(),
            Ty::List(e) => format!("array[{}]", self.show(&e)),
            Ty::Map(k, v) => format!("map[{}, {}]", self.show(&k), self.show(&v)),
            Ty::Set(e) => format!("set[{}]", self.show(&e)),
            Ty::Adt(n) if n.starts_with("(tuple") => "a tuple".to_string(),
            Ty::Adt(n) if n.starts_with('\'') => n[1..].to_string(),
            Ty::Tuple(ts) => format!("({})", ts.iter().map(|t| self.show(t)).collect::<Vec<_>>().join(", ")),
            Ty::Adt(n) => n,
            Ty::Fn(ps, r) => {
                let a: Vec<String> = ps.iter().map(|p| self.show(p)).collect();
                format!("({}) -> {}", a.join(", "), self.show(&r))
            }
            Ty::Var(v) => match self.vars[v].kind {
                Kind::Free => "an unknown type".into(),
                Kind::Num => "a number or array".into(),
                Kind::NumOrStr => "a number or str".into(),
                Kind::Lit => "int".into(),
            },
        }
    }

    fn constrain(&mut self, t: &Ty, kind: Kind) -> Result<(), String> {
        if kind == Kind::Free {
            return Ok(());
        }
        match self.resolve(t) {
            Ty::Var(v) => {
                if rank(self.vars[v].kind) < rank(kind) {
                    self.vars[v].kind = kind;
                }
                Ok(())
            }
            Ty::Int | Ty::Float | Ty::Any => Ok(()),
            Ty::Str if kind == Kind::NumOrStr => Ok(()),
            Ty::List(e) if kind != Kind::Lit => self.constrain(&e, kind),
            other => {
                let want = match kind {
                    Kind::NumOrStr => "a number or str",
                    Kind::Num => "a number",
                    _ => "a number",
                };
                Err(format!("expected {}, found {}", want, self.show(&other)))
            }
        }
    }

    fn bind(&mut self, v: usize, t: &Ty) -> Result<(), String> {
        if self.occurs(v, t) {
            return Err("this would create an infinite type".into());
        }
        let k = self.vars[v].kind;
        self.constrain(t, k)?;
        self.vars[v].bound = Some(t.clone());
        Ok(())
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> Result<(), String> {
        let a = self.resolve(a);
        let b = self.resolve(b);
        match (&a, &b) {
            (Ty::Any, _) | (_, Ty::Any) => Ok(()),
            (Ty::Var(x), Ty::Var(y)) => {
                if x == y {
                    return Ok(());
                }
                if rank(self.vars[*x].kind) > rank(self.vars[*y].kind) {
                    self.vars[*y].kind = self.vars[*x].kind;
                }
                self.vars[*x].bound = Some(b.clone());
                Ok(())
            }
            (Ty::Var(x), t) => self.bind(*x, t),
            (t, Ty::Var(y)) => self.bind(*y, t),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Str, Ty::Str)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Unit, Ty::Unit) => Ok(()),
            (Ty::List(x), Ty::List(y)) => self.unify(x, y),
            (Ty::Set(x), Ty::Set(y)) => self.unify(x, y),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                self.unify(k1, k2)?;
                self.unify(v1, v2)
            }
            (Ty::Adt(x), Ty::Adt(y)) if x == y => Ok(()),
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => {
                for (p, q) in x.iter().zip(y.iter()) {
                    self.unify(p, q)?;
                }
                Ok(())
            }
            (Ty::Fn(p1, r1), Ty::Fn(p2, r2)) => {
                if p1.len() != p2.len() {
                    return Err(format!("expected {}, found {}", self.show(&a), self.show(&b)));
                }
                for (x, y) in p1.iter().zip(p2.iter()) {
                    self.unify(x, y)?;
                }
                self.unify(r1, r2)
            }
            _ => Err(format!("expected {}, found {}", self.show(&a), self.show(&b))),
        }
    }

    fn coerce(&mut self, expected: &Ty, found: &Ty) -> Result<(), String> {
        let e = self.resolve(expected);
        let f = self.resolve(found);
        match (&e, &f) {
            (Ty::Float, Ty::Int) => Ok(()),
            (Ty::Float, Ty::Var(v)) if self.vars[*v].kind == Kind::Lit => Ok(()),
            (Ty::List(a), Ty::List(b)) => self.coerce(a, b),
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => {
                for (p, q) in x.iter().zip(y.iter()) {
                    self.coerce(p, q)?;
                }
                Ok(())
            }
            _ => self.unify(&e, &f),
        }
    }

    fn join(&mut self, a: &Ty, b: &Ty) -> Result<Ty, String> {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        match (&ra, &rb) {
            (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) => Ok(Ty::Float),
            (Ty::List(x), Ty::List(y)) => {
                let j = self.join(x, y)?;
                Ok(Ty::List(Box::new(j)))
            }
            (Ty::Tuple(x), Ty::Tuple(y)) if x.len() == y.len() => {
                let mut out = Vec::new();
                for (p, q) in x.iter().zip(y.iter()) {
                    out.push(self.join(p, q)?);
                }
                Ok(Ty::Tuple(out))
            }
            _ => {
                self.unify(&ra, &rb)?;
                Ok(if matches!(ra, Ty::Any) { rb } else { ra })
            }
        }
    }

    fn instantiate(&mut self, sc: &Scheme) -> Ty {
        let mut m = HashMap::new();
        for v in &sc.vars {
            let k = self.vars[*v].kind;
            let nv = self.fresh(k);
            m.insert(*v, nv);
        }
        self.subst(&sc.ty, &m)
    }

    fn subst(&self, t: &Ty, m: &HashMap<usize, Ty>) -> Ty {
        match self.resolve(t) {
            Ty::Var(v) => m.get(&v).cloned().unwrap_or(Ty::Var(v)),
            Ty::List(e) => Ty::List(Box::new(self.subst(&e, m))),
            Ty::Set(e) => Ty::Set(Box::new(self.subst(&e, m))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.subst(t, m)).collect()),
            Ty::Map(k, v) => Ty::Map(Box::new(self.subst(&k, m)), Box::new(self.subst(&v, m))),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|p| self.subst(p, m)).collect(), Box::new(self.subst(&r, m))),
            o => o,
        }
    }

    fn env_free_vars(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for t in self.globals.values() {
            self.collect_vars(t, &mut out);
        }
        out
    }

    fn generalize(&self, t: &Ty) -> Scheme {
        let z = self.zonk(t);
        let mut vs = Vec::new();
        self.collect_vars(&z, &mut vs);
        let env = self.env_free_vars();
        vs.retain(|v| !env.contains(v));
        Scheme { vars: vs, ty: z }
    }

    fn ty_of(&mut self, t: &TypeExpr) -> Ty {
        if t.args.is_empty() {
            if let Some(v) = self.tparam_env.get(t.name.as_str()) {
                return v.clone();
            }
        }
        if t.name.starts_with("(tuple") {
            return Ty::Tuple(t.args.iter().map(|a| self.ty_of(a)).collect());
        }
        match t.name.as_str() {
            "int" => Ty::Int,
            "float" => Ty::Float,
            "str" => Ty::Str,
            "bool" => Ty::Bool,
            "unit" => Ty::Unit,
            "any" => Ty::Any,
            "map" if t.args.len() == 2 => {
                let k = self.ty_of(&t.args[0]);
                let v = self.ty_of(&t.args[1]);
                Ty::Map(Box::new(k), Box::new(v))
            }
            "set" if t.args.len() == 1 => {
                let e = self.ty_of(&t.args[0]);
                Ty::Set(Box::new(e))
            }
            "array" => {
                if t.args.len() == 1 {
                    let e = self.ty_of(&t.args[0]);
                    Ty::List(Box::new(e))
                } else {
                    self.diag(t.span, "E0105", "array needs one element type, like array[int]", None);
                    Ty::Any
                }
            }
            n if self.adts.contains_key(n) => Ty::Adt(n.to_string()),
            n => {
                let cands: Vec<String> = self.adts.keys().cloned().chain(["int", "float", "str", "bool", "array"].iter().map(|s| s.to_string())).collect();
                let sug = self.suggest_name(n, cands);
                let help = sug.as_ref().map(|c| format!("did you mean `{}`?", c));
                let fixes = sug.iter().map(|c| Self::replace_fix(t.span, n, c)).collect();
                self.diag_full(t.span, "E0105", format!("unknown type '{}'", n), help, Severity::Error, fixes);
                Ty::Any
            }
        }
    }

    fn suggest_name(&self, name: &str, mut cands: Vec<String>) -> Option<String> {
        cands.sort();
        cands.dedup();
        let limit = if name.chars().count() >= 4 { 2 } else { 1 };
        let mut best: Option<(usize, String)> = None;
        for c in cands {
            if c == name {
                continue;
            }
            let d = levenshtein(name, &c);
            if d <= limit && best.as_ref().map_or(true, |(bd, _)| d < *bd) {
                best = Some((d, c));
            }
        }
        best.map(|(_, c)| c)
    }

    fn replace_fix(span: Span, old: &str, new: &str) -> Fix {
        Fix {
            description: format!("replace `{}` with `{}`", old, new),
            machine_applicable: false,
            kind: FixKind::Replace { line: span.line, col: span.col, len: old.chars().count(), text: new.to_string() },
        }
    }

    fn visible_names(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for s in &self.scopes {
            v.extend(s.keys().cloned());
        }
        v.extend(self.frame.keys().cloned());
        v.extend(self.globals.keys().cloned());
        v.extend(self.fn_mono.keys().cloned());
        v.extend(self.fn_schemes.keys().cloned());
        v.extend(BUILTINS.iter().map(|s| s.to_string()));
        v.extend(self.ctors.keys().cloned());
        v
    }

    fn collect_decls(&mut self, p: &Program) {
        for item in &p.items {
            if let Item::Type(t) = item {
                if self.adts.contains_key(&t.name) {
                    self.diag(t.span, "E0301", format!("type '{}' is defined twice", t.name), None);
                    continue;
                }
                let names: Vec<String> = t.variants.iter().map(|v| v.name.clone()).collect();
                self.adts.insert(t.name.clone(), names);
            }
        }
        for item in &p.items {
            if let Item::Type(t) = item {
                for v in &t.variants {
                    if self.ctors.contains_key(&v.name) {
                        self.diag(v.span, "E0301", format!("constructor '{}' is defined twice", v.name), None);
                        continue;
                    }
                    let mut fields = Vec::new();
                    self.tparam_env = t.params.iter().map(|n| (n.clone(), Ty::Any)).collect();
                    for f in &v.fields {
                        let ty = match &f.ty {
                            Some(te) => self.ty_of(te),
                            None => Ty::Any,
                        };
                        fields.push((f.name.clone(), ty));
                    }
                    self.tparam_env.clear();
                    self.ctors.insert(v.name.clone(), CtorSig { ty: t.name.clone(), fields });
                }
            }
        }
        let mut seen: HashSet<String> = HashSet::new();
        for item in &p.items {
            if let Item::Fn(f) = item {
                if !seen.insert(f.name.clone()) {
                    self.diag(f.span, "E0301", format!("function '{}' is defined twice", f.name), None);
                }
            }
        }
    }

    fn collect_globals(&mut self, p: &Program) {
        let mut names: Vec<String> = Vec::new();
        for item in &p.items {
            if let Item::Stmt(s) = item {
                walk_stmt(
                    s,
                    &mut |_e: &Expr| {},
                    &mut |st: &Stmt| match st {
                        Stmt::Let { name, .. } | Stmt::Assign { name, .. } | Stmt::AssignIndex { name, .. } => names.push(name.clone()),
                        Stmt::For { var, .. } => names.push(var.clone()),
                        _ => {}
                    },
                );
            }
        }
        for n in names {
            if !self.globals.contains_key(&n) {
                let v = self.fresh(Kind::Free);
                self.globals.insert(n.clone(), v);
                self.global_order.push(n);
            }
        }
    }

    fn fn_order(&self, p: &Program) -> Vec<Vec<FnDecl>> {
        let mut fns: Vec<&FnDecl> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for item in &p.items {
            if let Item::Fn(f) = item {
                if seen.insert(f.name.as_str()) {
                    fns.push(f);
                }
            }
        }
        let index: HashMap<&str, usize> = fns.iter().enumerate().map(|(i, f)| (f.name.as_str(), i)).collect();
        let mut deps: Vec<Vec<usize>> = Vec::new();
        for f in &fns {
            let mut used: HashSet<String> = HashSet::new();
            walk_block(
                &f.body,
                &mut |e: &Expr| {
                    if let ExprKind::Ident(n) = &e.kind {
                        used.insert(n.clone());
                    }
                },
                &mut |_s: &Stmt| {},
            );
            let mut d: Vec<usize> = used.iter().filter_map(|n| index.get(n.as_str()).copied()).collect();
            d.sort();
            deps.push(d);
        }
        struct T<'a> {
            deps: &'a Vec<Vec<usize>>,
            idx: Vec<Option<usize>>,
            low: Vec<usize>,
            on: Vec<bool>,
            stack: Vec<usize>,
            counter: usize,
            out: Vec<Vec<usize>>,
        }
        fn visit(t: &mut T, v: usize) {
            t.idx[v] = Some(t.counter);
            t.low[v] = t.counter;
            t.counter += 1;
            t.stack.push(v);
            t.on[v] = true;
            let ds = t.deps[v].clone();
            for w in ds {
                if t.idx[w].is_none() {
                    visit(t, w);
                    t.low[v] = t.low[v].min(t.low[w]);
                } else if t.on[w] {
                    t.low[v] = t.low[v].min(t.idx[w].unwrap());
                }
            }
            if t.low[v] == t.idx[v].unwrap() {
                let mut comp = Vec::new();
                loop {
                    let w = t.stack.pop().unwrap();
                    t.on[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                comp.sort();
                t.out.push(comp);
            }
        }
        let n = fns.len();
        let mut t = T {
            deps: &deps,
            idx: vec![None; n],
            low: vec![0; n],
            on: vec![false; n],
            stack: Vec::new(),
            counter: 0,
            out: Vec::new(),
        };
        for v in 0..n {
            if t.idx[v].is_none() {
                visit(&mut t, v);
            }
        }
        t.out.iter().map(|comp| comp.iter().map(|i| fns[*i].clone()).collect()).collect()
    }

    fn infer_group(&mut self, group: &[FnDecl]) {
        let mut monos: Vec<(Vec<Ty>, Ty)> = Vec::new();
        let mut envs: Vec<HashMap<String, Ty>> = Vec::new();
        for f in group {
            let mut env: HashMap<String, Ty> = HashMap::new();
            for tp in &f.tparams {
                let v = self.fresh(Kind::Free);
                env.insert(tp.clone(), v);
            }
            self.tparam_env = env.clone();
            envs.push(env);
            let mut ps = Vec::new();
            for p in &f.params {
                let t = match &p.ty {
                    Some(te) => self.ty_of(te),
                    None => self.fresh(Kind::Free),
                };
                ps.push(t);
            }
            let r = match &f.ret {
                Some(te) => self.ty_of(te),
                None => self.fresh(Kind::Free),
            };
            self.fn_mono.insert(f.name.clone(), Ty::Fn(ps.clone(), Box::new(r.clone())));
            monos.push((ps, r));
        }
        self.tparam_env.clear();
        for env in &envs {
            for (name, v) in env {
                if let Ty::Var(i) = v {
                    self.vars[*i].bound = Some(Ty::Adt(format!("'{}", name)));
                }
            }
        }
        for (gi, (f, (ps, r))) in group.iter().zip(monos.iter()).enumerate() {
            self.tparam_env = envs[gi].clone();
            self.in_fn = true;
            self.loop_depth = 0;
            self.cur_fn = f.name.clone();
            self.frame = HashMap::new();
            self.scopes.clear();
            for (p, t) in f.params.iter().zip(ps.iter()) {
                self.frame.insert(p.name.clone(), t.clone());
            }
            self.ret = Some(r.clone());
            let body_ty = self.infer_block(&f.body, true);
            if let Err(_) = self.coerce(r, &body_ty) {
                let msg = format!(
                    "function `{}` returns {}, but its body produces {}",
                    f.name,
                    self.show(r),
                    self.show(&body_ty)
                );
                self.diag(f.span, "E0101", msg, Some("every path through the function must produce the same type".into()));
            }
            self.tparam_env.clear();
            self.in_fn = false;
            self.ret = None;
            self.frame = HashMap::new();
        }
        let mut rigid: HashMap<String, Ty> = HashMap::new();
        for env in &envs {
            for (name, v) in env {
                if let Ty::Var(i) = v {
                    self.vars[*i].bound = None;
                    rigid.insert(format!("'{}", name), v.clone());
                }
            }
        }
        let mut gen: Vec<(String, Scheme)> = Vec::new();
        for f in group {
            let t = self.fn_mono.get(&f.name).cloned().unwrap();
            let t = if rigid.is_empty() { t } else { self.unrigid(&t, &rigid) };
            gen.push((f.name.clone(), self.generalize(&t)));
        }
        for (n, s) in gen {
            self.fn_mono.remove(&n);
            self.fn_schemes.insert(n, s);
        }
    }

    fn unrigid(&mut self, t: &Ty, map: &HashMap<String, Ty>) -> Ty {
        match self.zonk(t) {
            Ty::Adt(n) => map.get(&n).cloned().unwrap_or(Ty::Adt(n)),
            Ty::List(e) => Ty::List(Box::new(self.unrigid(&e, map))),
            Ty::Set(e) => Ty::Set(Box::new(self.unrigid(&e, map))),
            Ty::Map(k, v) => Ty::Map(Box::new(self.unrigid(&k, map)), Box::new(self.unrigid(&v, map))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|x| self.unrigid(x, map)).collect()),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|x| self.unrigid(x, map)).collect(), Box::new(self.unrigid(&r, map))),
            other => other,
        }
    }

    fn lookup(&mut self, name: &str, span: Span) -> Option<Ty> {
        for s in self.scopes.iter().rev() {
            if let Some(t) = s.get(name) {
                return Some(t.clone());
            }
        }
        if self.in_fn {
            if let Some(t) = self.frame.get(name) {
                return Some(t.clone());
            }
        }
        let mut pending_global = false;
        if let Some(t) = self.globals.get(name) {
            if self.in_fn || self.defined.contains(name) {
                return Some(t.clone());
            }
            pending_global = true;
        }
        if let Some(t) = self.fn_mono.get(name) {
            return Some(t.clone());
        }
        if let Some(sc) = self.fn_schemes.get(name).cloned() {
            return Some(self.instantiate(&sc));
        }
        if is_builtin(name) {
            return Some(self.builtin_value_ty(name));
        }
        if let Some(sig) = self.ctors.get(name) {
            let adt = Ty::Adt(sig.ty.clone());
            let fields: Vec<Ty> = sig.fields.iter().map(|(_, t)| t.clone()).collect();
            return Some(if fields.is_empty() { adt } else { Ty::Fn(fields, Box::new(adt)) });
        }
        if pending_global {
            self.diag(
                span,
                "E0110",
                format!("'{}' is used before it is assigned", name),
                Some(format!("assign `{}` earlier in the file, before this line", name)),
            );
            return Some(Ty::Any);
        }
        None
    }

    fn check_bounds(&mut self, p: &Program) {
        for (ty, tr, span) in std::mem::take(&mut self.obligations) {
            let name = match self.resolve(&ty) {
                Ty::Int => "int".to_string(),
                Ty::Float => "float".to_string(),
                Ty::Str => "str".to_string(),
                Ty::Bool => "bool".to_string(),
                Ty::List(_) => "array".to_string(),
                Ty::Map(..) => "map".to_string(),
                Ty::Set(_) => "set".to_string(),
                Ty::Fn(..) => "function".to_string(),
                Ty::Adt(n) if !n.starts_with('\'') => n,
                Ty::Var(v) if self.vars[v].kind == Kind::Lit => "int".to_string(),
                _ => continue,
            };
            if !p.traits.iter().any(|t| t.name == tr) {
                self.diag(span, "E0114", format!("unknown trait '{}' in a bound", tr), None);
            } else if !p.impls.iter().any(|i| i.ty == name && i.trait_name.as_deref() == Some(tr.as_str())) {
                self.diag(span, "E0114", format!("{} does not implement the trait {}", name, tr), Some(format!("add: impl {} for {}", tr, name)));
            }
        }
    }

    fn resolves_to_builtin(&self, name: &str) -> bool {
        if !is_builtin(name) {
            return false;
        }
        for s in &self.scopes {
            if s.contains_key(name) {
                return false;
            }
        }
        if self.in_fn && self.frame.contains_key(name) {
            return false;
        }
        if self.globals.contains_key(name) && (self.in_fn || self.defined.contains(name)) {
            return false;
        }
        !(self.fn_mono.contains_key(name) || self.fn_schemes.contains_key(name))
    }

    fn builtin_value_ty(&mut self, name: &str) -> Ty {
        let list = |t: Ty| Ty::List(Box::new(t));
        let f = |a: Vec<Ty>, r: Ty| Ty::Fn(a, Box::new(r));
        let matrix = list(list(Ty::Float));
        match name {
            "read_file" => return f(vec![Ty::Str], Ty::Str),
            "write_file" | "append_file" => return f(vec![Ty::Str, Ty::Str], Ty::Unit),
            "file_exists" => return f(vec![Ty::Str], Ty::Bool),
            "list_dir" => return f(vec![Ty::Str], list(Ty::Str)),
            "make_dir" | "remove_file" => return f(vec![Ty::Str], Ty::Unit),
            "now" | "monotonic" | "random" => return f(vec![], Ty::Float),
            "sleep" => return f(vec![Ty::Float], Ty::Unit),
            "format_time" => return f(vec![Ty::Float], Ty::Str),
            "seed" | "exit" => return f(vec![Ty::Int], Ty::Unit),
            "randint" => return f(vec![Ty::Int, Ty::Int], Ty::Int),
            "shuffle" => {
                let a = self.fresh(Kind::Free);
                return f(vec![list(a.clone())], list(a));
            }
            "choice" => {
                let a = self.fresh(Kind::Free);
                return f(vec![list(a.clone())], a);
            }
            "gamma" | "lgamma" | "erf" | "erfc" => return f(vec![Ty::Float], Ty::Float),
            "regex_match" => return f(vec![Ty::Str, Ty::Str], Ty::Bool),
            "regex_find_all" | "regex_groups" | "regex_split" => return f(vec![Ty::Str, Ty::Str], list(Ty::Str)),
            "regex_replace" => return f(vec![Ty::Str, Ty::Str, Ty::Str], Ty::Str),
            "lines" | "words" => return f(vec![Ty::Str], list(Ty::Str)),
            "json_parse" => return f(vec![Ty::Str], Ty::Any),
            "json_stringify" => return f(vec![Ty::Any], Ty::Str),
            "is_null" => return f(vec![Ty::Any], Ty::Bool),
            "args" => return f(vec![], list(Ty::Str)),
            "env" | "http_get" => return f(vec![Ty::Str], Ty::Str),
            "http_post" => return f(vec![Ty::Str, Ty::Str, Ty::Str], Ty::Str),
            "run_process" => return f(vec![Ty::Str, list(Ty::Str)], Ty::Any),
            "dot" => return f(vec![Ty::Any, Ty::Any], Ty::Float),
            "transpose" | "inverse" => return f(vec![Ty::Any], matrix),
            "matmul" => return f(vec![Ty::Any, Ty::Any], matrix),
            "solve" => return f(vec![Ty::Any, Ty::Any], list(Ty::Float)),
            "det" | "mean" | "variance" | "stdev" | "norm" => return f(vec![Ty::Any], Ty::Float),
            "identity" => return f(vec![Ty::Int], matrix),
            "zeros" => return f(vec![Ty::Int], list(Ty::Float)),
            "linspace" => return f(vec![Ty::Float, Ty::Float, Ty::Int], list(Ty::Float)),
            "assert_eq" => return f(vec![Ty::Any, Ty::Any], Ty::Unit),
            _ => {}
        }
        match name {
            "len" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Int)),
            "sum" => {
                let a = self.fresh(Kind::Num);
                Ty::Fn(vec![Ty::List(Box::new(a.clone()))], Box::new(a))
            }
            "map" => {
                let a = self.fresh(Kind::Free);
                let b = self.fresh(Kind::Free);
                Ty::Fn(
                    vec![Ty::List(Box::new(a.clone())), Ty::Fn(vec![a], Box::new(b.clone()))],
                    Box::new(Ty::List(Box::new(b))),
                )
            }
            "filter" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(
                    vec![Ty::List(Box::new(a.clone())), Ty::Fn(vec![a.clone()], Box::new(Ty::Bool))],
                    Box::new(Ty::List(Box::new(a))),
                )
            }
            "range" => Ty::Fn(vec![Ty::Int], Box::new(Ty::List(Box::new(Ty::Int)))),
            "str" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Str)),
            "int" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Int)),
            "float" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Float)),
            "abs" => {
                let a = self.fresh(Kind::Num);
                Ty::Fn(vec![a.clone()], Box::new(a))
            }
            "sqrt" => Ty::Fn(vec![Ty::Float], Box::new(Ty::Float)),
            "floor" | "ceil" | "round" => Ty::Fn(vec![Ty::Float], Box::new(Ty::Int)),
            "idiv" => Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int)),
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "exp" | "ln" | "log10" | "log2" => {
                Ty::Fn(vec![Ty::Float], Box::new(Ty::Float))
            }
            "panic" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Any)),
            "__is_kind" => Ty::Fn(vec![Ty::Any, Ty::Str], Box::new(Ty::Bool)),
            "__kind" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Str)),
            "__any" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Any)),
            "set" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::List(Box::new(a.clone()))], Box::new(Ty::Set(Box::new(a))))
            }
            "keys" | "values" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                let r = if name == "keys" { k.clone() } else { v.clone() };
                Ty::Fn(vec![Ty::Map(Box::new(k), Box::new(v))], Box::new(Ty::List(Box::new(r))))
            }
            "items" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::Map(Box::new(k.clone()), Box::new(v.clone()))], Box::new(Ty::List(Box::new(Ty::Tuple(vec![k, v])))))
            }
            "to_list" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::Set(Box::new(a.clone()))], Box::new(Ty::List(Box::new(a))))
            }
            "put" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                let m = Ty::Map(Box::new(k.clone()), Box::new(v.clone()));
                Ty::Fn(vec![m.clone(), k, v], Box::new(m))
            }
            "get_or" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::Map(Box::new(k.clone()), Box::new(v.clone())), k, v.clone()], Box::new(v))
            }
            "merge" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                let m = Ty::Map(Box::new(k), Box::new(v));
                Ty::Fn(vec![m.clone(), m.clone()], Box::new(m))
            }
            "add" => {
                let a = self.fresh(Kind::Free);
                let s = Ty::Set(Box::new(a.clone()));
                Ty::Fn(vec![s.clone(), a], Box::new(s))
            }
            "union" | "intersect" | "difference" => {
                let a = self.fresh(Kind::Free);
                let s = Ty::Set(Box::new(a));
                Ty::Fn(vec![s.clone(), s.clone()], Box::new(s))
            }
            "has" | "remove" => Ty::Fn(vec![Ty::Any, Ty::Any], Box::new(if name == "has" { Ty::Bool } else { Ty::Any })),
            "__set_field" | "__set_index" => Ty::Fn(vec![Ty::Any, Ty::Any, Ty::Any], Box::new(Ty::Any)),
            "__can_int" | "__can_float" => Ty::Fn(vec![Ty::Str], Box::new(Ty::Bool)),
            "__is_fail" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Bool)),
            "__payload" => Ty::Fn(vec![Ty::Any], Box::new(Ty::Any)),
            "__fmt" => Ty::Fn(vec![Ty::Any, Ty::Str], Box::new(Ty::Str)),
            "__slice" => Ty::Fn(vec![Ty::Any, Ty::Int, Ty::Int], Box::new(Ty::Any)),
            "atan2" | "hypot" => Ty::Fn(vec![Ty::Float, Ty::Float], Box::new(Ty::Float)),
            "trunc" => Ty::Fn(vec![Ty::Float], Box::new(Ty::Int)),
            "sign" => Ty::Fn(vec![Ty::Float], Box::new(Ty::Int)),
            "clamp" => Ty::Fn(vec![Ty::Float, Ty::Float, Ty::Float], Box::new(Ty::Float)),
            "upper" | "lower" | "trim" => Ty::Fn(vec![Ty::Str], Box::new(Ty::Str)),
            "split" => Ty::Fn(vec![Ty::Str, Ty::Str], Box::new(Ty::List(Box::new(Ty::Str)))),
            "join" => Ty::Fn(vec![Ty::List(Box::new(Ty::Str)), Ty::Str], Box::new(Ty::Str)),
            "replace" => Ty::Fn(vec![Ty::Str, Ty::Str, Ty::Str], Box::new(Ty::Str)),
            "contains" => Ty::Fn(vec![Ty::Any, Ty::Any], Box::new(Ty::Bool)),
            "starts_with" | "ends_with" => Ty::Fn(vec![Ty::Str, Ty::Str], Box::new(Ty::Bool)),
            "find" => Ty::Fn(vec![Ty::Str, Ty::Str], Box::new(Ty::Int)),
            "repeat" => Ty::Fn(vec![Ty::Str, Ty::Int], Box::new(Ty::Str)),
            "chars" => Ty::Fn(vec![Ty::Str], Box::new(Ty::List(Box::new(Ty::Str)))),
            "parse_int" => Ty::Fn(vec![Ty::Str], Box::new(Ty::Int)),
            "parse_float" => Ty::Fn(vec![Ty::Str], Box::new(Ty::Float)),
            "slice" => Ty::Fn(vec![Ty::Any, Ty::Int, Ty::Int], Box::new(Ty::Any)),
            "concat" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![a.clone(), a.clone()], Box::new(a))
            }
            "index_of" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::List(Box::new(a.clone())), a], Box::new(Ty::Int))
            }
            "fold" => {
                let a = self.fresh(Kind::Free);
                let b = self.fresh(Kind::Free);
                Ty::Fn(
                    vec![Ty::List(Box::new(a.clone())), b.clone(), Ty::Fn(vec![b.clone(), a], Box::new(b.clone()))],
                    Box::new(b),
                )
            }
            "any" | "all" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::List(Box::new(a.clone())), Ty::Fn(vec![a], Box::new(Ty::Bool))], Box::new(Ty::Bool))
            }
            "sort" | "reverse" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(vec![Ty::List(Box::new(a.clone()))], Box::new(Ty::List(Box::new(a))))
            }
            "append" => {
                let a = self.fresh(Kind::Free);
                Ty::Fn(
                    vec![Ty::List(Box::new(a.clone())), a.clone()],
                    Box::new(Ty::List(Box::new(a))),
                )
            }
            _ => Ty::Any,
        }
    }

    fn assign(&mut self, name: &str, vt: Ty, span: Span) {
        if self.const_names.contains(name) {
            let key = (name.to_string(), span.line, span.col);
            if !self.const_pending.remove(&key) {
                self.diag(span, "E0112", format!("cannot assign to the constant '{}'", name), Some("a constant is set once, where it is declared".into()));
                return;
            }
        }
        if self.in_fn {
            if let Some(old) = self.frame.get(name).cloned() {
                if self.coerce(&old, &vt).is_err() {
                    let msg = format!("'{}' holds {}, but this assigns {}", name, self.show(&old), self.show(&vt));
                    self.diag(span, "E0101", msg, Some("use a different variable name for a value of a different type".into()));
                }
            } else {
                self.frame.insert(name.to_string(), vt);
            }
        } else {
            let g = match self.globals.get(name).cloned() {
                Some(g) => g,
                None => {
                    let v = self.fresh(Kind::Free);
                    self.globals.insert(name.to_string(), v.clone());
                    self.global_order.push(name.to_string());
                    v
                }
            };
            if self.coerce(&g, &vt).is_err() {
                let msg = format!("'{}' holds {}, but this assigns {}", name, self.show(&g), self.show(&vt));
                self.diag(span, "E0101", msg, Some("use a different variable name for a value of a different type".into()));
            }
            self.defined.insert(name.to_string());
        }
    }

    fn expect_bool(&mut self, t: &Ty, span: Span, what: &str) {
        if self.coerce(&Ty::Bool, t).is_err() {
            let numeric = match self.resolve(t) {
                Ty::Int | Ty::Float => true,
                Ty::Var(v) => matches!(self.vars[v].kind, Kind::Num | Kind::Lit),
                _ => false,
            };
            let help = if numeric {
                Some("write an explicit comparison, for example `x != 0`".to_string())
            } else {
                None
            };
            let msg = format!("{} must be bool, found {}", what, self.show(t));
            self.diag(span, "E0106", msg, help);
        }
    }

    fn infer_block(&mut self, b: &Block, used: bool) -> Ty {
        let n = b.len();
        let mut last = Ty::Unit;
        for (i, s) in b.iter().enumerate() {
            last = self.infer_stmt(s, used && i + 1 == n);
        }
        last
    }

    fn infer_stmt(&mut self, s: &Stmt, used: bool) -> Ty {
        match s {
            Stmt::Let { name, ty, value, span } => {
                let vt = self.infer(value, true);
                let t = match ty {
                    Some(te) => {
                        let want = self.ty_of(te);
                        if self.coerce(&want, &vt).is_err() {
                            let msg = format!("`{}` is declared {}, but the value is {}", name, self.show(&want), self.show(&vt));
                            self.diag(value.span, "E0101", msg, None);
                        }
                        want
                    }
                    None => vt,
                };
                self.assign(name, t, *span);
                Ty::Unit
            }
            Stmt::Assign { name, value, span } => {
                let vt = self.infer(value, true);
                self.assign(name, vt, *span);
                Ty::Unit
            }
            Stmt::AssignIndex { name, indices, value, span } => {
                if self.const_names.contains(name.as_str()) {
                    self.diag(*span, "E0112", format!("cannot assign into the constant '{}'", name), Some("a constant is set once, where it is declared".into()));
                }
                let vt = self.infer(value, true);
                let mut t = self.infer(&Expr { kind: ExprKind::Ident(name.clone()), span: *span }, true);
                for i in indices {
                    let it = self.infer(i, true);
                    if let Ty::Var(_) = self.resolve(&t) {
                        if matches!(self.resolve(&it), Ty::Str | Ty::Bool | Ty::Adt(_) | Ty::Tuple(_)) {
                            let v = self.fresh(Kind::Free);
                            let _ = self.unify(&t, &Ty::Map(Box::new(it.clone()), Box::new(v)));
                        }
                    }
                    if let Ty::Map(k, v) = self.resolve(&t) {
                        if self.coerce(&k, &it).is_err() {
                            let msg = format!("this map has {} keys, but the key is {}", self.show(&k), self.show(&it));
                            self.diag(i.span, "E0101", msg, None);
                        }
                        t = *v;
                        continue;
                    }
                    if self.coerce(&Ty::Int, &it).is_err() {
                        let msg = format!("an array index must be an int, found {}", self.show(&it));
                        self.diag(i.span, "E0101", msg, None);
                    }
                    t = match self.resolve(&t) {
                        Ty::List(e) => *e,
                        Ty::Any => Ty::Any,
                        Ty::Var(_) => {
                            let e = self.fresh(Kind::Free);
                            if self.coerce(&Ty::List(Box::new(e.clone())), &t).is_err() {
                                let msg = format!("cannot assign into an element of {}", self.show(&t));
                                self.diag(*span, "E0109", msg, None);
                            }
                            e
                        }
                        other => {
                            let msg = format!("cannot assign into an element of {}", self.show(&other));
                            self.diag(*span, "E0109", msg, None);
                            Ty::Any
                        }
                    };
                }
                if self.coerce(&t, &vt).is_err() {
                    let msg = format!("this element is {}, but the value is {}", self.show(&t), self.show(&vt));
                    self.diag(value.span, "E0101", msg, None);
                }
                Ty::Unit
            }
            Stmt::Return { value, span } => {
                let vt = match value {
                    Some(e) => self.infer(e, true),
                    None => Ty::Unit,
                };
                match self.ret.clone() {
                    Some(r) if self.in_fn => {
                        if self.coerce(&r, &vt).is_err() {
                            let msg = format!(
                                "`{}` returns {}, but this returns {}",
                                self.cur_fn,
                                self.show(&r),
                                self.show(&vt)
                            );
                            self.diag(*span, "E0101", msg, None);
                        }
                    }
                    _ => self.diag(*span, "E0107", "'return' outside of a function", None),
                }
                self.fresh(Kind::Free)
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    let word = if matches!(s, Stmt::Break { .. }) { "break" } else { "continue" };
                    let msg = format!("'{}' outside of a loop", word);
                    self.diag(*span, "E0111", msg, Some("use it inside a `while` or `for` loop".to_string()));
                }
                self.fresh(Kind::Free)
            }
            Stmt::While { cond, body, .. } => {
                let ct = self.infer(cond, true);
                self.expect_bool(&ct, cond.span, "the condition of `while`");
                self.loop_depth += 1;
                self.infer_block(body, false);
                self.loop_depth -= 1;
                Ty::Unit
            }
            Stmt::For { var, iter, body, span } => {
                let it = self.infer(iter, true);
                let elem = match self.resolve(&it) {
                    Ty::List(e) => *e,
                    Ty::Map(k, _) => *k,
                    Ty::Set(e) => *e,
                    Ty::Str => Ty::Str,
                    Ty::Any => Ty::Any,
                    Ty::Var(_) => {
                        let e = self.fresh(Kind::Free);
                        if self.unify(&it, &Ty::List(Box::new(e.clone()))).is_err() {
                            let msg = format!("cannot loop over {}", self.show(&it));
                            self.diag(iter.span, "E0109", msg, None);
                            Ty::Any
                        } else {
                            e
                        }
                    }
                    other => {
                        let msg = format!("cannot loop over {}", self.show(&other));
                        self.diag(iter.span, "E0109", msg, None);
                        Ty::Any
                    }
                };
                self.assign(var, elem, *span);
                self.loop_depth += 1;
                self.infer_block(body, false);
                self.loop_depth -= 1;
                Ty::Unit
            }
            Stmt::Expr(e) => self.infer(e, used),
        }
    }

    fn infer(&mut self, e: &Expr, used: bool) -> Ty {
        let span = e.span;
        match &e.kind {
            ExprKind::Lambda { .. } | ExprKind::Record { .. } | ExprKind::Try(_) => Ty::Any,
            ExprKind::Int(_) => self.fresh(Kind::Lit),
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(_) => Ty::Str,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.infer(x, true);
                    }
                }
                Ty::Str
            }
            ExprKind::Ident(n) => match self.lookup(n, span) {
                Some(t) => t,
                None => {
                    let cands = self.visible_names();
                    let sug = self.suggest_name(n, cands);
                    let help = sug.as_ref().map(|c| format!("did you mean `{}`?", c));
                    let fixes = sug.iter().map(|c| Self::replace_fix(span, n, c)).collect();
                    self.diag_full(span, "E0102", format!("undefined name '{}'", n), help, Severity::Error, fixes);
                    Ty::Any
                }
            },
            ExprKind::List(xs) => {
                if xs.is_empty() {
                    let v = self.fresh(Kind::Free);
                    return Ty::List(Box::new(v));
                }
                let mut acc = self.infer(&xs[0], true);
                for x in &xs[1..] {
                    let t = self.infer(x, true);
                    match self.join(&acc, &t) {
                        Ok(j) => acc = j,
                        Err(m) => {
                            self.diag(x.span, "E0101", format!("array elements must have the same type: {}", m), None);
                        }
                    }
                }
                Ty::List(Box::new(acc))
            }
            ExprKind::Unary { op, expr } => {
                let t = self.infer(expr, true);
                match op {
                    UnOp::Not => {
                        self.expect_bool(&t, expr.span, "the operand of `not`");
                        Ty::Bool
                    }
                    UnOp::Neg => {
                        if let Err(m) = self.constrain(&t, Kind::Num) {
                            self.diag(span, "E0106", format!("cannot negate: {}", m), None);
                        }
                        t
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let a = self.infer(lhs, true);
                let b = self.infer(rhs, true);
                match op {
                    BinOp::And | BinOp::Or => {
                        self.expect_bool(&a, lhs.span, &format!("the left side of `{}`", op.symbol()));
                        self.expect_bool(&b, rhs.span, &format!("the right side of `{}`", op.symbol()));
                        Ty::Bool
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        self.compare(*op, &a, &b, span)
                    }
                    _ => self.arith(*op, &a, &b, span),
                }
            }
            ExprKind::Pipe { lhs, rhs } => {
                let lt = self.infer(lhs, true);
                match &rhs.kind {
                    ExprKind::Call { callee, args } => self.infer_call(callee, Some((lt, lhs.span)), args, rhs.span),
                    _ => self.infer_call(rhs, Some((lt, lhs.span)), &[], rhs.span),
                }
            }
            ExprKind::Call { callee, args } => self.infer_call(callee, None, args, span),
            ExprKind::Index { target, index } => {
                let t = self.infer(target, true);
                let i = self.infer(index, true);
                if let Ty::Var(_) = self.resolve(&t) {
                    if matches!(self.resolve(&i), Ty::Str | Ty::Bool | Ty::Adt(_) | Ty::Tuple(_)) {
                        let v = self.fresh(Kind::Free);
                        let _ = self.unify(&t, &Ty::Map(Box::new(i.clone()), Box::new(v.clone())));
                        return v;
                    }
                }
                if let Ty::Map(k, v) = self.resolve(&t) {
                    if self.coerce(&k, &i).is_err() {
                        let msg = format!("this map has {} keys, but the key is {}", self.show(&k), self.show(&i));
                        self.diag(index.span, "E0101", msg, None);
                    }
                    return *v;
                }
                if let Err(m) = self.coerce(&Ty::Int, &i) {
                    self.diag(index.span, "E0101", format!("array index must be int: {}", m), None);
                }
                match self.resolve(&t) {
                    Ty::List(el) => *el,
                    Ty::Str => Ty::Str,
                    Ty::Any => Ty::Any,
                    Ty::Var(_) => {
                        let el = self.fresh(Kind::Free);
                        if self.unify(&t, &Ty::List(Box::new(el.clone()))).is_err() {
                            let msg = format!("cannot index {}", self.show(&t));
                            self.diag(span, "E0109", msg, None);
                            return Ty::Any;
                        }
                        el
                    }
                    other => {
                        let msg = format!("cannot index {}", self.show(&other));
                        self.diag(span, "E0109", msg, None);
                        Ty::Any
                    }
                }
            }
            ExprKind::Field { target, name } => {
                let t = self.infer(target, true);
                self.field_ty(&t, name, span)
            }
            ExprKind::If { cond, then, otherwise } => {
                let ct = self.infer(cond, true);
                self.expect_bool(&ct, cond.span, "the condition of `if`");
                match otherwise {
                    None => {
                        self.infer_block(then, false);
                        Ty::Unit
                    }
                    Some(o) => {
                        let tt = self.infer_block(then, used);
                        let ot = self.infer_block(o, used);
                        if !used {
                            return Ty::Unit;
                        }
                        match self.join(&tt, &ot) {
                            Ok(j) => j,
                            Err(_) => {
                                let msg = format!(
                                    "`if` branches have different types: {} and {}",
                                    self.show(&tt),
                                    self.show(&ot)
                                );
                                self.diag(
                                    span,
                                    "E0104",
                                    msg,
                                    Some("make both branches produce the same type, or use the `if` only as a statement".into()),
                                );
                                Ty::Any
                            }
                        }
                    }
                }
            }
            ExprKind::Match { scrutinee, arms } => self.infer_match(scrutinee, arms, span, used),
        }
    }

    fn field_ty(&mut self, t: &Ty, name: &str, span: Span) -> Ty {
        let mut target = self.resolve(t);
        if let Ty::Var(_) = target {
            let mut owners: Vec<String> = Vec::new();
            let mut tnames: Vec<&String> = self.adts.keys().collect();
            tnames.sort();
            for tn in tnames {
                let has = self.adts[tn]
                    .iter()
                    .any(|c| self.ctors.get(c).map_or(false, |s| s.fields.iter().any(|(f, _)| f == name)));
                if has {
                    owners.push(tn.clone());
                }
            }
            if !owners.is_empty() && name.starts_with('_') && name[1..].chars().all(|c| c.is_ascii_digit()) && owners.iter().all(|o| o.starts_with("(tuple")) {
                return Ty::Any;
            }
            if owners.len() == 1 {
                let adt = Ty::Adt(owners[0].clone());
                let _ = self.unify(&target, &adt);
                target = adt;
            } else {
                self.diag(
                    span,
                    "E0108",
                    format!("cannot tell which type has the field '{}'", name),
                    Some("add a type annotation to the value".into()),
                );
                return Ty::Any;
            }
        }
        match target {
            Ty::Tuple(ts) => match name.strip_prefix('_').and_then(|i| i.parse::<usize>().ok()).and_then(|i| ts.get(i)) {
                Some(t) => t.clone(),
                None => {
                    self.diag(span, "E0108", format!("this tuple has {} elements, so it has no field '{}'", ts.len(), name.trim_start_matches('_')), None);
                    Ty::Any
                }
            },
            Ty::Adt(tn) => {
                let ctor_names = self.adts.get(&tn).cloned().unwrap_or_default();
                let mut found: Option<Ty> = None;
                let mut lacking: Vec<String> = Vec::new();
                for c in &ctor_names {
                    let ft = self
                        .ctors
                        .get(c)
                        .and_then(|s| s.fields.iter().find(|(f, _)| f == name).map(|(_, t)| t.clone()));
                    match ft {
                        Some(ft) => {
                            if found.is_none() {
                                found = Some(ft);
                            }
                        }
                        None => lacking.push(c.clone()),
                    }
                }
                match found {
                    None => {
                        self.diag(span, "E0108", format!("{} has no field '{}'", tn, name), None);
                        Ty::Any
                    }
                    Some(ft) => {
                        if !lacking.is_empty() {
                            self.diag(
                                span,
                                "E0108",
                                format!("not every variant of {} has the field '{}' ({} lacks it)", tn, name, lacking.join(", ")),
                                Some("use `match` to handle each variant".into()),
                            );
                        }
                        ft
                    }
                }
            }
            Ty::Any => Ty::Any,
            other => {
                let msg = format!("{} has no fields", self.show(&other));
                self.diag(span, "E0108", msg, None);
                Ty::Any
            }
        }
    }

    fn arith(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) -> Ty {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        let kind = if op == BinOp::Add { Kind::NumOrStr } else { Kind::Num };
        let is_lit = |c: &Checker, t: &Ty| matches!(t, Ty::Var(v) if c.vars[*v].kind == Kind::Lit);
        let bad = |c: &mut Checker| -> Ty {
            let msg = format!("cannot apply '{}' to {} and {}", op.symbol(), c.show(&ra), c.show(&rb));
            let help = if op == BinOp::Add && (matches!(ra, Ty::Str) || matches!(rb, Ty::Str)) {
                Some("convert with `str(x)`, or use string interpolation: \"total: {x}\"".to_string())
            } else {
                None
            };
            c.diag(span, "E0106", msg, help);
            Ty::Any
        };
        match (&ra, &rb) {
            (Ty::Any, _) | (_, Ty::Any) => Ty::Any,
            (Ty::List(x), Ty::List(y)) => {
                let r = self.arith(op, x, y, span);
                Ty::List(Box::new(r))
            }
            (Ty::List(x), _) => {
                let r = self.arith(op, x, &rb, span);
                Ty::List(Box::new(r))
            }
            (_, Ty::List(y)) => {
                let r = self.arith(op, &ra, y, span);
                Ty::List(Box::new(r))
            }
            (Ty::Var(_), Ty::Var(_)) => {
                let (la, lb) = (is_lit(self, &ra), is_lit(self, &rb));
                if la && lb {
                    let _ = self.unify(&ra, &rb);
                    return ra;
                }
                if la || lb {
                    let other = if la { rb.clone() } else { ra.clone() };
                    if self.constrain(&other, Kind::Num).is_err() {
                        return bad(self);
                    }
                    return if op == BinOp::Div { Ty::Any } else { other };
                }
                if self.unify(&ra, &rb).is_err() || self.constrain(&ra, kind).is_err() {
                    return bad(self);
                }
                if op == BinOp::Div {
                    Ty::Any
                } else {
                    ra
                }
            }
            (Ty::Var(_), c) | (c, Ty::Var(_)) => {
                let v = if matches!(ra, Ty::Var(_)) { ra.clone() } else { rb.clone() };
                let c = c.clone();
                if is_lit(self, &v) {
                    return match c {
                        Ty::Int => {
                            if op == BinOp::Div {
                                Ty::Float
                            } else {
                                Ty::Int
                            }
                        }
                        Ty::Float => Ty::Float,
                        _ => bad(self),
                    };
                }
                match c {
                    Ty::Int => {
                        if self.constrain(&v, Kind::Num).is_err() {
                            return bad(self);
                        }
                        if op == BinOp::Div {
                            Ty::Any
                        } else {
                            v
                        }
                    }
                    Ty::Float => {
                        if self.constrain(&v, Kind::Num).is_err() || self.unify(&v, &Ty::Float).is_err() {
                            return bad(self);
                        }
                        Ty::Float
                    }
                    Ty::Str if op == BinOp::Add => {
                        if self.constrain(&v, Kind::NumOrStr).is_err() || self.unify(&v, &Ty::Str).is_err() {
                            return bad(self);
                        }
                        Ty::Str
                    }
                    _ => bad(self),
                }
            }
            (Ty::Int, Ty::Int) => {
                if op == BinOp::Div {
                    Ty::Float
                } else {
                    Ty::Int
                }
            }
            (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) | (Ty::Float, Ty::Float) => Ty::Float,
            (Ty::Str, Ty::Str) if op == BinOp::Add => Ty::Str,
            _ => bad(self),
        }
    }

    fn compare(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) -> Ty {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        let ordering = !matches!(op, BinOp::Eq | BinOp::Ne);
        if ordering && (matches!(ra, Ty::List(_)) || matches!(rb, Ty::List(_))) {
            self.diag(
                span,
                "E0106",
                format!("cannot compare arrays with '{}'", op.symbol()),
                Some("compare the elements one at a time, for example with `filter`".into()),
            );
            return Ty::Bool;
        }
        let lit = |c: &Checker, t: &Ty| matches!(t, Ty::Var(v) if c.vars[*v].kind == Kind::Lit);
        let numeric = |t: &Ty| matches!(t, Ty::Int | Ty::Float);
        match (&ra, &rb) {
            (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) => {}
            (l, r) if (lit(self, l) && numeric(r)) || (numeric(l) && lit(self, r)) => {}
            (Ty::Var(v), r) | (r, Ty::Var(v)) if numeric(r) && !lit(self, &Ty::Var(*v)) => {
                let v = Ty::Var(*v);
                if let Err(m) = self.constrain(&v, Kind::Num) {
                    self.diag(span, "E0106", format!("operator '{}': {}", op.symbol(), m), None);
                }
                return Ty::Bool;
            }
            _ => {
                if self.unify(&ra, &rb).is_err() {
                    let msg = format!("cannot compare {} and {} with '{}'", self.show(&ra), self.show(&rb), op.symbol());
                    self.diag(span, "E0106", msg, None);
                    return Ty::Bool;
                }
            }
        }
        if ordering {
            if let Err(m) = self.constrain(&ra, Kind::NumOrStr) {
                self.diag(span, "E0106", format!("operator '{}': {}", op.symbol(), m), None);
            }
        }
        Ty::Bool
    }

    fn arity_ok(&mut self, name: &str, n: usize, lo: usize, hi: usize, span: Span) -> bool {
        if n < lo || n > hi {
            let want = if lo == hi { format!("{}", lo) } else { format!("{} to {}", lo, hi) };
            self.diag(span, "E0103", format!("`{}` expects {} argument(s), got {}", name, want, n), None);
            false
        } else {
            true
        }
    }

    fn numeric_map(&mut self, name: &str, arg: &Ty, out: Ty, span: Span) -> Ty {
        match self.resolve(arg) {
            Ty::Int | Ty::Float => out,
            Ty::Any => Ty::Any,
            Ty::Var(_) => {
                let _ = self.constrain(arg, Kind::Num);
                Ty::Any
            }
            Ty::List(e) => {
                if let Err(m) = self.constrain(&e, Kind::Num) {
                    self.diag(span, "E0101", format!("`{}`: {}", name, m), None);
                    return Ty::Any;
                }
                Ty::List(Box::new(out))
            }
            other => {
                let msg = format!("`{}` expects a number, found {}", name, self.show(&other));
                self.diag(span, "E0101", msg, None);
                Ty::Any
            }
        }
    }

    fn check_builtin_call(&mut self, name: &str, tys: &[(Ty, Span)], span: Span, args: &[Expr]) -> Option<Ty> {
        let n = tys.len();
        Some(match name {
            "print" | "eprint" => Ty::Unit,
            "write" => {
                self.arity_ok(name, n, 1, 1, span);
                Ty::Unit
            }
            "todo" => {
                self.arity_ok(name, n, 0, 1, span);
                self.fresh(Kind::Free)
            }
            "input" => {
                self.arity_ok(name, n, 0, 1, span);
                Ty::Str
            }
            "dbg" => {
                if !self.arity_ok(name, n, 1, 1, span) {
                    return Some(Ty::Any);
                }
                tys[0].0.clone()
            }
            "assert" => {
                if self.arity_ok(name, n, 1, 2, span) {
                    self.expect_bool(&tys[0].0, tys[0].1, "the first argument of `assert`");
                }
                Ty::Unit
            }
            "len" => {
                if !self.arity_ok(name, n, 1, 1, span) {
                    return Some(Ty::Int);
                }
                match self.resolve(&tys[0].0) {
                    Ty::Var(v) if self.vars[v].kind == Kind::Lit => {
                        self.diag(tys[0].1, "E0101", "`len` expects an array or str, found int", None);
                    }
                    Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Str | Ty::Any | Ty::Var(_) => {}
                    other => {
                        let msg = format!("`len` expects an array, str, map or set, found {}", self.show(&other));
                        self.diag(tys[0].1, "E0101", msg, None);
                    }
                }
                Ty::Int
            }
            "range" => {
                if self.arity_ok(name, n, 1, 3, span) {
                    for (t, sp) in tys {
                        if let Err(m) = self.coerce(&Ty::Int, t) {
                            self.diag(*sp, "E0101", format!("`range` takes ints: {}", m), None);
                        }
                    }
                }
                Ty::List(Box::new(Ty::Int))
            }
            "min" | "max" => {
                if !self.arity_ok(name, n, 1, 2, span) {
                    return Some(Ty::Any);
                }
                if n == 1 {
                    match self.resolve(&tys[0].0) {
                        Ty::List(e) => *e,
                        Ty::Any => Ty::Any,
                        Ty::Var(_) => {
                            let el = self.fresh(Kind::Free);
                            if self.unify(&tys[0].0, &Ty::List(Box::new(el.clone()))).is_err() {
                                let msg = format!("`{}` of one value needs an array, found {}", name, self.show(&tys[0].0));
                                self.diag(tys[0].1, "E0101", msg, None);
                                Ty::Any
                            } else {
                                el
                            }
                        }
                        other => {
                            let msg = format!("`{}` of one value needs an array, found {}", name, self.show(&other));
                            self.diag(tys[0].1, "E0101", msg, None);
                            Ty::Any
                        }
                    }
                } else {
                    match self.join(&tys[0].0, &tys[1].0) {
                        Ok(t) => t,
                        Err(_) => {
                            let msg = format!(
                                "`{}` needs two values of the same type, found {} and {}",
                                name,
                                self.show(&tys[0].0),
                                self.show(&tys[1].0)
                            );
                            self.diag(span, "E0101", msg, None);
                            Ty::Any
                        }
                    }
                }
            }
            "sqrt" => {
                if !self.arity_ok(name, n, 1, 1, span) {
                    return Some(Ty::Any);
                }
                self.numeric_map(name, &tys[0].0, Ty::Float, tys[0].1)
            }
            "floor" | "ceil" | "round" | "trunc" | "sign" => {
                if !self.arity_ok(name, n, 1, 1, span) {
                    return Some(Ty::Any);
                }
                self.numeric_map(name, &tys[0].0, Ty::Int, tys[0].1)
            }
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "exp" | "ln" | "log10" | "log2" => {
                if !self.arity_ok(name, n, 1, 1, span) {
                    return Some(Ty::Any);
                }
                self.numeric_map(name, &tys[0].0, Ty::Float, tys[0].1)
            }
            "__bind" => {
                let (ft, _) = &tys[0];
                match self.resolve(ft) {
                    Ty::Fn(params, ret) if params.len() >= n - 1 => {
                        for i in 1..n {
                            if let Err(m) = self.coerce(&params[i - 1], &tys[i].0) {
                                self.diag(tys[i].1, "E0101", format!("captured value: {}", m), None);
                            }
                        }
                        Ty::Fn(params[n - 1..].to_vec(), ret)
                    }
                    _ => Ty::Any,
                }
            }
            "clamp" => {
                if !self.arity_ok(name, n, 3, 3, span) {
                    return Some(Ty::Any);
                }
                let rs: Vec<Ty> = tys.iter().map(|t| self.resolve(&t.0)).collect();
                let mut any_float = false;
                let mut all_int = true;
                for (t, (_, sp)) in rs.iter().zip(tys.iter()) {
                    match t {
                        Ty::Int => {}
                        Ty::Float => {
                            any_float = true;
                            all_int = false;
                        }
                        Ty::Any => all_int = false,
                        Ty::Var(_) => {
                            let _ = self.constrain(t, Kind::Num);
                            all_int = false;
                        }
                        other => {
                            let msg = format!("`clamp` expects numbers, found {}", self.show(other));
                            self.diag(*sp, "E0101", msg, None);
                            return Some(Ty::Any);
                        }
                    }
                }
                if all_int {
                    Ty::Int
                } else if any_float {
                    Ty::Float
                } else {
                    Ty::Any
                }
            }
            "__map" => {
                let k = self.fresh(Kind::Free);
                let v = self.fresh(Kind::Free);
                for (i, (t, sp)) in tys.iter().enumerate() {
                    let target = if i % 2 == 0 { &k } else { &v };
                    if self.coerce(target, t).is_err() {
                        let what = if i % 2 == 0 { "key" } else { "value" };
                        let msg = format!("this {} is {}, but the earlier ones are {}", what, self.show(t), self.show(target));
                        self.diag(*sp, "E0101", msg, None);
                    }
                }
                if let Ty::Float = self.resolve(&k) {
                    self.diag(span, "E0101", "a map key cannot be a float; use an int, str, bool or tuple", None);
                }
                Ty::Map(Box::new(k), Box::new(v))
            }
            "__set" => {
                let e = self.fresh(Kind::Free);
                for (t, sp) in tys.iter() {
                    if self.coerce(&e, t).is_err() {
                        let msg = format!("this element is {}, but the earlier ones are {}", self.show(t), self.show(&e));
                        self.diag(*sp, "E0101", msg, None);
                    }
                }
                if let Ty::Float = self.resolve(&e) {
                    self.diag(span, "E0101", "a set element cannot be a float; use an int, str, bool or tuple", None);
                }
                Ty::Set(Box::new(e))
            }
            "has" | "remove" => {
                if !self.arity_ok(name, n, 2, 2, span) {
                    return Some(if name == "has" { Ty::Bool } else { Ty::Any });
                }
                let base = self.resolve(&tys[0].0);
                let key = match &base {
                    Ty::Map(k, _) => Some((**k).clone()),
                    Ty::Set(e) => Some((**e).clone()),
                    Ty::List(e) if name == "has" => Some((**e).clone()),
                    _ => None,
                };
                if let Some(kt) = key {
                    if self.coerce(&kt, &tys[1].0).is_err() {
                        let msg = format!("`{}` looks for {}, but the key is {}", name, self.show(&kt), self.show(&tys[1].0));
                        self.diag(tys[1].1, "E0101", msg, None);
                    }
                }
                if name == "has" {
                    Ty::Bool
                } else {
                    base
                }
            }
            "__set_field" | "__set_index" => {
                if !self.arity_ok(name, n, 3, 3, span) {
                    return Some(Ty::Any);
                }
                let base = self.resolve(&tys[0].0);
                if name == "__set_field" {
                    if let Some(ExprKind::Str(f)) = args.get(1).map(|a| a.kind.clone()) {
                        let ft = self.field_ty(&base, &f, tys[0].1);
                        if self.coerce(&ft, &tys[2].0).is_err() {
                            let msg = format!("the field '{}' is {}, but the value is {}", f, self.show(&ft), self.show(&tys[2].0));
                            self.diag(tys[2].1, "E0101", msg, None);
                        }
                    }
                } else if let Ty::Map(k, v) = &base {
                    if self.coerce(k, &tys[1].0).is_err() {
                        let msg = format!("this map has {} keys, but the key is {}", self.show(k), self.show(&tys[1].0));
                        self.diag(tys[1].1, "E0101", msg, None);
                    }
                    if self.coerce(v, &tys[2].0).is_err() {
                        let msg = format!("this value is {}, but the map holds {}", self.show(&tys[2].0), self.show(v));
                        self.diag(tys[2].1, "E0101", msg, None);
                    }
                } else if let Ty::List(el) = &base {
                    if self.coerce(el, &tys[2].0).is_err() {
                        let msg = format!("this element is {}, but the value is {}", self.show(el), self.show(&tys[2].0));
                        self.diag(tys[2].1, "E0101", msg, None);
                    }
                }
                base
            }
            "slice" | "__slice" => {
                if !self.arity_ok(name, n, 2, 3, span) {
                    return Some(Ty::Any);
                }
                for (t, sp) in &tys[1..] {
                    if let Err(m) = self.coerce(&Ty::Int, t) {
                        self.diag(*sp, "E0101", format!("`slice` takes int positions: {}", m), None);
                    }
                }
                match self.resolve(&tys[0].0) {
                    Ty::List(e) => Ty::List(e),
                    Ty::Str => Ty::Str,
                    Ty::Any | Ty::Var(_) => Ty::Any,
                    other => {
                        let msg = format!("`slice` expects an array or str, found {}", self.show(&other));
                        self.diag(tys[0].1, "E0101", msg, None);
                        Ty::Any
                    }
                }
            }
            "pow" => {
                if !self.arity_ok(name, n, 2, 2, span) {
                    return Some(Ty::Any);
                }
                let a = self.resolve(&tys[0].0);
                let b = self.resolve(&tys[1].0);
                match (&a, &b) {
                    (Ty::Int, Ty::Int) => Ty::Int,
                    (Ty::Int | Ty::Float, Ty::Int | Ty::Float) => Ty::Float,
                    (Ty::Any, _) | (_, Ty::Any) => Ty::Any,
                    _ => {
                        let ok_a = self.constrain(&a, Kind::Num);
                        let ok_b = self.constrain(&b, Kind::Num);
                        if ok_a.is_err() || ok_b.is_err() {
                            let msg = format!("`pow` expects numbers, found {} and {}", self.show(&a), self.show(&b));
                            self.diag(span, "E0101", msg, None);
                        }
                        Ty::Any
                    }
                }
            }
            _ => return None,
        })
    }

    fn infer_call(&mut self, callee: &Expr, pre: Option<(Ty, Span)>, args: &[Expr], span: Span) -> Ty {
        let mut tys: Vec<(Ty, Span)> = Vec::new();
        if let Some(p) = pre {
            tys.push(p);
        }
        for a in args {
            let t = self.infer(a, true);
            tys.push((t, a.span));
        }
        if let ExprKind::Ident(name) = &callee.kind {
            if self.resolves_to_builtin(name) {
                if let Some(t) = self.check_builtin_call(name, &tys, span, args) {
                    return t;
                }
            }
        }
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(list) = self.bounds.get(name).cloned() {
                for (i, t) in list {
                    if let Some((ty, at)) = tys.get(i) {
                        self.obligations.push((ty.clone(), t, *at));
                    }
                }
            }
        }
        if let ExprKind::Ident(n) = &callee.kind {
            if n.starts_with("(tuple") {
                return Ty::Tuple(tys.into_iter().map(|t| t.0).collect());
            }
        }
        let fname = match &callee.kind {
            ExprKind::Ident(n) => format!("`{}`", n),
            _ => "this function".to_string(),
        };
        let ct = self.infer(callee, true);
        match self.resolve(&ct) {
            Ty::Fn(params, ret) => {
                if params.len() != tys.len() {
                    self.diag(
                        span,
                        "E0103",
                        format!("{} expects {} argument(s), got {}", fname, params.len(), tys.len()),
                        None,
                    );
                    return *ret;
                }
                for (i, (p, (a, asp))) in params.iter().zip(tys.iter()).enumerate() {
                    if let Err(m) = self.coerce(p, a) {
                        self.diag(*asp, "E0101", format!("argument {} of {}: {}", i + 1, fname, m), None);
                    }
                }
                *ret
            }
            Ty::Var(_) => {
                let ret = self.fresh(Kind::Free);
                let f = Ty::Fn(tys.iter().map(|(t, _)| t.clone()).collect(), Box::new(ret.clone()));
                let _ = self.unify(&ct, &f);
                ret
            }
            Ty::Any => Ty::Any,
            other => {
                let msg = format!("cannot call a value of type {}", self.show(&other));
                self.diag(span, "E0109", msg, None);
                Ty::Any
            }
        }
    }

    fn infer_match(&mut self, scrutinee: &Expr, arms: &[Arm], span: Span, used: bool) -> Ty {
        let st = self.infer(scrutinee, true);
        let mut result: Option<Ty> = None;
        let mut bad_pattern = false;
        for arm in arms {
            let mut binds: Vec<(String, Ty)> = Vec::new();
            self.pat_error = false;
            self.check_pat(&arm.pat, &st, &mut binds);
            if self.pat_error {
                bad_pattern = true;
            }
            let mut scope = HashMap::new();
            for (n, t) in binds {
                scope.insert(n, t);
            }
            self.scopes.push(scope);
            let bt = self.infer_block(&arm.body, used);
            self.scopes.pop();
            if used {
                result = Some(match result {
                    None => bt,
                    Some(r) => match self.join(&r, &bt) {
                        Ok(j) => j,
                        Err(_) => {
                            let msg = format!(
                                "`match` arms have different types: {} and {}",
                                self.show(&r),
                                self.show(&bt)
                            );
                            self.diag(
                                arm.pat.span,
                                "E0104",
                                msg,
                                Some("make every arm produce the same type, or use the `match` only as a statement".into()),
                            );
                            Ty::Any
                        }
                    },
                });
            }
        }
        if !bad_pattern {
            self.check_exhaustive(arms, span);
        }
        if used {
            result.unwrap_or(Ty::Unit)
        } else {
            Ty::Unit
        }
    }

    fn pat_unify(&mut self, expected: &Ty, found: Ty, span: Span) {
        if self.unify(expected, &found).is_err() {
            let msg = format!(
                "this pattern has type {}, but the matched value is {}",
                self.show(&found),
                self.show(expected)
            );
            self.diag(span, "E0101", msg, None);
        }
    }

    fn check_pat(&mut self, pat: &Pattern, expected: &Ty, binds: &mut Vec<(String, Ty)>) {
        match &pat.kind {
            PatKind::Wild => {}
            PatKind::Bind(n) => binds.push((n.clone(), expected.clone())),
            PatKind::Int(_) => self.pat_unify(expected, Ty::Int, pat.span),
            PatKind::Float(_) => self.pat_unify(expected, Ty::Float, pat.span),
            PatKind::Str(_) => self.pat_unify(expected, Ty::Str, pat.span),
            PatKind::Bool(_) => self.pat_unify(expected, Ty::Bool, pat.span),
            PatKind::Ctor(n, subs) => {
                let sig = self
                    .ctors
                    .get(n)
                    .map(|s| (s.ty.clone(), s.fields.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()));
                let (tn, fts) = match sig {
                    Some(x) => x,
                    None => {
                        let cands: Vec<String> = self.ctors.keys().cloned().collect();
                        let sug = self.suggest_name(n, cands);
                        let help = sug.as_ref().map(|c| format!("did you mean `{}`?", c));
                        let fixes = sug.iter().map(|c| Self::replace_fix(pat.span, n, c)).collect();
                        self.pat_error = true;
                        self.diag_full(pat.span, "E0202", format!("unknown constructor '{}'", n), help, Severity::Error, fixes);
                        for s in subs {
                            self.check_pat(s, &Ty::Any, binds);
                        }
                        return;
                    }
                };
                let fts = if tn.starts_with("(tuple") {
                    let fresh: Vec<Ty> = fts.iter().map(|_| self.fresh(Kind::Free)).collect();
                    self.pat_unify(expected, Ty::Tuple(fresh.clone()), pat.span);
                    fresh
                } else {
                    self.pat_unify(expected, Ty::Adt(tn), pat.span);
                    fts
                };
                if subs.len() != fts.len() {
                    self.pat_error = true;
                    self.diag(
                        pat.span,
                        "E0203",
                        format!("{} has {} field(s), but the pattern has {}", n, fts.len(), subs.len()),
                        None,
                    );
                    for s in subs {
                        self.check_pat(s, &Ty::Any, binds);
                    }
                    return;
                }
                for (s, ft) in subs.iter().zip(fts.iter()) {
                    self.check_pat(s, ft, binds);
                }
            }
            PatKind::Or(alts) => {
                let mut first: Option<Vec<(String, Ty)>> = None;
                for a in alts {
                    let mut b: Vec<(String, Ty)> = Vec::new();
                    self.check_pat(a, expected, &mut b);
                    match &first {
                        None => first = Some(b),
                        Some(f) => {
                            let mut n1: Vec<&String> = f.iter().map(|(n, _)| n).collect();
                            let mut n2: Vec<&String> = b.iter().map(|(n, _)| n).collect();
                            n1.sort();
                            n2.sort();
                            if n1 != n2 {
                                self.pat_error = true;
                                self.diag(a.span, "E0204", "the alternatives of an or-pattern must bind the same names", None);
                            } else {
                                for (name, t) in &b {
                                    if let Some((_, t0)) = f.iter().find(|(n, _)| n == name) {
                                        let _ = self.unify(t0, t);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(f) = first {
                    binds.extend(f);
                }
            }
        }
    }

    fn pat_alts(&self, p: &Pattern) -> Vec<P> {
        match &p.kind {
            PatKind::Wild | PatKind::Bind(_) => vec![P::Wild],
            PatKind::Int(i) => vec![P::Lit(i.to_string())],
            PatKind::Float(f) => vec![P::Lit(format!("{:?}", f))],
            PatKind::Str(s) => vec![P::Lit(format!("{:?}", s))],
            PatKind::Bool(b) => vec![P::Ctor(b.to_string(), vec![])],
            PatKind::Or(alts) => alts.iter().flat_map(|a| self.pat_alts(a)).collect(),
            PatKind::Ctor(n, subs) => {
                let mut combos: Vec<Vec<P>> = vec![vec![]];
                for s in subs {
                    let alts = self.pat_alts(s);
                    let mut next = Vec::new();
                    for c in &combos {
                        for a in &alts {
                            let mut c2 = c.clone();
                            c2.push(a.clone());
                            next.push(c2);
                        }
                    }
                    combos = next;
                }
                combos.into_iter().map(|args| P::Ctor(n.clone(), args)).collect()
            }
        }
    }

    fn check_exhaustive(&mut self, arms: &[Arm], span: Span) {
        let mut rows: Vec<Vec<P>> = Vec::new();
        for a in arms {
            let alts = self.pat_alts(&a.pat);
            let reachable = alts.iter().any(|alt| self.useful(&rows, &[alt.clone()]));
            if !reachable {
                let fix = Fix {
                    description: "remove the unreachable arm".into(),
                    machine_applicable: true,
                    kind: FixKind::DeleteArm { arm_line: a.pat.span.line, arm_col: a.pat.span.col },
                };
                self.diag_full(
                    a.pat.span,
                    "W0201",
                    "unreachable match arm: earlier arms already cover every value it matches",
                    Some("remove this arm".into()),
                    Severity::Warning,
                    vec![fix],
                );
            }
            for alt in alts {
                rows.push(vec![alt]);
            }
        }
        if let Some(w) = self.missing(&rows, 1) {
            let case = w[0].clone();
            let help = if case == "_" {
                "add a catch-all arm: `_ => ...`".to_string()
            } else {
                format!("add an arm like `{} => ...`, or a catch-all `_ => ...`", case)
            };
            let mut fixes = Vec::new();
            if let Some(last) = arms.last() {
                let label = case.replace('"', "'");
                fixes.push(Fix {
                    description: format!("add the missing arm `{}` (a `todo` placeholder you must fill in)", case),
                    machine_applicable: false,
                    kind: FixKind::AddArm {
                        arm_line: last.pat.span.line,
                        arm_col: last.pat.span.col,
                        text: format!("{} => todo(\"{}\")", case, label),
                    },
                });
            }
            self.diag_full(
                span,
                "E0201",
                format!("non-exhaustive match: `{}` is not covered", case),
                Some(help),
                Severity::Error,
                fixes,
            );
        }
    }

    fn signature_of(&self, rows: &[Vec<P>]) -> Option<(Vec<(String, usize)>, HashSet<String>)> {
        let mut sig: Option<Vec<(String, usize)>> = None;
        let mut present: HashSet<String> = HashSet::new();
        for r in rows {
            if let P::Ctor(n, _) = &r[0] {
                present.insert(n.clone());
                if sig.is_none() {
                    if n == "true" || n == "false" {
                        sig = Some(vec![("true".to_string(), 0), ("false".to_string(), 0)]);
                    } else if let Some(c) = self.ctors.get(n) {
                        if let Some(names) = self.adts.get(&c.ty) {
                            sig = Some(
                                names
                                    .iter()
                                    .map(|m| (m.clone(), self.ctors.get(m).map_or(0, |c| c.fields.len())))
                                    .collect(),
                            );
                        }
                    }
                }
            }
        }
        sig.map(|s| (s, present))
    }

    fn useful(&self, rows: &[Vec<P>], q: &[P]) -> bool {
        if q.is_empty() {
            return rows.is_empty();
        }
        match &q[0] {
            P::Ctor(c, args) => {
                let spec = Self::specialize(rows, c, args.len());
                let mut nq = args.clone();
                nq.extend(q[1..].iter().cloned());
                self.useful(&spec, &nq)
            }
            P::Lit(l) => {
                let spec: Vec<Vec<P>> = rows
                    .iter()
                    .filter_map(|r| match &r[0] {
                        P::Lit(x) if x == l => Some(r[1..].to_vec()),
                        P::Wild => Some(r[1..].to_vec()),
                        _ => None,
                    })
                    .collect();
                self.useful(&spec, &q[1..])
            }
            P::Wild => match self.signature_of(rows) {
                Some((sig, present)) if sig.iter().all(|(n, _)| present.contains(n)) => sig.iter().any(|(c, ar)| {
                    let spec = Self::specialize(rows, c, *ar);
                    let mut nq = vec![P::Wild; *ar];
                    nq.extend(q[1..].iter().cloned());
                    self.useful(&spec, &nq)
                }),
                _ => self.useful(&Self::default_rows(rows), &q[1..]),
            },
        }
    }

    fn render(c: &str, args: &[String]) -> String {
        if args.is_empty() {
            c.to_string()
        } else {
            format!("{}({})", c, args.join(", "))
        }
    }

    fn specialize(rows: &[Vec<P>], c: &str, arity: usize) -> Vec<Vec<P>> {
        let mut out = Vec::new();
        for r in rows {
            match &r[0] {
                P::Ctor(n, args) if n == c => {
                    let mut nr = args.clone();
                    nr.extend(r[1..].iter().cloned());
                    out.push(nr);
                }
                P::Wild => {
                    let mut nr = vec![P::Wild; arity];
                    nr.extend(r[1..].iter().cloned());
                    out.push(nr);
                }
                _ => {}
            }
        }
        out
    }

    fn default_rows(rows: &[Vec<P>]) -> Vec<Vec<P>> {
        rows.iter().filter(|r| matches!(r[0], P::Wild)).map(|r| r[1..].to_vec()).collect()
    }

    fn missing(&self, rows: &[Vec<P>], width: usize) -> Option<Vec<String>> {
        if width == 0 {
            return if rows.is_empty() { Some(vec![]) } else { None };
        }
        let (sig, present) = match self.signature_of(rows) {
            Some((sg, pr)) => (Some(sg), pr),
            None => (None, HashSet::new()),
        };
        match sig {
            Some(sig) if sig.iter().all(|(n, _)| present.contains(n)) => {
                for (c, ar) in &sig {
                    let spec = Self::specialize(rows, c, *ar);
                    if let Some(mut w) = self.missing(&spec, ar + width - 1) {
                        let rest = w.split_off(*ar);
                        let mut out = vec![Self::render(c, &w)];
                        out.extend(rest);
                        return Some(out);
                    }
                }
                None
            }
            Some(sig) => {
                let def = Self::default_rows(rows);
                let w = self.missing(&def, width - 1)?;
                let (c, ar) = sig.iter().find(|(n, _)| !present.contains(n)).unwrap();
                let mut out = vec![Self::render(c, &vec!["_".to_string(); *ar])];
                out.extend(w);
                Some(out)
            }
            None => {
                let def = Self::default_rows(rows);
                let w = self.missing(&def, width - 1)?;
                let mut out = vec!["_".to_string()];
                out.extend(w);
                Some(out)
            }
        }
    }

    fn show_with(&self, t: &Ty, names: Option<&HashMap<usize, String>>) -> String {
        match self.resolve(t) {
            Ty::List(e) => format!("array[{}]", self.show_with(&e, names)),
            Ty::Map(k, v) => format!("map[{}, {}]", self.show_with(&k, names), self.show_with(&v, names)),
            Ty::Set(e) => format!("set[{}]", self.show_with(&e, names)),
            Ty::Fn(ps, r) => {
                let a: Vec<String> = ps.iter().map(|p| self.show_with(p, names)).collect();
                format!("({}) -> {}", a.join(", "), self.show_with(&r, names))
            }
            Ty::Var(v) => {
                if let Some(n) = names.and_then(|m| m.get(&v)) {
                    return n.clone();
                }
                match self.vars[v].kind {
                    Kind::Lit => "int".into(),
                    _ => "_".into(),
                }
            }
            other => self.show(&other),
        }
    }

    fn show_scheme(&self, sc: &Scheme) -> String {
        let mut order = Vec::new();
        self.collect_vars(&sc.ty, &mut order);
        let mut names: HashMap<usize, String> = HashMap::new();
        for (i, v) in order.iter().enumerate() {
            let letter = (b'a' + (i % 26) as u8) as char;
            let name = if i < 26 { letter.to_string() } else { format!("{}{}", letter, i / 26) };
            names.insert(*v, name);
        }
        let body = self.show_with(&sc.ty, Some(&names));
        let mut wh: Vec<String> = Vec::new();
        for v in &order {
            if sc.vars.contains(v) {
                match self.vars[*v].kind {
                    Kind::Lit => wh.push(format!("{}: number", names[v])),
                    Kind::Num => wh.push(format!("{}: number or array", names[v])),
                    Kind::NumOrStr => wh.push(format!("{}: number or str", names[v])),
                    Kind::Free => {}
                }
            }
        }
        if wh.is_empty() {
            body
        } else {
            format!("{} where {}", body, wh.join(", "))
        }
    }

    fn finish(mut self, p: &Program) -> Report {
        self.diags.sort_by_key(|d| (d.line, d.col));
        self.diags.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.msg == b.msg);
        let mut sigs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for item in &p.items {
            if let Item::Fn(f) = item {
                if seen.insert(f.name.clone()) {
                    if let Some(sc) = self.fn_schemes.get(&f.name) {
                        sigs.push((f.name.clone(), self.show_scheme(sc)));
                    }
                }
            }
        }
        let mut globals = Vec::new();
        for n in &self.global_order {
            if let Some(t) = self.globals.get(n) {
                globals.push((n.clone(), self.show_with(t, None)));
            }
        }
        Report { diags: std::mem::take(&mut self.diags), sigs, globals }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;
    use crate::parser::parse;

    fn report(src: &str) -> Report {
        let toks = lex(src).expect("lex");
        let prog = parse(toks).expect("parse");
        check(&prog)
    }

    fn ok(src: &str) {
        let r = report(src);
        assert!(r.diags.is_empty(), "unexpected errors: {:?}", r.diags);
    }

    fn codes(src: &str) -> Vec<&'static str> {
        report(src).diags.iter().map(|d| d.code).collect()
    }

    fn first_msg(src: &str) -> String {
        let r = report(src);
        assert!(!r.diags.is_empty(), "expected an error");
        r.diags[0].msg.clone()
    }

    fn sig(src: &str, name: &str) -> String {
        let r = report(src);
        r.sigs.iter().find(|(n, _)| n == name).map(|(_, s)| s.clone()).expect("signature")
    }

    #[test]
    fn examples_are_clean() {
        ok(include_str!("../examples/hello.bn"));
        ok(include_str!("../examples/fizzbuzz.bn"));
        ok(include_str!("../examples/shapes.bn"));
        ok(include_str!("../examples/pipeline.bn"));
        ok(include_str!("../examples/syntax_tour.bn"));
        ok(include_str!("../examples/trees_and_stats.bn"));
    }

    #[test]
    fn broken_examples_report_the_expected_codes() {
        assert_eq!(codes(include_str!("../examples/errors/missing_arm.bn")), vec!["E0201"]);
        assert_eq!(codes(include_str!("../examples/errors/wrong_types.bn")), vec!["E0106", "E0101", "E0106"]);
        assert_eq!(codes(include_str!("../examples/errors/names_and_arity.bn")), vec!["E0102", "E0103", "E0110"]);
    }

    #[test]
    fn unknown_numeric_values_are_not_forced_to_int() {
        ok("fn mean(xs)\n    sum(xs) / len(xs)\n\nprint(mean([2.0, 4.0]), mean(range(4)))\n");
        ok("fn big(x, xs)\n    x < len(xs)\n\nprint(big(1.5, [1, 2]))\n");
    }

    #[test]
    fn inference_of_numeric_functions() {
        let src = "fn double(x)\n    x * 2\n";
        assert_eq!(sig(src, "double"), "(a) -> a where a: number or array");
        ok("fn double(x)\n    x * 2\n\nprint(double(2), double(2.5), double([1, 2]))\n");
        assert!(codes("fn double(x)\n    x * 2\n\nprint(double(\"a\"))\n").contains(&"E0101"));
    }

    #[test]
    fn polymorphic_identity() {
        let src = "fn id(x)\n    x\n\nprint(id(1), id(\"a\"), id([true]))\n";
        ok(src);
        assert_eq!(sig(src, "id"), "(a) -> a");
    }

    #[test]
    fn float_parameters_accept_ints() {
        ok("fn half(x: float) -> float\n    x / 2\n\nprint(half(3))\n");
        assert!(!codes("fn f(x: int) -> int\n    x\n\nprint(f(2.5))\n").is_empty());
    }

    #[test]
    fn conditions_must_be_bool() {
        let r = report("if 1\n    print(1)\n");
        assert_eq!(r.diags[0].code, "E0106");
        assert!(r.diags[0].msg.contains("must be bool"));
        assert!(r.diags[0].help.as_deref().unwrap().contains("x != 0"));
    }

    #[test]
    fn bad_operands() {
        assert!(first_msg("x = \"a\" + 1\n").contains("cannot apply '+' to str and int"));
        assert!(first_msg("x = true * 2\n").contains("cannot apply"));
        assert!(first_msg("x = [1] < [2]\n").contains("cannot compare arrays"));
        assert!(first_msg("x = 1 == \"a\"\n").contains("cannot compare"));
    }

    #[test]
    fn undefined_names_get_suggestions() {
        let r = report("fn fib(n)\n    n\n\nprint(fibb(3))\n");
        assert_eq!(r.diags[0].code, "E0102");
        assert_eq!(r.diags[0].help.as_deref(), Some("did you mean `fib`?"));
    }

    #[test]
    fn wrong_argument_counts_and_types() {
        assert_eq!(codes("fn f(a, b)\n    a\n\nf(1)\n"), vec!["E0103"]);
        assert!(first_msg("fn f(a: str)\n    a\n\nf(1)\n").contains("argument 1 of `f`"));
        assert!(codes("x = len(1, 2)\n").contains(&"E0103"));
    }

    #[test]
    fn missing_match_arms() {
        let src = "type Shape = Circle(r) | Square(s) | Point\n\nfn f(s)\n    match s\n        Circle(r) => 1\n        Point => 0\n";
        let r = report(src);
        assert_eq!(r.diags[0].code, "E0201");
        assert!(r.diags[0].msg.contains("`Square(_)`"), "{}", r.diags[0].msg);
        ok("type Shape = Circle(r) | Square(s) | Point\n\nfn f(s)\n    match s\n        Circle(r) => 1\n        Point => 0\n        _ => 2\n");
    }

    #[test]
    fn nested_and_literal_exhaustiveness() {
        let t = "type Opt = Some(v) | None\n\n";
        let bad = format!("{}fn f(o)\n    match o\n        Some(Some(x)) => 1\n        None => 0\n", t);
        let r = report(&bad);
        assert_eq!(r.diags[0].code, "E0201");
        assert!(r.diags[0].msg.contains("Some(None)"), "{}", r.diags[0].msg);
        let good = format!(
            "{}fn f(o)\n    match o\n        Some(Some(x)) => 1\n        Some(None) => 2\n        None => 0\n",
            t
        );
        ok(&good);
        assert!(codes("fn f(n)\n    match n\n        0 => 1\n        1 => 2\n").contains(&"E0201"));
        ok("fn f(n)\n    match n\n        0 => 1\n        _ => 2\n");
        ok("fn f(b)\n    match b\n        true => 1\n        false => 0\n");
        assert!(first_msg("fn f(b)\n    match b\n        true => 1\n").contains("`false`"));
    }

    #[test]
    fn or_patterns_count_toward_exhaustiveness() {
        ok("type T = A | B | C\n\nfn f(t)\n    match t\n        A | B => 1\n        C => 2\n");
        assert!(codes("type T = A | B | C\n\nfn f(t)\n    match t\n        A | B => 1\n").contains(&"E0201"));
    }

    #[test]
    fn lambdas_and_element_assignment_are_checked() {
        assert!(codes("xs = [1, 2]\nxs[0] = \"a\"\n").contains(&"E0101"));
        assert!(codes("xs = [1, 2]\nxs[1.5] = 3\n").contains(&"E0101"));
        assert!(codes("n = 5\nn[0] = 1\n").contains(&"E0109"));
        assert!(codes("s = \"ab\"\ns[0] = \"x\"\n").contains(&"E0109"));
        assert!(codes("ys[0] = 1\n").iter().any(|c| *c == "E0102" || *c == "E0110"));
        assert!(codes("g = [[1], [2]]\ng[0][0] = 5\ng[1] = [7]\n").is_empty());
        assert!(codes("print(map([1, 2], fn(x) x + \"a\"))\n").contains(&"E0101"));
        assert!(codes("f = fn(a, b) a + b\nprint(f(1))\n").contains(&"E0103"));
        assert!(codes("k = \"s\"\nf = fn(x) x + k\nprint(f(1))\n").contains(&"E0101"));
        assert!(codes("fn adder(n)\n    fn(x) x + n\nprint(adder(1)(2))\n").is_empty());
        assert!(codes("print(fold([1, 2], 0, fn(a, x) a + x), any([1], fn(x) x > 0))\n").is_empty());
    }

    #[test]
    fn constants_generics_maps_and_fields_are_checked() {
        assert!(codes("const N = 1\nN = 2\n").contains(&"E0112"));
        assert!(codes("const N = 1\nfn f()\n    N = 5\n    N\nprint(f())\n").contains(&"E0112"));
        assert!(codes("const XS = [1, 2]\nXS[0] = 9\n").contains(&"E0112"));
        assert!(codes("const N = 1\nfor N in 0..3\n    print(N)\n").contains(&"E0112"));
        assert!(codes("const N = 1\nprint(N + 1)\n").is_empty());
        assert!(codes("fn same<T>(a: T, b: T) -> T\n    a\nprint(same(1, \"x\"))\n").contains(&"E0101"));
        assert!(codes("fn id<T>(x: T) -> T\n    x\nprint(id(5), id(\"s\"), id([1]))\n").is_empty());
        assert!(codes("type P = { x: int, y: int }\np = P { x: 1, y: 2 }\np.x = \"no\"\n").contains(&"E0101"));
        assert!(codes("type Pair<A, B> = { first: A, second: B }\nprint(Pair { first: 1, second: \"b\" })\n").is_empty());
        assert!(codes("m = {\"a\": 1}\nprint(m[1])\n").contains(&"E0101"));
        assert!(codes("m = {\"a\": 1}\nm[\"b\"] = \"x\"\n").contains(&"E0101"));
        assert!(codes("m = {\"a\": 1}\nm[\"b\"] = 2\nprint(m[\"a\"] + len(m))\n").is_empty());
        assert!(codes("s = {1, \"a\"}\n").contains(&"E0101"));
        assert!(codes("print({1.5: 2})\n").contains(&"E0101"));
        assert!(codes("fn f(m: map[str, int])\n    m[\"k\"] + 1\nprint(f({\"k\": 1}))\n").is_empty());
        assert!(codes("fn f(m: map[str, int])\n    m[\"k\"] + 1\nprint(f({\"k\": \"v\"}))\n").contains(&"E0101"));
        assert!(codes("print(has({1, 2}, \"a\"))\n").contains(&"E0101"));
        assert!(codes("for k in {\"a\": 1}\n    print(k + \"!\")\n").is_empty());
        assert!(codes("trait T\n    fn a(self)\nprint(1)\n").is_empty());
        assert!(codes("x = (1, 2)\nprint(x.0 + x.1)\n").is_empty());
    }

    #[test]
    fn break_and_continue_need_a_loop() {
        assert!(codes("break\n").contains(&"E0111"));
        assert!(codes("continue\n").contains(&"E0111"));
        assert!(codes("fn f(x)\n    if x > 0\n        break\n    x\n\nprint(f(1))\n").contains(&"E0111"));
        assert!(!codes("i = 0\nwhile i < 3\n    i = i + 1\n    if i == 2\n        continue\n    if i == 3\n        break\n").contains(&"E0111"));
        assert!(!codes("for x in [1, 2]\n    for y in [3, 4]\n        if y == 4\n            break\n        print(x, y)\n").contains(&"E0111"));
    }

    #[test]
    fn pattern_errors() {
        let r = report("type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n        Bb => 2\n");
        assert!(r.diags.iter().any(|d| d.code == "E0202" && d.help.as_deref() == Some("did you mean `B`?")));
        assert!(codes("type T = A(x) | B\n\nfn f(t)\n    match t\n        A(x, y) => 1\n        B => 2\n").contains(&"E0203"));
        assert!(codes("type T = A(x) | B(y)\n\nfn f(t)\n    match t\n        A(a) | B(b) => 1\n").contains(&"E0204"));
    }

    #[test]
    fn match_arm_types_must_agree_when_used() {
        assert!(codes("fn f(n)\n    match n\n        0 => 1\n        _ => \"x\"\n").contains(&"E0104"));
        ok("fn f(n)\n    match n\n        0 => print(1)\n        _ => print(2)\n\nf(1)\n");
        ok("fn f(n)\n    match n\n        0 => 1\n        _ => 2.5\n");
    }

    #[test]
    fn if_branch_types() {
        assert!(codes("x = if true\n    1\nelse\n    \"a\"\n").contains(&"E0104"));
        ok("if true\n    print(1)\nelse\n    x = 5\n");
        ok("x = if true\n    1\nelse\n    2.5\n");
    }

    #[test]
    fn reassignment_rules() {
        assert!(first_msg("x = 1\nx = \"a\"\n").contains("'x' holds"));
        ok("total = 0\ntotal = total + 1.5\n");
        ok("x = 1.5\nx = 2\n");
        assert!(codes("x = 1\nx = 2.5\ny = idiv(x, 2)\n").len() > 0);
    }

    #[test]
    fn return_types() {
        let r = report("fn f(x: int) -> str\n    x\n");
        assert_eq!(r.diags[0].code, "E0101");
        assert!(r.diags[0].msg.contains("returns str, but its body produces int"));
        assert!(codes("fn f(x)\n    if x\n        return 1\n    return \"a\"\n").contains(&"E0101"));
        assert!(codes("return 1\n").contains(&"E0107"));
        ok("fn f(n)\n    if n < 2\n        return n\n    f(n - 1)\n");
    }

    #[test]
    fn use_before_assignment_at_top_level() {
        assert_eq!(codes("print(x)\nx = 1\n"), vec!["E0110"]);
        ok("fn f()\n    x\n\nx = 1\nprint(f())\n");
    }

    #[test]
    fn globals_are_visible_inside_functions() {
        ok("g = 10\n\nfn f()\n    g + 1\n\nprint(f())\n");
        assert!(codes("g = \"s\"\n\nfn f()\n    g + 1\n\nprint(f())\n").len() > 0);
    }

    #[test]
    fn mutual_recursion() {
        ok("fn even(n)\n    if n == 0\n        return true\n    odd(n - 1)\n\nfn odd(n)\n    if n == 0\n        return false\n    even(n - 1)\n\nprint(even(10))\n");
    }

    #[test]
    fn pipelines_are_typed() {
        ok("fn sq(x)\n    x * x\n\nprint([1, 2, 3] |> map(sq) |> sum)\n");
        assert!(codes("print(5 |> len)\n").contains(&"E0101"));
        assert!(codes("xs = [1, 2]\nprint(xs |> nope)\n").contains(&"E0102"));
        assert!(first_msg("print(\"a\" |> sum)\n").contains("argument 1 of `sum`"));
    }

    #[test]
    fn indexing_and_loops() {
        ok("xs = [1, 2, 3]\nprint(xs[0] + 1)\nfor v in xs\n    print(v * 2)\n");
        assert!(codes("xs = [1]\nprint(xs[\"a\"])\n").contains(&"E0101"));
        assert!(codes("n = 5\nprint(n[0])\n").contains(&"E0109"));
        assert!(codes("for x in 5\n    print(x)\n").contains(&"E0109"));
    }

    #[test]
    fn fields_and_constructors() {
        ok("type P = P(x: float, y: float)\n\np = P(1.0, 2.0)\nprint(p.x + p.y)\n");
        assert!(codes("type P = P(x, y)\n\np = P(1, 2)\nprint(p.z)\n").contains(&"E0108"));
        assert!(codes("type P = P(x, y)\n\np = P(1)\n").contains(&"E0103"));
        assert!(codes("type S = A(x) | B\n\ns = A(1)\nprint(s.x)\n").contains(&"E0108"));
    }

    #[test]
    fn annotations() {
        ok("let n: int = 5\nlet f: float = 2\n");
        assert!(first_msg("let n: int = \"a\"\n").contains("declared int"));
        let r = report("fn f(x: Strr)\n    x\n");
        assert_eq!(r.diags[0].code, "E0105");
        ok("fn f(xs: array[int]) -> int\n    sum(xs)\n\nprint(f([1, 2]))\n");
    }

    #[test]
    fn duplicate_definitions() {
        assert!(codes("fn f()\n    1\n\nfn f()\n    2\n").contains(&"E0301"));
        assert!(codes("type A = X | Y\ntype B = X | Z\n").contains(&"E0301"));
    }

    #[test]
    fn interpolation_is_checked_inside() {
        assert_eq!(codes("print(\"{nope}\")\n"), vec!["E0102"]);
        ok("x = 2\nprint(\"x = {x * 2.5}\")\n");
    }

    #[test]
    fn math_builtins() {
        ok("print(sqrt(16), sqrt([1, 4]), floor(2.7), pow(2, 3), min(1, 2.5), max([1, 2]))\n");
        assert!(codes("print(sqrt(\"a\"))\n").contains(&"E0101"));
        assert!(codes("print(len(5))\n").contains(&"E0101"));
        assert!(codes("x = range(\"a\")\n").contains(&"E0101"));
    }

    fn warnings(src: &str) -> Vec<&'static str> {
        report(src).diags.iter().filter(|d| d.severity == Severity::Warning).map(|d| d.code).collect()
    }

    #[test]
    fn unreachable_arms_are_warned_about() {
        assert_eq!(warnings("fn f(n)\n    match n\n        _ => 1\n        0 => 2\n"), vec!["W0201"]);
        assert_eq!(warnings("fn f(n)\n    match n\n        0 => 1\n        0 => 2\n        _ => 3\n"), vec!["W0201"]);
        let t = "type T = A | B\n\n";
        assert_eq!(warnings(&format!("{}fn f(x)\n    match x\n        A => 1\n        B => 2\n        _ => 3\n", t)), vec!["W0201"]);
        assert_eq!(warnings(&format!("{}fn f(x)\n    match x\n        A | B => 1\n        B => 2\n", t)), vec!["W0201"]);
        assert_eq!(warnings("fn f(b)\n    match b\n        true => 1\n        false => 2\n        true => 3\n"), vec!["W0201"]);
        let nested = "type O = S(v) | N\n\nfn f(o)\n    match o\n        S(S(x)) => 1\n        S(_) => 2\n        N => 3\n        S(N) => 4\n";
        assert_eq!(warnings(nested), vec!["W0201"]);
    }

    #[test]
    fn reachable_arms_get_no_warning() {
        assert!(warnings("fn f(n)\n    match n\n        0 => 1\n        1 => 2\n        _ => 3\n").is_empty());
        let t = "type O = S(v) | N\n\nfn f(o)\n    match o\n        S(S(x)) => 1\n        N => 3\n        S(_) => 5\n";
        assert!(warnings(t).is_empty(), "{:?}", report(t).diags);
    }

    #[test]
    fn warnings_do_not_make_a_program_fail_but_errors_do() {
        let r = report("fn f(n)\n    match n\n        _ => 1\n        0 => 2\n");
        assert!(r.diags.iter().all(|d| d.severity == Severity::Warning));
    }

    #[test]
    fn malformed_constructor_patterns_do_not_crash_the_analysis() {
        let t = "type T = A(x) | B\n\n";
        assert!(codes(&format!("{}fn f(t)\n    match t\n        A() => 1\n        B => 2\n", t)).contains(&"E0203"));
        assert!(codes(&format!("{}fn f(t)\n    match t\n        A(1, 2, 3) => 1\n", t)).contains(&"E0203"));
        assert!(codes(&format!("{}fn f(t)\n    match t\n        Q(1) => 1\n        A(_) => 2\n", t)).contains(&"E0202"));
    }

    #[test]
    fn todo_has_any_type_and_fits_every_branch() {
        ok("fn f(n)\n    if n\n        1\n    else\n        todo(\"later\")\n\nprint(f(true))\n");
        assert!(codes("x = todo(1, 2)\n").contains(&"E0103"));
    }

    #[test]
    fn fixes_are_attached_to_diagnostics() {
        let r = report("fn fib(n)\n    n\n\nprint(fibb(1))\n");
        assert_eq!(r.diags[0].fixes.len(), 1);
        assert!(!r.diags[0].fixes[0].machine_applicable);
        let r = report("fn f(n)\n    match n\n        _ => 1\n        0 => 2\n");
        assert!(r.diags[0].fixes[0].machine_applicable);
    }

    #[test]
    fn several_errors_are_reported_together() {
        let r = report("a = nope1\nb = nope2\nif 3\n    print(1)\n");
        assert_eq!(r.diags.len(), 3);
        assert!(r.diags[0].line < r.diags[1].line);
    }
}
