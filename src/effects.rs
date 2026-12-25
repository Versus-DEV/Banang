use crate::ast::*;
use std::collections::{HashMap, HashSet, VecDeque};

pub const EFFECTS: [&str; 7] = ["Io", "Fs", "Net", "Proc", "Env", "Time", "Random"];

fn of_builtin(n: &str) -> Option<&'static str> {
    Some(match n {
        "print" | "write" | "eprint" | "input" => "Io",
        "read_file" | "write_file" | "append_file" | "file_exists" | "list_dir" | "make_dir" | "remove_file" => "Fs",
        "http_get" | "http_post" => "Net",
        "run_process" | "exit" => "Proc",
        "env" | "args" => "Env",
        "now" | "monotonic" | "sleep" => "Time",
        "seed" | "random" | "randint" | "shuffle" | "choice" => "Random",
        _ => return None,
    })
}

#[derive(Default)]
struct Node {
    direct: Vec<(&'static str, String)>,
    refs: Vec<String>,
    locals: HashSet<String>,
}

impl Node {
    fn name(&mut self, n: &str) {
        self.refs.push(n.to_string());
    }

    fn pattern(&mut self, p: &Pattern) {
        match &p.kind {
            PatKind::Bind(n) => {
                self.locals.insert(n.clone());
            }
            PatKind::Ctor(_, ps) | PatKind::Or(ps) => ps.iter().for_each(|p| self.pattern(p)),
            _ => {}
        }
    }

    fn block(&mut self, b: &Block) {
        b.iter().for_each(|s| self.stmt(s));
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { name, value, .. } | Stmt::Assign { name, value, .. } => {
                self.locals.insert(name.clone());
                self.expr(value);
            }
            Stmt::Return { value: Some(v), .. } => self.expr(v),
            Stmt::AssignIndex { indices, value, .. } => {
                indices.iter().for_each(|i| self.expr(i));
                self.expr(value);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::For { var, iter, body, .. } => {
                self.locals.insert(var.clone());
                self.expr(iter);
                self.block(body);
            }
            Stmt::Expr(e) => self.expr(e),
            _ => {}
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Ident(n) => self.name(n),
            ExprKind::Interp(parts) => parts.iter().for_each(|p| {
                if let InterpPart::Expr(x) = p {
                    self.expr(x)
                }
            }),
            ExprKind::List(xs) => xs.iter().for_each(|x| self.expr(x)),
            ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => self.expr(expr),
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Pipe { lhs, rhs } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Call { callee, args } => {
                if let (ExprKind::Ident(n), Some(Expr { kind: ExprKind::Str(inner), .. })) = (&callee.kind, args.first()) {
                    if n == "__try" {
                        if let Some(fx) = of_builtin(inner) {
                            self.direct.push((fx, inner.clone()));
                        }
                    }
                }
                self.expr(callee);
                args.iter().for_each(|a| self.expr(a));
            }
            ExprKind::Index { target, index } => {
                self.expr(target);
                self.expr(index);
            }
            ExprKind::Field { target, .. } => self.expr(target),
            ExprKind::If { cond, then, otherwise } => {
                self.expr(cond);
                self.block(then);
                if let Some(o) = otherwise {
                    self.block(o);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for a in arms {
                    self.pattern(&a.pat);
                    self.block(&a.body);
                }
            }
            ExprKind::Lambda { body, .. } => self.block(body),
            ExprKind::Record { fields, .. } => fields.iter().for_each(|f| self.expr(&f.1)),
            _ => {}
        }
    }
}

pub struct Summary {
    pub name: String,
    pub span: Span,
    pub calls: Vec<String>,
    pub effects: Vec<&'static str>,
    pub declared: Option<Vec<String>>,
    pub contracts: Vec<(String, usize)>,
}

pub fn summarize(p: &Program) -> Vec<Summary> {
    let mut nodes: HashMap<&str, Node> = HashMap::new();
    let mut decls = Vec::new();
    for item in &p.items {
        if let Item::Fn(f) = item {
            let mut n = Node::default();
            n.locals.extend(f.params.iter().map(|p| p.name.clone()));
            n.block(&f.body);
            nodes.insert(&f.name, n);
            decls.push(f);
        }
    }
    decls
        .iter()
        .map(|f| {
            let own = &nodes[f.name.as_str()];
            let mut calls: Vec<String> = own.refs.iter().filter(|r| !own.locals.contains(*r) && nodes.contains_key(r.as_str())).cloned().collect();
            calls.sort();
            calls.dedup();
            let mut effects = Vec::new();
            let mut seen: HashSet<&str> = HashSet::from([f.name.as_str()]);
            let mut queue = vec![f.name.as_str()];
            while let Some(name) = queue.pop() {
                let node = &nodes[name];
                effects.extend(node.direct.iter().map(|d| d.0));
                for r in node.refs.iter().filter(|r| !node.locals.contains(*r)) {
                    match nodes.get_key_value(r.as_str()) {
                        Some((next, _)) => {
                            if seen.insert(*next) {
                                queue.push(*next);
                            }
                        }
                        None => effects.extend(of_builtin(r)),
                    }
                }
            }
            effects.sort();
            effects.dedup();
            let contracts = f
                .body
                .iter()
                .filter_map(|s| match s {
                    Stmt::Expr(Expr { kind: ExprKind::Call { args, .. }, .. }) => match args.get(1) {
                        Some(Expr { kind: ExprKind::Str(m), span }) if m.starts_with("'requires' of ") => Some(("requires".to_string(), span.line)),
                        Some(Expr { kind: ExprKind::Str(m), span }) if m.starts_with("'ensures' of ") => Some(("ensures".to_string(), span.line)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            Summary { name: f.name.clone(), span: f.span, calls, effects, declared: f.uses.clone(), contracts }
        })
        .collect()
}

pub fn check(p: &Program) -> Vec<(Span, String)> {
    let mut fns: HashMap<&str, Node> = HashMap::new();
    let mut globals = Node::default();
    let mut global_values: HashMap<String, Node> = HashMap::new();
    for item in &p.items {
        match item {
            Item::Fn(f) => {
                let mut n = Node::default();
                n.locals.extend(f.params.iter().map(|p| p.name.clone()));
                n.block(&f.body);
                fns.insert(&f.name, n);
            }
            Item::Stmt(s) => {
                if let Stmt::Let { name, value, .. } | Stmt::Assign { name, value, .. } = s {
                    global_values.entry(name.clone()).or_default().expr(value);
                }
                globals.stmt(s);
            }
            Item::Type(_) => {}
        }
    }
    let mut out = Vec::new();
    for item in &p.items {
        let f = match item {
            Item::Fn(f) => f,
            _ => continue,
        };
        let allowed = match &f.uses {
            Some(u) => u,
            None => continue,
        };
        let mut queue: VecDeque<(&str, bool)> = VecDeque::from([(f.name.as_str(), false)]);
        let mut seen: HashSet<(&str, bool)> = queue.iter().cloned().collect();
        let mut reported: HashSet<&str> = HashSet::new();
        while let Some((name, is_global)) = queue.pop_front() {
            let node = if is_global { global_values.get(name) } else { fns.get(name) };
            let node = match node {
                Some(n) => n,
                None => continue,
            };
            let mut found: Vec<(&str, &str)> = node.direct.iter().map(|d| (d.0, d.1.as_str())).collect();
            for r in &node.refs {
                if node.locals.contains(r) && !is_global {
                    continue;
                }
                let next = if fns.contains_key(r.as_str()) {
                    Some((r.as_str(), false))
                } else if global_values.contains_key(r) {
                    Some((r.as_str(), true))
                } else {
                    if let Some(fx) = of_builtin(r) {
                        found.push((fx, r.as_str()));
                    }
                    None
                };
                if let Some(n) = next {
                    if seen.insert(n) {
                        queue.push_back(n);
                    }
                }
            }
            for (fx, via) in found {
                if !allowed.iter().any(|a| a == fx) && reported.insert(fx) {
                    out.push((f.span, format!("`{}` needs the effect {} (through `{}`), but declares uses {{{}}}", f.name, fx, via, allowed.join(", "))));
                }
            }
        }
    }
    out
}
