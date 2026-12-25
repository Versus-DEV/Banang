use crate::ast::*;
use crate::parser::ParseError;
use crate::types::walk_stmt;
use crate::vm::collect_names;
use std::collections::{HashMap, HashSet};

const PRELUDE: &str = include_str!("prelude.bn");

struct Lifter {
    n: usize,
    tmp: usize,
    out: Vec<FnDecl>,
    ctors: HashMap<String, Vec<String>>,
    err: Option<ParseError>,
    in_fn: bool,
    ufcs: HashSet<String>,
    fields: HashSet<String>,
    fn_names: HashSet<String>,
}

fn pat_names(p: &Pattern, out: &mut HashSet<String>) {
    match &p.kind {
        PatKind::Ctor(n, subs) => {
            out.insert(n.clone());
            for s in subs {
                pat_names(s, out);
            }
        }
        PatKind::Or(alts) => {
            for a in alts {
                pat_names(a, out);
            }
        }
        _ => {}
    }
}

fn type_names(t: &TypeExpr, out: &mut HashSet<String>) {
    out.insert(t.name.clone());
    for a in &t.args {
        type_names(a, out);
    }
}

fn names_block(b: &Block, out: &mut HashSet<String>) {
    for s in b {
        names_stmt(s, out);
    }
}

fn names_stmt(s: &Stmt, out: &mut HashSet<String>) {
    match s {
        Stmt::Let { value, ty, .. } => {
            if let Some(t) = ty {
                type_names(t, out);
            }
            names_expr(value, out);
        }
        Stmt::Assign { value, .. } => names_expr(value, out),
        Stmt::Return { value: Some(v), .. } => names_expr(v, out),
        Stmt::AssignIndex { name, indices, value, .. } => {
            out.insert(name.clone());
            for i in indices {
                names_expr(i, out);
            }
            names_expr(value, out);
        }
        Stmt::Expr(e) => names_expr(e, out),
        Stmt::While { cond, body, .. } => {
            names_expr(cond, out);
            names_block(body, out);
        }
        Stmt::For { iter, body, .. } => {
            names_expr(iter, out);
            names_block(body, out);
        }
        _ => {}
    }
}

fn names_expr(e: &Expr, out: &mut HashSet<String>) {
    match &e.kind {
        ExprKind::Ident(n) => {
            out.insert(n.clone());
        }
        ExprKind::Record { name, fields } => {
            out.insert(name.clone());
            for (_, v) in fields {
                names_expr(v, out);
            }
        }
        ExprKind::Lambda { body, .. } => names_block(body, out),
        ExprKind::Try(i) | ExprKind::Unary { expr: i, .. } => names_expr(i, out),
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    names_expr(x, out);
                }
            }
        }
        ExprKind::List(xs) => {
            for x in xs {
                names_expr(x, out);
            }
        }
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Pipe { lhs, rhs } => {
            names_expr(lhs, out);
            names_expr(rhs, out);
        }
        ExprKind::Call { callee, args } => {
            names_expr(callee, out);
            for a in args {
                names_expr(a, out);
            }
        }
        ExprKind::Index { target, index } => {
            names_expr(target, out);
            names_expr(index, out);
        }
        ExprKind::Field { target, .. } => names_expr(target, out),
        ExprKind::If { cond, then, otherwise } => {
            names_expr(cond, out);
            names_block(then, out);
            if let Some(o) = otherwise {
                names_block(o, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            names_expr(scrutinee, out);
            for a in arms {
                pat_names(&a.pat, out);
                names_block(&a.body, out);
            }
        }
        _ => {}
    }
}

fn names_used(stmts: &[&Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    for s in stmts {
        names_stmt(s, &mut out);
    }
    out
}

fn merge_prelude(p: &mut Program) {
    let mut toks = match crate::lexer::lex(PRELUDE) {
        Ok(t) => t,
        Err(_) => return,
    };
    for t in toks.iter_mut() {
        t.line += crate::parser::PRELUDE_LINE_BASE;
    }
    let pre = match crate::parser::parse_unlifted(toks) {
        Ok(p) => p,
        Err(_) => return,
    };
    let mut user: HashSet<String> = HashSet::new();
    let mut user_stmts: Vec<&Stmt> = Vec::new();
    for it in &p.items {
        match it {
            Item::Fn(f) => {
                user.insert(f.name.clone());
            }
            Item::Type(t) => {
                user.insert(t.name.clone());
                for v in &t.variants {
                    user.insert(v.name.clone());
                }
            }
            Item::Stmt(s) => user_stmts.push(s),
        }
    }
    for n in collect_names(&user_stmts) {
        user.insert(n);
    }
    let mut used: HashSet<String> = HashSet::new();
    for it in &p.items {
        match it {
            Item::Fn(f) => {
                let refs: Vec<&Stmt> = f.body.iter().collect();
                used.extend(names_used(&refs));
            }
            Item::Stmt(s) => used.extend(names_used(&[s])),
            Item::Type(_) => {}
        }
    }
    for im in &p.impls {
        for f in &im.methods {
            names_block(&f.body, &mut used);
        }
    }
    for t in &p.traits {
        for (f, _) in &t.methods {
            names_block(&f.body, &mut used);
        }
    }
    let mut chosen_fn: HashSet<String> = HashSet::new();
    let mut chosen_ty: HashSet<String> = HashSet::new();
    let mut chosen_const: HashSet<String> = HashSet::new();
    loop {
        let mut changed = false;
        for it in &pre.items {
            match it {
                Item::Fn(f) => {
                    if !chosen_fn.contains(&f.name) && !user.contains(&f.name) && used.contains(&f.name) {
                        chosen_fn.insert(f.name.clone());
                        let refs: Vec<&Stmt> = f.body.iter().collect();
                        used.extend(names_used(&refs));
                        changed = true;
                    }
                }
                Item::Type(t) => {
                    let wanted = t.variants.iter().any(|v| used.contains(&v.name));
                    let clash = t.variants.iter().any(|v| user.contains(&v.name)) || user.contains(&t.name);
                    if !chosen_ty.contains(&t.name) && wanted && !clash {
                        chosen_ty.insert(t.name.clone());
                        changed = true;
                    }
                }
                Item::Stmt(Stmt::Assign { name, value, .. }) => {
                    if !chosen_const.contains(name) && !user.contains(name) && used.contains(name) {
                        chosen_const.insert(name.clone());
                        let mut o = HashSet::new();
                        names_expr(value, &mut o);
                        used.extend(o);
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if !changed {
            break;
        }
    }
    let mut front: Vec<Item> = Vec::new();
    for it in &pre.items {
        if let Item::Type(t) = it {
            if chosen_ty.contains(&t.name) {
                front.push(it.clone());
            }
        }
    }
    for it in &pre.items {
        if let Item::Stmt(Stmt::Assign { name, .. }) = it {
            if chosen_const.contains(name) {
                front.push(it.clone());
            }
        }
    }
    for it in &pre.items {
        if let Item::Fn(f) = it {
            if chosen_fn.contains(&f.name) {
                front.push(it.clone());
            }
        }
    }
    for (n, sp) in &pre.consts {
        if chosen_const.contains(n) {
            p.consts.push((n.clone(), *sp));
        }
    }
    front.extend(std::mem::take(&mut p.items));
    p.items = front;
}

pub fn lift(mut p: Program) -> Result<Program, ParseError> {
    merge_prelude(&mut p);
    let mut ctors: HashMap<String, Vec<String>> = HashMap::new();
    let used_all: HashSet<String> = {
        let mut o = HashSet::new();
        for it in &p.items {
            match it {
                Item::Fn(f) => {
                    names_block(&f.body, &mut o);
                    for pp in &f.params {
                        if let Some(t) = &pp.ty {
                            type_names(t, &mut o);
                        }
                    }
                    if let Some(t) = &f.ret {
                        type_names(t, &mut o);
                    }
                }
                Item::Stmt(s) => names_stmt(s, &mut o),
                Item::Type(td) => {
                    for v in &td.variants {
                        for f in &v.fields {
                            if let Some(t) = &f.ty {
                                type_names(t, &mut o);
                            }
                        }
                    }
                }
            }
        }
        o
    };
    let mut used_all = used_all;
    if used_all.contains("items") {
        used_all.insert(crate::parser::tuple_name(2));
    }
    for n in 1..=8usize {
        if !used_all.contains(&crate::parser::tuple_name(n)) {
            continue;
        }
        let name = crate::parser::tuple_name(n);
        let sp = Span { line: 1, col: 1 };
        let fields: Vec<Field> = (0..n).map(|i| Field { name: format!("_{}", i), ty: None }).collect();
        ctors.insert(name.clone(), fields.iter().map(|f| f.name.clone()).collect());
        p.items.insert(0, Item::Type(TypeDecl { name: name.clone(), params: Vec::new(), variants: vec![Variant { name, fields, span: sp }], span: sp }));
    }
    for item in &p.items {
        if let Item::Type(t) = item {
            for v in &t.variants {
                ctors.insert(v.name.clone(), v.fields.iter().map(|f| f.name.clone()).collect());
            }
        }
    }
    let mut l = Lifter {
        n: 0,
        tmp: 0,
        out: Vec::new(),
        ctors,
        err: None,
        in_fn: false,
        ufcs: HashSet::new(),
        fields: HashSet::new(),
        fn_names: HashSet::new(),
    };
    for f in l.ctors.values() {
        for n in f {
            l.fields.insert(n.clone());
        }
    }
    l.lower_traits(&mut p);
    for it in &p.items {
        if let Item::Fn(f) = it {
            l.fn_names.insert(f.name.clone());
        }
    }
    let top_scope: HashSet<String> = {
        let top: Vec<&Stmt> = p.items.iter().filter_map(|i| if let Item::Stmt(s) = i { Some(s) } else { None }).collect();
        collect_names(&top).into_iter().collect()
    };
    let old_items = std::mem::take(&mut p.items);
    let mut new_items: Vec<Item> = Vec::with_capacity(old_items.len());
    for item in old_items {
        match item {
            Item::Fn(mut f) => {
                let mut scope: HashSet<String> = f.params.iter().map(|x| x.name.clone()).collect();
                let refs: Vec<&Stmt> = f.body.iter().collect();
                for n in collect_names(&refs) {
                    scope.insert(n);
                }
                l.in_fn = true;
                l.block(&mut f.body, &scope);
                new_items.push(Item::Fn(f));
            }
            Item::Stmt(mut s) => {
                l.in_fn = false;
                let mut pre = Vec::new();
                l.stmt(&mut s, &top_scope, &mut pre);
                new_items.extend(pre.into_iter().map(Item::Stmt));
                new_items.push(Item::Stmt(s));
            }
            other => new_items.push(other),
        }
    }
    if let Some(e) = l.err {
        return Err(e);
    }
    p.items = new_items;
    p.items.extend(l.out.into_iter().map(Item::Fn));
    Ok(p)
}

fn mk_id(n: &str, span: Span) -> Expr {
    Expr { kind: ExprKind::Ident(n.to_string()), span }
}

fn mk_call(f: &str, args: Vec<Expr>, span: Span) -> Expr {
    Expr { kind: ExprKind::Call { callee: Box::new(mk_id(f, span)), args }, span }
}

fn mk_str(s: &str, span: Span) -> Expr {
    Expr { kind: ExprKind::Str(s.to_string()), span }
}

struct MethodInfo {
    arity: usize,
    trait_name: Option<String>,
    entries: Vec<(Vec<String>, String)>,
    span: Span,
}

impl Lifter {
    fn lower_traits(&mut self, p: &mut Program) {
        if p.traits.is_empty() && p.impls.is_empty() {
            return;
        }
        let mut type_ctors: HashMap<String, Vec<String>> = HashMap::new();
        for it in &p.items {
            if let Item::Type(t) = it {
                type_ctors.insert(t.name.clone(), t.variants.iter().map(|v| v.name.clone()).collect());
            }
        }
        let builtin_kinds = ["int", "float", "str", "bool", "array", "map", "set", "function"];
        let user_fns: HashSet<String> = p.items.iter().filter_map(|i| if let Item::Fn(f) = i { Some(f.name.clone()) } else { None }).collect();
        let mut methods: Vec<(String, MethodInfo)> = Vec::new();
        let mut new_fns: Vec<FnDecl> = Vec::new();
        let traits = p.traits.clone();
        let impls = p.impls.clone();
        let mut seen_trait: HashSet<String> = HashSet::new();
        for t in &traits {
            if !seen_trait.insert(t.name.clone()) {
                self.fail(t.span, format!("the trait '{}' is declared twice", t.name));
            }
            for (f, has_body) in &t.methods {
                if let Some((_, other)) = methods.iter().find(|(n, _)| *n == f.name) {
                    let m = format!("the method '{}' is declared by two traits ('{}' and '{}')", f.name, other.trait_name.clone().unwrap_or_default(), t.name);
                    self.fail(f.span, m);
                    continue;
                }
                if user_fns.contains(&f.name) {
                    let m = format!("the trait method '{}' clashes with a function of the same name", f.name);
                    self.fail(f.span, m);
                }
                methods.push((f.name.clone(), MethodInfo { arity: f.params.len(), trait_name: Some(t.name.clone()), entries: Vec::new(), span: f.span }));
                if *has_body {
                    let mut d = f.clone();
                    d.name = format!("__default_{}_{}", t.name, f.name);
                    new_fns.push(d);
                }
            }
        }
        for im in &impls {
            let kinds: Vec<String> = if let Some(cs) = type_ctors.get(&im.ty) {
                cs.clone()
            } else if self.ctors.contains_key(&im.ty) {
                vec![im.ty.clone()]
            } else if builtin_kinds.contains(&im.ty.as_str()) {
                vec![im.ty.clone()]
            } else {
                let m = format!("impl for an unknown type '{}'", im.ty);
                self.fail(im.span, m);
                continue;
            };
            let tdecl = match &im.trait_name {
                Some(tn) => match traits.iter().find(|t| &t.name == tn) {
                    Some(t) => Some(t.clone()),
                    None => {
                        let m = format!("unknown trait '{}'", tn);
                        self.fail(im.span, m);
                        continue;
                    }
                },
                None => None,
            };
            let mut defined: HashSet<String> = HashSet::new();
            for f in &im.methods {
                if let Some(t) = &tdecl {
                    if !t.methods.iter().any(|(m, _)| m.name == f.name) {
                        let m = format!("the trait '{}' has no method '{}'", t.name, f.name);
                        self.fail(f.span, m);
                        continue;
                    }
                }
                if !defined.insert(f.name.clone()) {
                    let m = format!("'{}' is defined twice in this impl", f.name);
                    self.fail(f.span, m);
                    continue;
                }
                let idx = match methods.iter().position(|(n, _)| *n == f.name) {
                    Some(i) => i,
                    None => {
                        if user_fns.contains(&f.name) {
                            let m = format!("the method '{}' clashes with a function of the same name", f.name);
                            self.fail(f.span, m);
                        }
                        methods.push((f.name.clone(), MethodInfo { arity: f.params.len(), trait_name: None, entries: Vec::new(), span: f.span }));
                        methods.len() - 1
                    }
                };
                if methods[idx].1.arity != f.params.len() {
                    let m = format!("'{}' takes {} parameter(s) here but {} elsewhere", f.name, f.params.len(), methods[idx].1.arity);
                    self.fail(f.span, m);
                    continue;
                }
                let mut d = f.clone();
                d.name = format!("__impl_{}_{}", im.ty, f.name);
                methods[idx].1.entries.push((kinds.clone(), d.name.clone()));
                new_fns.push(d);
            }
            if let Some(t) = &tdecl {
                for (m, has_body) in &t.methods {
                    if defined.contains(&m.name) {
                        continue;
                    }
                    if *has_body {
                        if let Some(idx) = methods.iter().position(|(n, _)| *n == m.name) {
                            methods[idx].1.entries.push((kinds.clone(), format!("__default_{}_{}", t.name, m.name)));
                        }
                    } else {
                        let msg = format!("impl {} for {} is missing the method '{}'", t.name, im.ty, m.name);
                        self.fail(im.span, msg);
                    }
                }
            }
        }
        for (name, info) in methods {
            let span = info.span;
            let mut params: Vec<Param> = vec![Param { name: "self".to_string(), ty: None, span }];
            for i in 1..info.arity {
                params.push(Param { name: format!("p{}", i), ty: None, span });
            }
            let mut body: Block = Vec::new();
            for (kinds, target) in &info.entries {
                let mut cond: Option<Expr> = None;
                for k in kinds {
                    let c = mk_call("__is_kind", vec![mk_id("self", span), mk_str(k, span)], span);
                    cond = Some(match cond {
                        None => c,
                        Some(prev) => Expr { kind: ExprKind::Binary { op: BinOp::Or, lhs: Box::new(prev), rhs: Box::new(c) }, span },
                    });
                }
                let cond = match cond {
                    Some(c) => c,
                    None => continue,
                };
                let mut args: Vec<Expr> = vec![mk_call("__any", vec![mk_id("self", span)], span)];
                for i in 1..info.arity {
                    args.push(mk_id(&format!("p{}", i), span));
                }
                let ret = Stmt::Return { value: Some(mk_call(target, args, span)), span };
                body.push(Stmt::Expr(Expr { kind: ExprKind::If { cond: Box::new(cond), then: vec![ret], otherwise: None }, span }));
            }
            let msg = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(mk_str(&format!("no implementation of '{}' for ", name), span)),
                    rhs: Box::new(mk_call("__kind", vec![mk_id("self", span)], span)),
                },
                span,
            };
            body.push(Stmt::Expr(mk_call("panic", vec![msg], span)));
            self.ufcs.insert(name.clone());
            new_fns.push(FnDecl { name, tparams: Vec::new(), bounds: Vec::new(), params, ret: None, body, span, uses: None });
        }
        for f in new_fns {
            p.items.push(Item::Fn(f));
        }
    }

    fn is_method_name(&self, n: &str) -> bool {
        if self.fields.contains(n) && !self.ufcs.contains(n) {
            return false;
        }
        self.ufcs.contains(n) || self.fn_names.contains(n) || crate::interp::BUILTINS.contains(&n)
    }

    fn fail(&mut self, span: Span, msg: String) {
        if self.err.is_none() {
            self.err = Some(ParseError { msg, line: span.line, col: span.col });
        }
    }

    fn block(&mut self, b: &mut Block, scope: &HashSet<String>) {
        let old = std::mem::take(b);
        let mut out: Vec<Stmt> = Vec::with_capacity(old.len());
        for mut s in old {
            let mut pre: Vec<Stmt> = Vec::new();
            self.stmt(&mut s, scope, &mut pre);
            out.extend(pre);
            out.push(s);
        }
        *b = out;
    }

    fn stmt(&mut self, s: &mut Stmt, scope: &HashSet<String>, pre: &mut Vec<Stmt>) {
        match s {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => self.expr(value, scope, pre),
            Stmt::Return { value: Some(v), .. } => self.expr(v, scope, pre),
            Stmt::AssignIndex { indices, value, .. } => {
                for i in indices.iter_mut() {
                    self.expr(i, scope, pre);
                }
                self.expr(value, scope, pre);
            }
            Stmt::Expr(e) => self.expr(e, scope, pre),
            Stmt::While { cond, body, span } => {
                let mut cpre = Vec::new();
                self.expr(cond, scope, &mut cpre);
                if !cpre.is_empty() {
                    let sp = *span;
                    self.fail(sp, "'?' cannot be used in the condition of a loop; assign the value first, inside the loop".to_string());
                }
                self.block(body, scope);
            }
            Stmt::For { iter, body, .. } => {
                self.expr(iter, scope, pre);
                self.block(body, scope);
            }
            _ => {}
        }
    }

    fn expr(&mut self, e: &mut Expr, scope: &HashSet<String>, pre: &mut Vec<Stmt>) {
        let span = e.span;
        let mut replace: Option<ExprKind> = None;
        match &mut e.kind {
            ExprKind::Lambda { params, body } => {
                let pnames: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
                let mut inner = scope.clone();
                for p in &pnames {
                    inner.insert(p.clone());
                }
                let saved = self.in_fn;
                self.in_fn = true;
                self.block(body, &inner);
                self.in_fn = saved;
                let refs: Vec<&Stmt> = body.iter().collect();
                let bound: HashSet<String> = collect_names(&refs).into_iter().collect();
                let mut idents: Vec<String> = Vec::new();
                for st in body.iter() {
                    walk_stmt(
                        st,
                        &mut |x: &Expr| {
                            if let ExprKind::Ident(n) = &x.kind {
                                if !idents.contains(n) {
                                    idents.push(n.clone());
                                }
                            }
                        },
                        &mut |_: &Stmt| {},
                    );
                }
                let caps: Vec<String> = idents.into_iter().filter(|n| scope.contains(n) && !pnames.contains(n) && !bound.contains(n)).collect();
                self.n += 1;
                let name = format!("__lambda_{}", self.n);
                let mut fparams: Vec<Param> = caps.iter().map(|c| Param { name: c.clone(), ty: None, span }).collect();
                fparams.extend(params.iter().cloned());
                self.out.push(FnDecl { name: name.clone(), tparams: Vec::new(), bounds: Vec::new(), params: fparams, ret: None, body: body.clone(), span, uses: None });
                let fref = Expr { kind: ExprKind::Ident(name), span };
                replace = Some(if caps.is_empty() {
                    fref.kind
                } else {
                    let mut args = vec![fref];
                    for c in &caps {
                        args.push(Expr { kind: ExprKind::Ident(c.clone()), span });
                    }
                    ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident("__bind".to_string()), span }), args }
                });
            }
            ExprKind::Record { name, fields } => {
                for (_, v) in fields.iter_mut() {
                    self.expr(v, scope, pre);
                }
                let decl = self.ctors.get(name.as_str()).cloned();
                match decl {
                    None => {
                        let m = format!("'{}' is not a type with named fields", name);
                        self.fail(span, m);
                    }
                    Some(order) => {
                        let mut ok = true;
                        for given in fields.iter() {
                            if !order.contains(&given.0) {
                                let m = format!("{} has no field '{}'", name, given.0);
                                self.fail(span, m);
                                ok = false;
                            }
                        }
                        for fname in &order {
                            let found = fields.iter().filter(|(n, _)| n == fname).count();
                            if found == 0 {
                                let m = format!("{} is missing the field '{}'", name, fname);
                                self.fail(span, m);
                                ok = false;
                            } else if found > 1 {
                                let m = format!("the field '{}' is given twice", fname);
                                self.fail(span, m);
                                ok = false;
                            }
                        }
                        if ok {
                            let mut args: Vec<Expr> = Vec::new();
                            for fname in &order {
                                args.push(fields.iter().find(|(n, _)| n == fname).unwrap().1.clone());
                            }
                            replace = Some(ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident(name.clone()), span }), args });
                        }
                    }
                }
            }
            ExprKind::Try(inner) => {
                self.expr(inner, scope, pre);
                if !self.in_fn {
                    self.fail(span, "'?' can only be used inside a function".to_string());
                } else {
                    self.tmp += 1;
                    let t = format!("__t{}", self.tmp);
                    let id = |n: &str| Expr { kind: ExprKind::Ident(n.to_string()), span };
                    pre.push(Stmt::Assign { name: t.clone(), value: (**inner).clone(), span });
                    let cond = Expr { kind: ExprKind::Call { callee: Box::new(id("__is_fail")), args: vec![id(&t)] }, span };
                    let ret = Stmt::Return { value: Some(id(&t)), span };
                    pre.push(Stmt::Expr(Expr { kind: ExprKind::If { cond: Box::new(cond), then: vec![ret], otherwise: None }, span }));
                    replace = Some(ExprKind::Call { callee: Box::new(id("__payload")), args: vec![id(&t)] });
                }
            }
            ExprKind::Interp(parts) => {
                for p in parts.iter_mut() {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x, scope, pre);
                    }
                }
            }
            ExprKind::List(xs) => {
                for x in xs.iter_mut() {
                    self.expr(x, scope, pre);
                }
            }
            ExprKind::Unary { expr, .. } => self.expr(expr, scope, pre),
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Pipe { lhs, rhs } => {
                self.expr(lhs, scope, pre);
                self.expr(rhs, scope, pre);
            }
            ExprKind::Call { callee, args } => {
                let ufcs_target = match &callee.kind {
                    ExprKind::Field { target, name } if self.is_method_name(name) => Some(((**target).clone(), name.clone())),
                    _ => None,
                };
                if let Some((t, n)) = ufcs_target {
                    *callee = Box::new(Expr { kind: ExprKind::Ident(n), span: callee.span });
                    args.insert(0, t);
                }
                self.expr(callee, scope, pre);
                for a in args.iter_mut() {
                    self.expr(a, scope, pre);
                }
            }
            ExprKind::Index { target, index } => {
                self.expr(target, scope, pre);
                self.expr(index, scope, pre);
            }
            ExprKind::Field { target, .. } => self.expr(target, scope, pre),
            ExprKind::If { cond, then, otherwise } => {
                self.expr(cond, scope, pre);
                self.block(then, scope);
                if let Some(o) = otherwise {
                    self.block(o, scope);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee, scope, pre);
                for a in arms.iter_mut() {
                    self.block(&mut a.body, scope);
                }
            }
            _ => {}
        }
        if let Some(k) = replace {
            e.kind = k;
        }
    }
}
