use crate::ast::*;
use std::collections::{BTreeMap, HashMap};

type Unit = BTreeMap<String, i32>;

#[derive(Clone, PartialEq)]
enum Q {
    Lit,
    Unknown,
    Known(Unit),
}

pub fn parse(text: &str) -> Unit {
    let mut out = Unit::new();
    let mut sign = 1;
    for piece in text.split_inclusive(['*', '/']) {
        let (atom, op) = match piece.strip_suffix('/') {
            Some(a) => (a, Some(-1)),
            None => (piece.trim_end_matches('*'), None),
        };
        if !atom.is_empty() && atom != "1" {
            *out.entry(atom.to_string()).or_insert(0) += sign;
        }
        if let Some(s) = op {
            sign = s;
        }
    }
    out.retain(|_, p| *p != 0);
    out
}

fn show(u: &Unit) -> String {
    if u.is_empty() {
        return "no unit".to_string();
    }
    let part = |(n, p): (&String, &i32)| if p.abs() == 1 { n.clone() } else { format!("{}^{}", n, p.abs()) };
    let top: Vec<String> = u.iter().filter(|x| *x.1 > 0).map(part).collect();
    let bottom: Vec<String> = u.iter().filter(|x| *x.1 < 0).map(part).collect();
    let top = if top.is_empty() { "1".to_string() } else { top.join("*") };
    if bottom.is_empty() {
        top
    } else {
        format!("{}/{}", top, bottom.join("/"))
    }
}

fn of_type(t: &Option<TypeExpr>) -> Q {
    match t.as_ref().and_then(|t| t.unit.as_ref()) {
        Some(u) => Q::Known(parse(u)),
        None => Q::Unknown,
    }
}

struct Checker<'a> {
    fns: HashMap<&'a str, &'a FnDecl>,
    out: Vec<(Span, String)>,
    ret: Q,
}

impl<'a> Checker<'a> {
    fn same(&mut self, a: Q, b: Q, span: Span, what: &str) -> Q {
        match (a, b) {
            (Q::Known(x), Q::Known(y)) => {
                if x != y {
                    self.out.push((span, format!("{}: {} and {}", what, show(&x), show(&y))));
                }
                Q::Known(x)
            }
            (Q::Known(x), _) | (_, Q::Known(x)) => Q::Known(x),
            (Q::Lit, Q::Lit) => Q::Lit,
            _ => Q::Unknown,
        }
    }

    fn combine(a: Q, b: Q, sign: i32) -> Q {
        let times = |mut x: Unit, y: Unit| {
            for (n, p) in y {
                *x.entry(n).or_insert(0) += p * sign;
            }
            x.retain(|_, p| *p != 0);
            Q::Known(x)
        };
        match (a, b) {
            (Q::Unknown, _) | (_, Q::Unknown) => Q::Unknown,
            (Q::Lit, Q::Lit) => Q::Lit,
            (Q::Known(x), Q::Lit) => Q::Known(x),
            (Q::Lit, Q::Known(y)) => times(Unit::new(), y),
            (Q::Known(x), Q::Known(y)) => times(x, y),
        }
    }

    fn block(&mut self, b: &Block, env: &mut HashMap<String, Q>) -> Q {
        let mut last = Q::Unknown;
        for s in b {
            last = self.stmt(s, env);
        }
        last
    }

    fn stmt(&mut self, s: &Stmt, env: &mut HashMap<String, Q>) -> Q {
        match s {
            Stmt::Let { name, ty, value, span } => {
                let got = self.expr(value, env);
                let declared = of_type(ty);
                let q = if declared == Q::Unknown { got } else { self.same(declared, got, *span, "the value has a different unit from the declared one") };
                env.insert(name.clone(), q);
            }
            Stmt::Assign { name, value, span } => {
                let got = self.expr(value, env);
                let q = match env.get(name).cloned() {
                    Some(old @ Q::Known(_)) => self.same(old, got, *span, &format!("'{}' changes unit", name)),
                    _ => got,
                };
                env.insert(name.clone(), q);
            }
            Stmt::Return { value: Some(v), span } => {
                let got = self.expr(v, env);
                let want = self.ret.clone();
                if want != Q::Unknown {
                    self.same(want, got, *span, "the returned value has the wrong unit");
                }
            }
            Stmt::AssignIndex { indices, value, .. } => {
                indices.iter().for_each(|i| {
                    self.expr(i, env);
                });
                self.expr(value, env);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond, env);
                self.block(body, env);
            }
            Stmt::For { var, iter, body, .. } => {
                let q = self.expr(iter, env);
                env.insert(var.clone(), q);
                self.block(body, env);
            }
            Stmt::Expr(e) => return self.expr(e, env),
            _ => {}
        }
        Q::Unknown
    }

    fn call(&mut self, name: &str, args: &[(Q, Span)], span: Span) -> Q {
        if let Some(f) = self.fns.get(name).copied() {
            for (p, (q, at)) in f.params.iter().zip(args) {
                let want = of_type(&p.ty);
                if want != Q::Unknown {
                    self.same(want, q.clone(), *at, &format!("argument '{}' of {} has the wrong unit", p.name, name));
                }
            }
            return of_type(&f.ret);
        }
        let first = args.first().map(|a| a.0.clone()).unwrap_or(Q::Unknown);
        match name {
            "abs" | "sum" | "floor" | "ceil" | "round" | "mean" | "stdev" | "norm" | "sort" | "reverse" => first,
            "min" | "max" | "hypot" => args.iter().skip(1).fold(first, |a, b| self.same(a, b.0.clone(), span, "mixed units")),
            "sqrt" => match first {
                Q::Known(u) if u.values().all(|p| p % 2 == 0) => Q::Known(u.into_iter().map(|(n, p)| (n, p / 2)).collect()),
                Q::Lit => Q::Lit,
                _ => Q::Unknown,
            },
            _ => Q::Unknown,
        }
    }

    fn expr(&mut self, e: &Expr, env: &mut HashMap<String, Q>) -> Q {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) => Q::Lit,
            ExprKind::Ident(n) => env.get(n).cloned().unwrap_or(Q::Unknown),
            ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => self.expr(expr, env),
            ExprKind::Binary { op, lhs, rhs } => {
                let a = self.expr(lhs, env);
                let b = self.expr(rhs, env);
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mod => self.same(a, b, e.span, &format!("'{}' needs equal units", op.symbol())),
                    BinOp::Mul => Self::combine(a, b, 1),
                    BinOp::Div => Self::combine(a, b, -1),
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        self.same(a, b, e.span, "comparing different units");
                        Q::Unknown
                    }
                    _ => Q::Unknown,
                }
            }
            ExprKind::Pipe { lhs, rhs } => {
                self.expr(lhs, env);
                self.expr(rhs, env);
                Q::Unknown
            }
            ExprKind::Call { callee, args } => {
                let qs: Vec<(Q, Span)> = args.iter().map(|a| (self.expr(a, env), a.span)).collect();
                match &callee.kind {
                    ExprKind::Ident(n) if !env.contains_key(n) => self.call(n, &qs, e.span),
                    _ => Q::Unknown,
                }
            }
            ExprKind::List(xs) => xs.iter().fold(Q::Lit, |acc, x| {
                let q = self.expr(x, env);
                self.same(acc, q, x.span, "an array mixes units")
            }),
            ExprKind::Index { target, index } => {
                self.expr(index, env);
                self.expr(target, env)
            }
            ExprKind::Field { target, .. } => {
                self.expr(target, env);
                Q::Unknown
            }
            ExprKind::If { cond, then, otherwise } => {
                self.expr(cond, env);
                let a = self.block(then, env);
                match otherwise {
                    Some(o) => {
                        let b = self.block(o, env);
                        self.same(a, b, e.span, "the branches have different units")
                    }
                    None => Q::Unknown,
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee, env);
                arms.iter().fold(Q::Lit, |acc, arm| {
                    let q = self.block(&arm.body, &mut env.clone());
                    self.same(acc, q, e.span, "the arms have different units")
                })
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x, env);
                    }
                }
                Q::Unknown
            }
            ExprKind::Record { fields, .. } => {
                for f in fields {
                    self.expr(&f.1, env);
                }
                Q::Unknown
            }
            _ => Q::Unknown,
        }
    }
}

pub fn check(p: &Program) -> Vec<(Span, String)> {
    let mut c = Checker { fns: HashMap::new(), out: Vec::new(), ret: Q::Unknown };
    for item in &p.items {
        if let Item::Fn(f) = item {
            c.fns.insert(&f.name, f);
        }
    }
    let mut globals = HashMap::new();
    for item in &p.items {
        if let Item::Stmt(s) = item {
            c.stmt(s, &mut globals);
        }
    }
    for item in &p.items {
        if let Item::Fn(f) = item {
            let mut env = globals.clone();
            for p in &f.params {
                env.insert(p.name.clone(), of_type(&p.ty));
            }
            c.ret = of_type(&f.ret);
            let last = c.block(&f.body, &mut env);
            if c.ret != Q::Unknown && matches!(f.body.last(), Some(Stmt::Expr(_))) {
                let want = c.ret.clone();
                c.same(want, last, f.span, &format!("`{}` returns the wrong unit", f.name));
            }
        }
    }
    c.out
}
