use crate::ast::*;
use crate::parser::ParseError;
use crate::vm::collect_names;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Mutex;

pub const FILE_SHIFT: usize = 20;

static FILES: Mutex<Vec<(usize, String, String)>> = Mutex::new(Vec::new());

static RECORDED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

pub fn record_all(v: Vec<(String, String)>) {
    if let Ok(mut r) = RECORDED.lock() {
        for x in v {
            if !r.iter().any(|(p, _)| *p == x.0) {
                r.push(x);
            }
        }
    }
}

pub fn recorded() -> Vec<(String, String)> {
    RECORDED.lock().map(|r| r.clone()).unwrap_or_default()
}

pub fn register_file(id: usize, path: &str, src: &str) {
    if let Ok(mut f) = FILES.lock() {
        f.retain(|(i, _, _)| *i != id);
        f.push((id, path.to_string(), src.to_string()));
    }
}

pub fn file_info(id: usize) -> Option<(String, String)> {
    FILES.lock().ok().and_then(|f| f.iter().find(|(i, _, _)| *i == id).map(|(_, p, s)| (p.clone(), s.clone())))
}

pub fn split_line(line: usize) -> (usize, usize) {
    (line >> FILE_SHIFT, line & ((1 << FILE_SHIFT) - 1))
}

pub trait Fs {
    fn read(&self, path: &str) -> Option<String>;
}

pub struct DiskFs;

impl Fs for DiskFs {
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

pub struct MapFs(pub HashMap<String, String>);

impl Fs for MapFs {
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

pub fn normalize(path: &str) -> String {
    let p = path.replace('\\', "/");
    let abs = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(l) if *l != "..") {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let j = parts.join("/");
    if abs {
        format!("/{}", j)
    } else if j.is_empty() {
        ".".to_string()
    } else {
        j
    }
}

fn dir_of(path: &str) -> String {
    let p = normalize(path);
    match p.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => p[..i].to_string(),
        None => ".".to_string(),
    }
}

fn join(dir: &str, rel: &str) -> String {
    if rel.starts_with('/') {
        normalize(rel)
    } else if dir == "." {
        normalize(rel)
    } else {
        normalize(&format!("{}/{}", dir, rel))
    }
}

struct ModInfo {
    prefix: String,
    defs: HashSet<String>,
    ctors: HashSet<String>,
    types: HashMap<String, String>,
}

struct State<'a> {
    fs: &'a dyn Fs,
    loaded: HashMap<String, Rc<ModInfo>>,
    next_id: usize,
    stems: HashMap<String, usize>,
    items: Vec<Item>,
    consts: Vec<(String, Span)>,
    traits: Vec<TraitDecl>,
    impls: Vec<ImplDecl>,
    record: &'a mut Vec<(String, String)>,
    stack: Vec<String>,
    root: String,
    taken: HashSet<String>,
    clashed: HashSet<String>,
}

fn err<T>(span: Span, msg: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError { msg: msg.into(), line: span.line, col: span.col })
}

pub fn resolve_and_lift(main_path: &str, mut main: Program, fs: &dyn Fs, record: &mut Vec<(String, String)>) -> Result<Program, ParseError> {
    let mut st = State {
        fs,
        loaded: HashMap::new(),
        next_id: 2,
        stems: HashMap::new(),
        items: Vec::new(),
        consts: Vec::new(),
        traits: Vec::new(),
        impls: Vec::new(),
        record,
        stack: vec![normalize(main_path)],
        root: dir_of(main_path),
        taken: declared(&main),
        clashed: HashSet::new(),
    };
    let dir = dir_of(main_path);
    let imports = main.imports.clone();
    let aliases = st.process_imports(&dir, &imports)?;
    let empty: HashSet<String> = HashSet::new();
    let own = declared(&main);
    rewrite(&mut main, "", &empty, &aliases, &HashMap::new(), &own, &st.clashed)?;
    let mut items = std::mem::take(&mut st.items);
    items.extend(std::mem::take(&mut main.items));
    main.items = items;
    let mut consts = std::mem::take(&mut st.consts);
    consts.extend(std::mem::take(&mut main.consts));
    main.consts = consts;
    let mut traits = std::mem::take(&mut st.traits);
    traits.extend(std::mem::take(&mut main.traits));
    main.traits = traits;
    let mut impls = std::mem::take(&mut st.impls);
    impls.extend(std::mem::take(&mut main.impls));
    main.impls = impls;
    crate::lift::lift(main)
}

impl<'a> State<'a> {
    fn candidates(&self, dir: &str, imp: &ImportDecl) -> Vec<String> {
        let mut out = Vec::new();
        if imp.is_path {
            let mut p = imp.path.clone();
            if !p.ends_with(".bn") {
                p.push_str(".bn");
            }
            out.push(join(dir, &p));
        } else {
            out.push(join(dir, &format!("{}.bn", imp.path)));
            out.push(join(dir, &format!("modules/{}.bn", imp.path)));
            if self.root != dir {
                out.push(join(&self.root, &format!("{}.bn", imp.path)));
                out.push(join(&self.root, &format!("modules/{}.bn", imp.path)));
            }
            out.push(join(&self.root, &format!("bn_modules/{}/{}.bn", imp.path, imp.path)));
            if let Ok(bp) = std::env::var("BN_PATH") {
                for d in bp.split(if cfg!(windows) { ';' } else { ':' }) {
                    if !d.is_empty() {
                        out.push(join(d, &format!("{}.bn", imp.path)));
                    }
                }
            }
        }
        out
    }

    fn process_imports(&mut self, dir: &str, imports: &[ImportDecl]) -> Result<HashMap<String, Rc<ModInfo>>, ParseError> {
        let mut out: HashMap<String, Rc<ModInfo>> = HashMap::new();
        for imp in imports {
            let cands = self.candidates(dir, imp);
            let found = cands.iter().find_map(|c| self.fs.read(c).map(|s| (c.clone(), s)));
            let (key, src) = match found {
                Some(x) => x,
                None => {
                    return err(imp.span, format!("cannot find the module '{}' (looked for {})", imp.path, cands.join(", ")));
                }
            };
            if out.contains_key(&imp.alias) {
                return err(imp.span, format!("the name '{}' is imported twice", imp.alias));
            }
            if let Some(info) = self.loaded.get(&key) {
                out.insert(imp.alias.clone(), info.clone());
                continue;
            }
            if self.stack.contains(&key) {
                let chain = self.stack.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" -> ");
                return err(imp.span, format!("circular import: {} -> {}", chain, key));
            }
            let info = self.load_module(&key, src, imp.span)?;
            out.insert(imp.alias.clone(), info);
        }
        Ok(out)
    }

    fn load_module(&mut self, key: &str, src: String, _span: Span) -> Result<Rc<ModInfo>, ParseError> {
        self.record.push((key.to_string(), src.clone()));
        let id = self.next_id;
        self.next_id += 1;
        register_file(id, key, &src);
        let base = id << FILE_SHIFT;
        let mut toks = match crate::lexer::lex(&src) {
            Ok(t) => t,
            Err(e) => return Err(ParseError { msg: e.msg, line: e.line + base, col: e.col }),
        };
        for t in toks.iter_mut() {
            t.line += base;
        }
        let mut prog = crate::parser::parse_unlifted(toks)?;
        self.stack.push(key.to_string());
        let dir = dir_of(key);
        let imports = prog.imports.clone();
        let aliases = self.process_imports(&dir, &imports)?;
        self.stack.pop();
        let mut defs: HashSet<String> = HashSet::new();
        let mut ctors: HashSet<String> = HashSet::new();
        let mut top: Vec<&Stmt> = Vec::new();
        for it in &prog.items {
            match it {
                Item::Fn(f) => {
                    defs.insert(f.name.clone());
                }
                Item::Type(t) => {
                    for v in &t.variants {
                        ctors.insert(v.name.clone());
                    }
                }
                Item::Stmt(s) => top.push(s),
            }
        }
        for n in collect_names(&top) {
            defs.insert(n);
        }
        let stem = key.rsplit('/').next().unwrap_or("module").trim_end_matches(".bn").to_string();
        let count = self.stems.entry(stem.clone()).or_insert(0);
        *count += 1;
        let prefix = if *count == 1 { stem } else { format!("{}{}", stem, count) };
        let own = declared(&prog);
        let mut types: HashMap<String, String> = HashMap::new();
        let mut names: Vec<&String> = own.iter().collect();
        names.sort();
        for n in names {
            if self.taken.insert(n.clone()) {
                types.insert(n.clone(), n.clone());
            } else {
                self.clashed.insert(n.clone());
                types.insert(n.clone(), format!("{}.{}", prefix, n));
            }
        }
        rewrite(&mut prog, &prefix, &defs, &aliases, &types, &own, &self.clashed)?;
        for (n, sp) in prog.consts.drain(..) {
            let m = if defs.contains(&n) { format!("{}__{}", prefix, n) } else { n };
            self.consts.push((m, sp));
        }
        self.items.extend(std::mem::take(&mut prog.items));
        self.traits.extend(std::mem::take(&mut prog.traits));
        self.impls.extend(std::mem::take(&mut prog.impls));
        let info = Rc::new(ModInfo { prefix, defs, ctors, types });
        self.loaded.insert(key.to_string(), info.clone());
        Ok(info)
    }
}

fn declared(p: &Program) -> HashSet<String> {
    let mut out = HashSet::new();
    for item in &p.items {
        if let Item::Type(t) = item {
            out.insert(t.name.clone());
            out.extend(t.variants.iter().map(|v| v.name.clone()));
        }
    }
    out.extend(p.traits.iter().map(|t| t.name.clone()));
    out
}

fn pat_binds(p: &Pattern, out: &mut HashSet<String>) {
    match &p.kind {
        PatKind::Bind(n) => {
            out.insert(n.clone());
        }
        PatKind::Ctor(_, subs) | PatKind::Or(subs) => {
            for s in subs {
                pat_binds(s, out);
            }
        }
        _ => {}
    }
}

struct Rw<'a> {
    prefix: &'a str,
    defs: &'a HashSet<String>,
    aliases: &'a HashMap<String, Rc<ModInfo>>,
    err: Option<ParseError>,
    types: &'a HashMap<String, String>,
    own: &'a HashSet<String>,
    clashed: &'a HashSet<String>,
}

fn rewrite(
    p: &mut Program,
    prefix: &str,
    defs: &HashSet<String>,
    aliases: &HashMap<String, Rc<ModInfo>>,
    types: &HashMap<String, String>,
    own: &HashSet<String>,
    clashed: &HashSet<String>,
) -> Result<(), ParseError> {
    let mut rw = Rw { prefix, defs, aliases, err: None, types, own, clashed };
    let empty: HashSet<String> = HashSet::new();
    for item in p.items.iter_mut() {
        match item {
            Item::Fn(f) => {
                if let Some(m) = rw.mangle(&f.name, &empty) {
                    f.name = m;
                }
                rw.function(f);
            }
            Item::Stmt(s) => rw.stmt(s, &empty),
            Item::Type(t) => {
                let span = t.span;
                rw.type_name(&mut t.name, span);
                let params = t.params.clone();
                for v in t.variants.iter_mut() {
                    rw.type_name(&mut v.name, v.span);
                    for field in v.fields.iter_mut() {
                        if let Some(ty) = &mut field.ty {
                            rw.type_expr(ty, &params);
                        }
                    }
                }
            }
        }
    }
    for t in p.impls.iter_mut() {
        let span = t.span;
        rw.type_name(&mut t.ty, span);
        if let Some(n) = &mut t.trait_name {
            rw.type_name(n, span);
        }
        for f in t.methods.iter_mut() {
            rw.function(f);
        }
    }
    for t in p.traits.iter_mut() {
        let span = t.span;
        rw.type_name(&mut t.name, span);
        for (f, _) in t.methods.iter_mut() {
            rw.function(f);
        }
    }
    match rw.err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl<'a> Rw<'a> {
    fn type_name(&mut self, n: &mut String, span: Span) {
        if let Some((a, member)) = n.split_once('.') {
            match self.aliases.get(a).and_then(|i| i.types.get(member)) {
                Some(full) if !member.starts_with('_') => *n = full.clone(),
                _ => {
                    let m = format!("the module '{}' has no member '{}'", a, member);
                    self.fail(span, m);
                }
            }
        } else if let Some(full) = self.types.get(n.as_str()) {
            *n = full.clone();
        } else if self.clashed.contains(n.as_str()) && !self.own.contains(n.as_str()) {
            let m = format!("'{}' is defined by more than one module; write it as module.{}", n, n);
            self.fail(span, m);
        }
    }

    fn type_expr(&mut self, t: &mut TypeExpr, params: &[String]) {
        let span = t.span;
        if !params.contains(&t.name) {
            self.type_name(&mut t.name, span);
        }
        for a in t.args.iter_mut() {
            self.type_expr(a, params);
        }
    }

    fn pattern(&mut self, p: &mut Pattern) {
        let span = p.span;
        match &mut p.kind {
            PatKind::Ctor(n, subs) => {
                self.type_name(n, span);
                subs.iter_mut().for_each(|s| self.pattern(s));
            }
            PatKind::Or(subs) => subs.iter_mut().for_each(|s| self.pattern(s)),
            _ => {}
        }
    }

    fn function(&mut self, f: &mut FnDecl) {
        let params = f.tparams.clone();
        for p in f.params.iter_mut() {
            if let Some(t) = &mut p.ty {
                self.type_expr(t, &params);
            }
        }
        if let Some(t) = &mut f.ret {
            self.type_expr(t, &params);
        }
        let span = f.span;
        for b in f.bounds.iter_mut() {
            self.type_name(&mut b.1, span);
        }
        let locals: HashSet<String> = f.params.iter().map(|x| x.name.clone()).collect();
        self.block(&mut f.body, &locals);
    }

    fn mangle(&self, name: &str, locals: &HashSet<String>) -> Option<String> {
        if self.prefix.is_empty() || locals.contains(name) || !self.defs.contains(name) {
            None
        } else {
            Some(format!("{}__{}", self.prefix, name))
        }
    }

    fn fail(&mut self, span: Span, msg: String) {
        if self.err.is_none() {
            self.err = Some(ParseError { msg, line: span.line, col: span.col });
        }
    }

    fn block(&mut self, b: &mut Block, locals: &HashSet<String>) {
        for s in b.iter_mut() {
            self.stmt(s, locals);
        }
    }

    fn stmt(&mut self, s: &mut Stmt, locals: &HashSet<String>) {
        match s {
            Stmt::Let { name, value, span, .. } | Stmt::Assign { name, value, span } => {
                if name.contains('.') || (!locals.contains(name.as_str()) && self.aliases.contains_key(name.as_str())) {
                    let m = format!("cannot assign to a member of the module '{}'; a module's names are read-only from outside", name);
                    self.fail(*span, m);
                }
                if let Some(m) = self.mangle(name, locals) {
                    *name = m;
                }
                self.expr(value, locals);
            }
            Stmt::AssignIndex { name, indices, value, span } => {
                if !locals.contains(name.as_str()) && self.aliases.contains_key(name.as_str()) {
                    let m = format!("cannot assign into a member of the module '{}'", name);
                    self.fail(*span, m);
                }
                if let Some(m) = self.mangle(name, locals) {
                    *name = m;
                }
                for i in indices.iter_mut() {
                    self.expr(i, locals);
                }
                self.expr(value, locals);
            }
            Stmt::Return { value: Some(v), .. } => self.expr(v, locals),
            Stmt::Expr(e) => self.expr(e, locals),
            Stmt::While { cond, body, .. } => {
                self.expr(cond, locals);
                self.block(body, locals);
            }
            Stmt::For { var, iter, body, .. } => {
                if let Some(m) = self.mangle(var, locals) {
                    *var = m;
                }
                self.expr(iter, locals);
                self.block(body, locals);
            }
            _ => {}
        }
    }

    fn expr(&mut self, e: &mut Expr, locals: &HashSet<String>) {
        let span = e.span;
        let mut replace: Option<ExprKind> = None;
        match &mut e.kind {
            ExprKind::Ident(n) => {
                let constant = n.split_once('.').and_then(|(a, m)| self.aliases.get(a).filter(|i| i.defs.contains(m)).map(|i| format!("{}__{}", i.prefix, m)));
                if let Some(full) = constant {
                    *n = full;
                } else if !locals.contains(n.as_str()) && !self.defs.contains(n.as_str()) && n.rsplit('.').next().and_then(|x| x.chars().next()).map_or(false, char::is_uppercase) {
                    self.type_name(n, span);
                } else if let Some(m) = self.mangle(n, locals) {
                    *n = m;
                }
            }
            ExprKind::Field { target, name } => {
                let alias = match &target.kind {
                    ExprKind::Ident(a) if !locals.contains(a) && self.aliases.contains_key(a) => Some(a.clone()),
                    _ => None,
                };
                if let Some(a) = alias {
                    let info = self.aliases[&a].clone();
                    if name.starts_with('_') {
                        self.fail(span, format!("'{}' is private to the module '{}'", name, a));
                    } else if info.defs.contains(name.as_str()) {
                        replace = Some(ExprKind::Ident(format!("{}__{}", info.prefix, name)));
                    } else if info.ctors.contains(name.as_str()) {
                        replace = Some(ExprKind::Ident(info.types.get(name.as_str()).cloned().unwrap_or_else(|| name.clone())));
                    } else {
                        self.fail(span, format!("the module '{}' has no member '{}'", a, name));
                    }
                } else {
                    self.expr(target, locals);
                }
            }
            ExprKind::Lambda { params, body } => {
                let mut inner = locals.clone();
                for p in params.iter() {
                    inner.insert(p.name.clone());
                }
                self.block(body, &inner);
            }
            ExprKind::Record { name, fields } => {
                self.type_name(name, span);
                for (_, v) in fields.iter_mut() {
                    self.expr(v, locals);
                }
            }
            ExprKind::Try(i) | ExprKind::Unary { expr: i, .. } => self.expr(i, locals),
            ExprKind::Interp(parts) => {
                for p in parts.iter_mut() {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x, locals);
                    }
                }
            }
            ExprKind::List(xs) => {
                for x in xs.iter_mut() {
                    self.expr(x, locals);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Pipe { lhs, rhs } => {
                self.expr(lhs, locals);
                self.expr(rhs, locals);
            }
            ExprKind::Call { callee, args } => {
                self.expr(callee, locals);
                for a in args.iter_mut() {
                    self.expr(a, locals);
                }
            }
            ExprKind::Index { target, index } => {
                self.expr(target, locals);
                self.expr(index, locals);
            }
            ExprKind::If { cond, then, otherwise } => {
                self.expr(cond, locals);
                self.block(then, locals);
                if let Some(o) = otherwise {
                    self.block(o, locals);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee, locals);
                for a in arms.iter_mut() {
                    let mut l2 = locals.clone();
                    self.pattern(&mut a.pat);
                    pat_binds(&a.pat, &mut l2);
                    self.block(&mut a.body, &l2);
                }
            }
            _ => {}
        }
        if let Some(k) = replace {
            e.kind = k;
        }
    }
}
