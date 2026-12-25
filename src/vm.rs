use crate::ast::*;
use crate::interp::{binary, builtin, list, neg_value, rt, type_name, Host, RtError, Signal, Value, BUILTINS, R};
use crate::interp::{index_value, loop_items, set_path};
use crate::native::{Native, NTy, BAIL};
use crate::types::walk_stmt;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const MAX_DEPTH: usize = 10_000;

const B_LEN: usize = 6;
const B_ABS: usize = 14;
const B_MIN: usize = 15;
const B_MAX: usize = 16;
const B_SQRT: usize = 17;
const B_IDIV: usize = 22;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Loc {
    Local(usize),
    Global(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Op {
    PushInt(i64),
    PushBool(bool),
    PushUnit,
    Const(usize),
    Pop,
    LoadLocal(usize),
    LoadLocalChk(usize, usize),
    LoadGlobal(usize, usize),
    StoreLocal(usize),
    LoadRef(usize),
    StoreLoc(Loc),
    MakeList(usize),
    Neg,
    Not,
    CheckBool,
    Bin(BinOp),
    BinImm(BinOp, i64),
    Jump(usize),
    JumpIfFalse(usize),
    AndJump(usize),
    OrJump(usize),
    Call(usize),
    CallPipe(usize),
    CallFn(usize, usize),
    CallBuiltin(usize, usize),
    Index,
    Field(usize),
    Concat(usize),
    Return,
    Fail(usize),
    IterInit(usize),
    ForNext(usize),
    TestPat(usize),
    RestoreArm(usize),
    NoMatch(Loc),
    NativeLoop(usize),
    LoopEnter,
    LoopExit,
    SetIndex(Loc, usize, usize),
    Break(usize),
    Continue(usize),
}

#[derive(Clone, Debug)]
pub enum Ref {
    Global(usize, Box<Ref>),
    Fn(usize),
    Builtin(String),
    Ctor(String, bool),
    Undefined(String),
}

#[derive(Clone, Debug)]
pub enum CPat {
    Wild,
    Bind(Loc),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Ctor(String, Vec<CPat>),
    Or(Vec<CPat>),
}

#[derive(Clone, Debug)]
pub struct ArmInfo {
    pub scrut: Loc,
    pub pat: CPat,
    pub binds: Vec<(Loc, Loc)>,
    pub fail: usize,
}

#[derive(Clone, Debug)]
pub struct ForInfo {
    pub iter: Loc,
    pub idx: Loc,
    pub var: Loc,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct Region {
    pub id: usize,
    pub stmt: Stmt,
    pub names: Vec<String>,
    pub slots: Vec<usize>,
    pub end: usize,
}

#[derive(Debug)]
pub struct Func {
    pub name: String,
    pub nparams: usize,
    pub nlocals: usize,
    pub code: Vec<Op>,
    pub spans: Vec<Span>,
    pub consts: Vec<Value>,
    pub refs: Vec<Ref>,
    pub arms: Vec<ArmInfo>,
    pub fors: Vec<ForInfo>,
    pub regions: Vec<Region>,
}

pub struct VmProgram {
    pub funcs: Vec<Rc<Func>>,
    pub main: Rc<Func>,
    pub fn_index: HashMap<String, usize>,
    pub ctor_fields: HashMap<String, Vec<String>>,
    pub nglobals: usize,
}

struct Ctx {
    fns: HashMap<String, usize>,
    globals: HashMap<String, usize>,
    ctors: HashMap<String, usize>,
    nglobals: usize,
    nregions: usize,
}

struct Fc<'a> {
    ctx: &'a mut Ctx,
    name: String,
    in_fn: bool,
    locals: HashMap<String, usize>,
    params: HashSet<String>,
    nlocals: usize,
    code: Vec<Op>,
    spans: Vec<Span>,
    consts: Vec<Value>,
    refs: Vec<Ref>,
    arms: Vec<ArmInfo>,
    fors: Vec<ForInfo>,
    regions: Vec<Region>,
    loops: Vec<LoopCtx>,
}

struct LoopCtx {
    breaks: Vec<usize>,
    cont: usize,
}

fn pat_binds(p: &Pattern, out: &mut Vec<String>) {
    match &p.kind {
        PatKind::Bind(n) => {
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        PatKind::Ctor(_, subs) => {
            for s in subs {
                pat_binds(s, out);
            }
        }
        PatKind::Or(alts) => {
            for a in alts {
                pat_binds(a, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_names(stmts: &[&Stmt]) -> Vec<String> {
    let mut from_pats: Vec<String> = Vec::new();
    let mut from_stmts: Vec<String> = Vec::new();
    for s in stmts {
        walk_stmt(
            s,
            &mut |e: &Expr| {
                if let ExprKind::Match { arms, .. } = &e.kind {
                    for arm in arms {
                        pat_binds(&arm.pat, &mut from_pats);
                    }
                }
            },
            &mut |st: &Stmt| match st {
                Stmt::Let { name, .. } | Stmt::Assign { name, .. } | Stmt::AssignIndex { name, .. } => from_stmts.push(name.clone()),
                Stmt::For { var, .. } => from_stmts.push(var.clone()),
                _ => {}
            },
        );
    }
    let mut out: Vec<String> = Vec::new();
    for n in from_stmts.into_iter().chain(from_pats) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

impl<'a> Fc<'a> {
    fn emit(&mut self, op: Op, span: Span) -> usize {
        self.code.push(op);
        self.spans.push(span);
        self.code.len() - 1
    }

    fn here(&self) -> usize {
        self.code.len()
    }

    fn patch(&mut self, at: usize, target: usize) {
        self.code[at] = match self.code[at] {
            Op::Jump(_) => Op::Jump(target),
            Op::JumpIfFalse(_) => Op::JumpIfFalse(target),
            Op::AndJump(_) => Op::AndJump(target),
            Op::OrJump(_) => Op::OrJump(target),
            Op::Break(_) => Op::Break(target),
            other => other,
        };
    }

    fn konst(&mut self, v: Value) -> usize {
        self.consts.push(v);
        self.consts.len() - 1
    }

    fn add_ref(&mut self, r: Ref) -> usize {
        self.refs.push(r);
        self.refs.len() - 1
    }

    fn hidden(&mut self) -> Loc {
        if self.in_fn {
            self.nlocals += 1;
            Loc::Local(self.nlocals - 1)
        } else {
            self.ctx.nglobals += 1;
            Loc::Global(self.ctx.nglobals - 1)
        }
    }

    fn var_loc(&self, name: &str) -> Loc {
        if self.in_fn {
            Loc::Local(self.locals[name])
        } else {
            Loc::Global(self.ctx.globals[name])
        }
    }

    fn base_ref(&self, name: &str) -> Ref {
        if let Some(i) = self.ctx.fns.get(name) {
            Ref::Fn(*i)
        } else if BUILTINS.contains(&name) {
            Ref::Builtin(name.to_string())
        } else if let Some(n) = self.ctx.ctors.get(name) {
            Ref::Ctor(name.to_string(), *n > 0)
        } else {
            Ref::Undefined(name.to_string())
        }
    }

    fn ref_for(&self, name: &str) -> Ref {
        let base = self.base_ref(name);
        match self.ctx.globals.get(name) {
            Some(g) => Ref::Global(*g, Box::new(base)),
            None => base,
        }
    }

    fn is_plain_global_free(&self, name: &str) -> bool {
        !(self.in_fn && self.locals.contains_key(name)) && !self.ctx.globals.contains_key(name)
    }

    fn load_name(&mut self, n: &str, span: Span) {
        if self.in_fn && self.locals.contains_key(n) {
            let slot = self.locals[n];
            if self.params.contains(n) {
                self.emit(Op::LoadLocal(slot), span);
            } else {
                let r = self.ref_for(n);
                let ri = self.add_ref(r);
                self.emit(Op::LoadLocalChk(slot, ri), span);
            }
        } else {
            let r = self.ref_for(n);
            let ri = self.add_ref(r);
            match self.ctx.globals.get(n).copied() {
                Some(g) => self.emit(Op::LoadGlobal(g, ri), span),
                None => self.emit(Op::LoadRef(ri), span),
            };
        }
    }

    fn store(&mut self, loc: Loc, span: Span) {
        match loc {
            Loc::Local(i) => self.emit(Op::StoreLocal(i), span),
            g => self.emit(Op::StoreLoc(g), span),
        };
    }

    fn block(&mut self, b: &Block, want: bool, span: Span) {
        if b.is_empty() {
            if want {
                self.emit(Op::PushUnit, span);
            }
            return;
        }
        let n = b.len();
        for (i, s) in b.iter().enumerate() {
            self.stmt(s, want && i + 1 == n);
        }
    }

    fn stmt(&mut self, s: &Stmt, want: bool) {
        match s {
            Stmt::Let { name, value, span, .. } | Stmt::Assign { name, value, span } => {
                self.expr(value);
                let loc = self.var_loc(name);
                self.store(loc, *span);
                if want {
                    self.emit(Op::PushUnit, *span);
                }
            }
            Stmt::Return { value, span } => {
                if self.in_fn {
                    match value {
                        Some(e) => self.expr(e),
                        None => {
                            self.emit(Op::PushUnit, *span);
                        }
                    }
                    self.emit(Op::Return, *span);
                } else {
                    if let Some(e) = value {
                        self.expr(e);
                        self.emit(Op::Pop, *span);
                    }
                    let c = self.konst(Value::Str("'return' outside of a function".into()));
                    self.emit(Op::Fail(c), *span);
                }
            }
            Stmt::AssignIndex { name, indices, value, span } => {
                self.expr(value);
                for i in indices {
                    self.expr(i);
                }
                let r = self.ref_for(name);
                let ri = self.add_ref(r);
                let loc = self.var_loc(name);
                let sp = indices.first().map(|i| i.span).unwrap_or(*span);
                self.emit(Op::SetIndex(loc, indices.len(), ri), sp);
                if want {
                    self.emit(Op::PushUnit, *span);
                }
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                match self.loops.last() {
                    Some(l) => {
                        if matches!(s, Stmt::Break { .. }) {
                            let at = self.emit(Op::Break(0), *span);
                            self.loops.last_mut().unwrap().breaks.push(at);
                        } else {
                            let t = l.cont;
                            self.emit(Op::Continue(t), *span);
                        }
                    }
                    None => {
                        let c = self.konst(Value::Str("'break' or 'continue' outside of a loop".into()));
                        self.emit(Op::Fail(c), *span);
                    }
                }
                if want {
                    self.emit(Op::PushUnit, *span);
                }
            }
            Stmt::While { cond, body, span } => {
                self.emit(Op::LoopEnter, *span);
                let top = self.here();
                self.expr(cond);
                let j = self.emit(Op::JumpIfFalse(0), cond.span);
                self.loops.push(LoopCtx { breaks: Vec::new(), cont: top });
                self.block(body, false, *span);
                let ctx = self.loops.pop().unwrap();
                self.emit(Op::Jump(top), *span);
                let end = self.here();
                self.patch(j, end);
                for b in ctx.breaks {
                    self.patch(b, end);
                }
                self.emit(Op::LoopExit, *span);
                if want {
                    self.emit(Op::PushUnit, *span);
                }
            }
            Stmt::For { var, iter, body, span } => {
                self.expr(iter);
                let info = ForInfo { iter: self.hidden(), idx: self.hidden(), var: self.var_loc(var), end: 0 };
                let fi = self.fors.len();
                self.fors.push(info);
                self.emit(Op::IterInit(fi), iter.span);
                self.emit(Op::LoopEnter, *span);
                let top = self.here();
                self.emit(Op::ForNext(fi), *span);
                self.loops.push(LoopCtx { breaks: Vec::new(), cont: top });
                self.block(body, false, *span);
                let ctx = self.loops.pop().unwrap();
                self.emit(Op::Jump(top), *span);
                let end = self.here();
                self.fors[fi].end = end;
                for b in ctx.breaks {
                    self.patch(b, end);
                }
                self.emit(Op::LoopExit, *span);
                if want {
                    self.emit(Op::PushUnit, *span);
                }
            }
            Stmt::Expr(e) => self.expr_w(e, want),
        }
    }

    fn expr(&mut self, e: &Expr) {
        self.expr_w(e, true);
    }

    fn expr_w(&mut self, e: &Expr, want: bool) {
        let span = e.span;
        match &e.kind {
            ExprKind::If { cond, then, otherwise } => {
                self.expr(cond);
                let jf = self.emit(Op::JumpIfFalse(0), cond.span);
                self.block(then, want, span);
                if otherwise.is_some() || want {
                    let je = self.emit(Op::Jump(0), span);
                    let else_at = self.here();
                    self.patch(jf, else_at);
                    match otherwise {
                        Some(o) => self.block(o, want, span),
                        None => {
                            if want {
                                self.emit(Op::PushUnit, span);
                            }
                        }
                    }
                    let end = self.here();
                    self.patch(je, end);
                } else {
                    let end = self.here();
                    self.patch(jf, end);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                let sloc = self.hidden();
                self.store(sloc, span);
                let mut ends = Vec::new();
                for arm in arms {
                    let mut names = Vec::new();
                    pat_binds(&arm.pat, &mut names);
                    let mut binds = Vec::new();
                    for n in &names {
                        let target = self.var_loc(n);
                        let save = self.hidden();
                        binds.push((target, save));
                    }
                    let pat = self.cpat(&arm.pat);
                    let ai = self.arms.len();
                    self.arms.push(ArmInfo { scrut: sloc, pat, binds, fail: 0 });
                    self.emit(Op::TestPat(ai), arm.pat.span);
                    self.block(&arm.body, want, span);
                    self.emit(Op::RestoreArm(ai), span);
                    ends.push(self.emit(Op::Jump(0), span));
                    let next = self.here();
                    self.arms[ai].fail = next;
                }
                self.emit(Op::NoMatch(sloc), span);
                let end = self.here();
                for j in ends {
                    self.patch(j, end);
                }
            }
            _ => {
                self.expr_plain(e);
                if !want {
                    self.emit(Op::Pop, span);
                }
            }
        }
    }

    fn cpat(&self, p: &Pattern) -> CPat {
        match &p.kind {
            PatKind::Wild => CPat::Wild,
            PatKind::Bind(n) => CPat::Bind(self.var_loc(n)),
            PatKind::Int(i) => CPat::Int(*i),
            PatKind::Float(f) => CPat::Float(*f),
            PatKind::Str(s) => CPat::Str(s.clone()),
            PatKind::Bool(b) => CPat::Bool(*b),
            PatKind::Ctor(n, subs) => CPat::Ctor(n.clone(), subs.iter().map(|s| self.cpat(s)).collect()),
            PatKind::Or(alts) => CPat::Or(alts.iter().map(|s| self.cpat(s)).collect()),
        }
    }

    fn expr_plain(&mut self, e: &Expr) {
        let span = e.span;
        match &e.kind {
            ExprKind::Lambda { .. } | ExprKind::Record { .. } | ExprKind::Try(_) => {
                let c = self.konst(Value::Str("internal error: a construct was not lowered".into()));
                self.emit(Op::Fail(c), span);
            }
            ExprKind::Int(v) => {
                self.emit(Op::PushInt(*v), span);
            }
            ExprKind::Float(v) => {
                let c = self.konst(Value::Float(*v));
                self.emit(Op::Const(c), span);
            }
            ExprKind::Str(s) => {
                let c = self.konst(Value::Str(s.clone()));
                self.emit(Op::Const(c), span);
            }
            ExprKind::Bool(b) => {
                self.emit(Op::PushBool(*b), span);
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(t) => {
                            let c = self.konst(Value::Str(t.clone()));
                            self.emit(Op::Const(c), span);
                        }
                        InterpPart::Expr(x) => self.expr(x),
                    }
                }
                self.emit(Op::Concat(parts.len()), span);
            }
            ExprKind::Ident(n) => self.load_name(n, span),
            ExprKind::List(xs) => {
                for x in xs {
                    self.expr(x);
                }
                self.emit(Op::MakeList(xs.len()), span);
            }
            ExprKind::Unary { op, expr } => {
                self.expr(expr);
                match op {
                    UnOp::Neg => self.emit(Op::Neg, span),
                    UnOp::Not => self.emit(Op::Not, span),
                };
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => {
                    self.expr(lhs);
                    let j = self.emit(Op::AndJump(0), lhs.span);
                    self.expr(rhs);
                    self.emit(Op::CheckBool, rhs.span);
                    let end = self.here();
                    self.patch(j, end);
                }
                BinOp::Or => {
                    self.expr(lhs);
                    let j = self.emit(Op::OrJump(0), lhs.span);
                    self.expr(rhs);
                    self.emit(Op::CheckBool, rhs.span);
                    let end = self.here();
                    self.patch(j, end);
                }
                _ => {
                    self.expr(lhs);
                    if let ExprKind::Int(v) = &rhs.kind {
                        self.emit(Op::BinImm(*op, *v), span);
                    } else {
                        self.expr(rhs);
                        self.emit(Op::Bin(*op), span);
                    }
                }
            },
            ExprKind::Pipe { lhs, rhs } => {
                self.expr(lhs);
                match &rhs.kind {
                    ExprKind::Call { callee, args } => {
                        self.expr(callee);
                        for a in args {
                            self.expr(a);
                        }
                        self.emit(Op::CallPipe(args.len()), rhs.span);
                    }
                    _ => {
                        self.expr(rhs);
                        self.emit(Op::CallPipe(0), rhs.span);
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Ident(n) = &callee.kind {
                    if self.is_plain_global_free(n) {
                        if let Some(fi) = self.ctx.fns.get(n.as_str()).copied() {
                            for a in args {
                                self.expr(a);
                            }
                            self.emit(Op::CallFn(fi, args.len()), span);
                            return;
                        }
                        if let Some(bi) = BUILTINS.iter().position(|b| b == n) {
                            for a in args {
                                self.expr(a);
                            }
                            self.emit(Op::CallBuiltin(bi, args.len()), span);
                            return;
                        }
                    }
                }
                self.expr(callee);
                for a in args {
                    self.expr(a);
                }
                self.emit(Op::Call(args.len()), span);
            }
            ExprKind::Index { target, index } => {
                self.expr(target);
                self.expr(index);
                self.emit(Op::Index, index.span);
            }
            ExprKind::Field { target, name } => {
                self.expr(target);
                let c = self.konst(Value::Str(name.clone()));
                self.emit(Op::Field(c), span);
            }
            ExprKind::If { .. } | ExprKind::Match { .. } => self.expr_w(e, true),
        }
    }

    fn finish(self, name: String, nparams: usize) -> Func {
        Func {
            name,
            nparams,
            nlocals: self.nlocals,
            code: self.code,
            spans: self.spans,
            consts: self.consts,
            refs: self.refs,
            arms: self.arms,
            fors: self.fors,
            regions: self.regions,
        }
    }
}

fn new_fc<'a>(ctx: &'a mut Ctx, name: &str, in_fn: bool) -> Fc<'a> {
    Fc {
        ctx,
        name: name.to_string(),
        in_fn,
        locals: HashMap::new(),
        params: HashSet::new(),
        nlocals: 0,
        code: Vec::new(),
        spans: Vec::new(),
        consts: Vec::new(),
        refs: Vec::new(),
        arms: Vec::new(),
        fors: Vec::new(),
        regions: Vec::new(),
        loops: Vec::new(),
    }
}

fn region_candidate(s: &Stmt, fc: &Fc) -> Option<(Vec<String>, Vec<usize>)> {
    match s {
        Stmt::While { .. } => {}
        Stmt::For { .. } => {}
        _ => return None,
    }
    let mut names: Vec<String> = collect_names(&[s]);
    walk_stmt(
        s,
        &mut |e: &Expr| {
            if let ExprKind::Ident(n) = &e.kind {
                if !names.contains(n) {
                    names.push(n.clone());
                }
            }
        },
        &mut |_: &Stmt| {},
    );
    let mut out_names = Vec::new();
    let mut slots = Vec::new();
    for n in names {
        if let Some(g) = fc.ctx.globals.get(&n) {
            out_names.push(n);
            slots.push(*g);
        }
    }
    Some((out_names, slots))
}

pub fn compile(p: &Program) -> Result<VmProgram, RtError> {
    let mut ctx = Ctx { fns: HashMap::new(), globals: HashMap::new(), ctors: HashMap::new(), nglobals: 0, nregions: 0 };
    let mut ctor_fields: HashMap<String, Vec<String>> = HashMap::new();
    let mut decls: Vec<&FnDecl> = Vec::new();
    for item in &p.items {
        match item {
            Item::Type(t) => {
                for v in &t.variants {
                    if ctx.ctors.contains_key(&v.name) {
                        return Err(RtError {
                            msg: format!("constructor '{}' is defined twice", v.name),
                            line: v.span.line,
                            col: v.span.col,
                        });
                    }
                    ctx.ctors.insert(v.name.clone(), v.fields.len());
                    ctor_fields.insert(v.name.clone(), v.fields.iter().map(|f| f.name.clone()).collect());
                }
            }
            Item::Fn(f) => {
                if ctx.fns.contains_key(&f.name) {
                    return Err(RtError {
                        msg: format!("function '{}' is defined twice", f.name),
                        line: f.span.line,
                        col: f.span.col,
                    });
                }
                ctx.fns.insert(f.name.clone(), decls.len());
                decls.push(f);
            }
            Item::Stmt(_) => {}
        }
    }
    let top: Vec<&Stmt> = p.items.iter().filter_map(|i| if let Item::Stmt(s) = i { Some(s) } else { None }).collect();
    for n in collect_names(&top) {
        let g = ctx.nglobals;
        ctx.nglobals += 1;
        ctx.globals.insert(n, g);
    }
    let mut funcs: Vec<Rc<Func>> = Vec::new();
    for f in &decls {
        let mut fc = new_fc(&mut ctx, &f.name, true);
        for (i, prm) in f.params.iter().enumerate() {
            fc.locals.insert(prm.name.clone(), i);
            fc.params.insert(prm.name.clone());
        }
        fc.nlocals = f.params.len();
        let body: Vec<&Stmt> = f.body.iter().collect();
        for n in collect_names(&body) {
            if !fc.locals.contains_key(&n) {
                let slot = fc.nlocals;
                fc.nlocals += 1;
                fc.locals.insert(n, slot);
            }
        }
        fc.block(&f.body, true, f.span);
        fc.emit(Op::Return, f.span);
        let name = fc.name.clone();
        funcs.push(Rc::new(fc.finish(name, f.params.len())));
    }
    let mut fc = new_fc(&mut ctx, "<main>", false);
    for s in &top {
        let region = region_candidate(s, &fc);
        if let Some((names, slots)) = region {
            let id = fc.ctx.nregions;
            fc.ctx.nregions += 1;
            let ri = fc.regions.len();
            fc.regions.push(Region { id, stmt: (*s).clone(), names, slots, end: 0 });
            fc.emit(Op::NativeLoop(ri), Span { line: 1, col: 1 });
            fc.stmt(s, false);
            fc.regions[ri].end = fc.here();
        } else {
            fc.stmt(s, false);
        }
    }
    let zero = Span { line: 1, col: 1 };
    fc.emit(Op::PushUnit, zero);
    fc.emit(Op::Return, zero);
    let main = Rc::new(fc.finish("<main>".to_string(), 0));
    let nglobals = ctx.nglobals;
    Ok(VmProgram { funcs, main, fn_index: ctx.fns, ctor_fields, nglobals })
}

struct Frame {
    func: Rc<Func>,
    ip: usize,
    base: usize,
    stack_base: usize,
    loops: Vec<usize>,
}

pub struct Vm {
    prog: Rc<VmProgram>,
    stack: Vec<Value>,
    locals: Vec<Option<Value>>,
    globals: Vec<Option<Value>>,
    frames: Vec<Frame>,
    capture: Option<String>,
    native: Option<Native>,
    native_src: Option<Program>,
}

fn match_cpat(p: &CPat, v: &Value, binds: &mut Vec<(Loc, Value)>) -> bool {
    match p {
        CPat::Wild => true,
        CPat::Bind(l) => {
            binds.push((*l, v.clone()));
            true
        }
        CPat::Int(i) => matches!(v, Value::Int(x) if x == i),
        CPat::Float(f) => matches!(v, Value::Float(x) if x == f),
        CPat::Str(s) => matches!(v, Value::Str(x) if x == s),
        CPat::Bool(b) => matches!(v, Value::Bool(x) if x == b),
        CPat::Ctor(n, subs) => match v {
            Value::Ctor { name, fields } if &**name == n.as_str() && fields.len() == subs.len() => {
                for (p, f) in subs.iter().zip(fields.iter()) {
                    if !match_cpat(p, f, binds) {
                        return false;
                    }
                }
                true
            }
            _ => false,
        },
        CPat::Or(alts) => {
            for a in alts {
                let mark = binds.len();
                if match_cpat(a, v, binds) {
                    return true;
                }
                binds.truncate(mark);
            }
            false
        }
    }
}

fn fast_bin(op: BinOp, l: &Value, r: &Value) -> Option<Result<Value, &'static str>> {
    match (l, r) {
        (Value::Int(a), Value::Int(b)) => {
            let (a, b) = (*a, *b);
            Some(match op {
                BinOp::Add => a.checked_add(b).map(Value::Int).ok_or("integer overflow"),
                BinOp::Sub => a.checked_sub(b).map(Value::Int).ok_or("integer overflow"),
                BinOp::Mul => a.checked_mul(b).map(Value::Int).ok_or("integer overflow"),
                BinOp::Lt => Ok(Value::Bool(a < b)),
                BinOp::Le => Ok(Value::Bool(a <= b)),
                BinOp::Gt => Ok(Value::Bool(a > b)),
                BinOp::Ge => Ok(Value::Bool(a >= b)),
                BinOp::Eq => Ok(Value::Bool(a == b)),
                BinOp::Ne => Ok(Value::Bool(a != b)),
                BinOp::Div => Ok(Value::Float(a as f64 / b as f64)),
                BinOp::Mod => {
                    if b == 0 {
                        return None;
                    }
                    a.checked_rem(b).map(Value::Int).ok_or("integer overflow")
                }
                _ => return None,
            })
        }
        (Value::Float(a), Value::Float(b)) => {
            let (a, b) = (*a, *b);
            Some(Ok(match op {
                BinOp::Add => Value::Float(a + b),
                BinOp::Sub => Value::Float(a - b),
                BinOp::Mul => Value::Float(a * b),
                BinOp::Div => Value::Float(a / b),
                BinOp::Lt => Value::Bool(a < b),
                BinOp::Le => Value::Bool(a <= b),
                BinOp::Gt => Value::Bool(a > b),
                BinOp::Ge => Value::Bool(a >= b),
                _ => return None,
            }))
        }
        _ => None,
    }
}

enum Called {
    Entered,
    Pushed,
}

impl Vm {
    fn get_loc(&self, l: Loc, base: usize) -> Option<Value> {
        match l {
            Loc::Local(i) => self.locals[base + i].clone(),
            Loc::Global(g) => self.globals[g].clone(),
        }
    }

    fn set_loc(&mut self, l: Loc, base: usize, v: Option<Value>) {
        match l {
            Loc::Local(i) => self.locals[base + i] = v,
            Loc::Global(g) => self.globals[g] = v,
        }
    }

    fn load_ref(&self, r: &Ref) -> Result<Value, String> {
        match r {
            Ref::Global(slot, fb) => match &self.globals[*slot] {
                Some(v) => Ok(v.clone()),
                None => self.load_ref(fb),
            },
            Ref::Fn(i) => Ok(Value::Func(Rc::from(self.prog.funcs[*i].name.as_str()))),
            Ref::Builtin(n) => Ok(Value::Builtin(n.clone())),
            Ref::Ctor(n, has) => Ok(if *has {
                Value::CtorFn(n.clone())
            } else {
                Value::Ctor { name: Rc::from(n.as_str()), fields: Rc::new(Vec::new()) }
            }),
            Ref::Undefined(n) => Err(n.clone()),
        }
    }

    fn push_frame(&mut self, fidx: usize, argc: usize, span: Span) -> R<()> {
        let f = self.prog.funcs[fidx].clone();
        if argc != f.nparams {
            return rt(span, format!("{} expects {} argument(s), got {}", f.name, f.nparams, argc));
        }
        if self.frames.len() > MAX_DEPTH {
            return rt(span, "recursion limit exceeded");
        }
        let base = self.locals.len();
        self.locals.resize(base + f.nlocals, None);
        let args_start = self.stack.len() - argc;
        for i in 0..argc {
            self.locals[base + i] = Some(std::mem::replace(&mut self.stack[args_start + i], Value::Unit));
        }
        self.stack.truncate(args_start);
        self.frames.push(Frame { func: f, ip: 0, base, stack_base: args_start, loops: Vec::new() });
        Ok(())
    }

    fn try_region(&mut self, func: &Func, ri: usize) -> R<Option<usize>> {
        if self.native.is_none() && self.native_src.is_none() {
            return Ok(None);
        }
        let info = &func.regions[ri];
        let n = info.slots.len();
        for slot in &info.slots {
            match &self.globals[*slot] {
                None | Some(Value::Int(_)) | Some(Value::Float(_)) | Some(Value::Bool(_)) | Some(Value::List(_)) => {}
                Some(_) => return Ok(None),
            }
        }
        if !self.ensure_native() {
            return Ok(None);
        }
        let nat = self.native.as_mut().unwrap();
        let mut tys: Vec<Option<NTy>> = Vec::with_capacity(n);
        let mut buf = vec![0u64; n * 2];
        for (i, slot) in info.slots.iter().enumerate() {
            match &self.globals[*slot] {
                None => tys.push(None),
                Some(Value::Int(x)) => {
                    tys.push(Some(NTy::Int));
                    buf[2 * i] = *x as u64;
                }
                Some(Value::Float(x)) => {
                    tys.push(Some(NTy::Float));
                    buf[2 * i] = x.to_bits();
                }
                Some(Value::Bool(b)) => {
                    tys.push(Some(NTy::Bool));
                    buf[2 * i] = *b as u64;
                }
                Some(Value::List(xs)) => match nat.view_of(xs) {
                    Some((t, ptr)) => {
                        tys.push(Some(t));
                        buf[2 * i] = ptr;
                    }
                    None => return Ok(None),
                },
                Some(_) => return Ok(None),
            }
        }
        let entry = match nat.region(info.id, &info.stmt, &info.names, &tys) {
            Some(e) => e,
            None => return Ok(None),
        };
        let res = nat.call_region(&entry, &mut buf);
        let out = nat.take_output();
        if matches!(&res, Err(t) if t.msg == BAIL) {
            nat.give_up_region(info.id);
            nat.finish();
            return Ok(None);
        }
        let mut arrays: Vec<(usize, Value)> = Vec::new();
        if res.is_ok() {
            for (i, t) in entry.out.iter().enumerate() {
                if let Some(t) = t.filter(|t| t.is_arr()) {
                    let unchanged = matches!(&self.globals[info.slots[i]], Some(Value::List(xs)) if nat.view_of(xs).map_or(false, |x| x.1 == buf[2 * i]));
                    if buf[2 * i + 1] != 0 && !unchanged {
                        arrays.push((info.slots[i], Value::List(Rc::new(nat.read_array(buf[2 * i], t)))));
                    }
                }
            }
        }
        nat.finish();
        if !out.is_empty() {
            self.emit_out(&String::from_utf8_lossy(&out));
        }
        match res {
            Ok(()) => {
                for (slot, value) in arrays {
                    self.globals[slot] = Some(value);
                }
                for (i, slot) in info.slots.iter().enumerate() {
                    if buf[2 * i + 1] == 0 {
                        continue;
                    }
                    if let Some(t) = entry.out[i] {
                        self.globals[*slot] = Some(match t {
                            NTy::Int => Value::Int(buf[2 * i] as i64),
                            NTy::Float => Value::Float(f64::from_bits(buf[2 * i])),
                            NTy::Bool => Value::Bool(buf[2 * i] & 1 == 1),
                            _ => continue,
                        });
                    }
                }
                Ok(Some(info.end))
            }
            Err(t) => rt(t.span, t.msg),
        }
    }

    fn ensure_native(&mut self) -> bool {
        if self.native.is_none() {
            if let Some(p) = self.native_src.take() {
                self.native = make_native(&p);
                let direct = self.capture.is_none();
                if let Some(n) = self.native.as_mut() {
                    n.set_direct(direct);
                }
            }
        }
        self.native.is_some()
    }

    fn try_native(&mut self, fidx: usize, argc: usize, span: Span) -> R<bool> {
        let _ = span;
        if self.native.is_none() && self.native_src.is_none() {
            return Ok(false);
        }
        let prog = self.prog.clone();
        let f = &prog.funcs[fidx];
        if argc != f.nparams || self.frames.len() > MAX_DEPTH || argc > 16 {
            return Ok(false);
        }
        let start = self.stack.len() - argc;
        let mut simple = true;
        for v in &self.stack[start..] {
            match v {
                Value::Int(_) | Value::Float(_) | Value::Bool(_) => {}
                Value::List(_) => simple = false,
                _ => return Ok(false),
            }
        }
        let name: &str = &f.name;
        if !self.ensure_native() {
            return Ok(false);
        }
        let nat = self.native.as_mut().unwrap();
        let mut tys = [NTy::Int; 16];
        let mut bits = [0u64; 16];
        for (i, v) in self.stack[start..].iter().enumerate() {
            match v {
                Value::Int(x) => {
                    tys[i] = NTy::Int;
                    bits[i] = *x as u64;
                }
                Value::Float(x) => {
                    tys[i] = NTy::Float;
                    bits[i] = x.to_bits();
                }
                Value::Bool(b) => {
                    tys[i] = NTy::Bool;
                    bits[i] = *b as u64;
                }
                Value::List(xs) => match nat.view_of(xs) {
                    Some((t, ptr)) => {
                        tys[i] = t;
                        bits[i] = ptr;
                    }
                    None => return Ok(false),
                },
                _ => return Ok(false),
            }
        }
        let _ = simple;
        let entry = match nat.entry_fast(fidx, name, &tys[..argc]) {
            Some(e) => e,
            None => return Ok(false),
        };
        nat.set_depth(self.frames.len() as i64);
        let res = nat.call(entry, &bits[..argc]);
        let out = nat.take_output();
        if matches!(&res, Err(t) if t.msg == BAIL) {
            nat.give_up(fidx);
            nat.finish();
            return Ok(false);
        }
        let array = match &res {
            Ok(r) if entry.ret.is_arr() => Some(Value::List(Rc::new(nat.read_array(*r, entry.ret)))),
            _ => None,
        };
        nat.finish();
        if !out.is_empty() {
            self.emit_out(&String::from_utf8_lossy(&out));
        }
        match res {
            Ok(r) => {
                self.stack.truncate(start);
                if let Some(a) = array {
                    self.stack.push(a);
                    return Ok(true);
                }
                self.stack.push(match entry.ret {
                    NTy::Float => Value::Float(f64::from_bits(r)),
                    NTy::Bool => Value::Bool(r & 1 == 1),
                    _ => Value::Int(r as i64),
                });
                Ok(true)
            }
            Err(t) => rt(t.span, t.msg),
        }
    }

    fn call_with(&mut self, callee: Value, argc: usize, span: Span) -> R<Called> {
        match callee {
            Value::Func(name) => {
                let idx = *self.prog.fn_index.get(&*name).unwrap();
                if self.try_native(idx, argc, span)? {
                    return Ok(Called::Pushed);
                }
                self.push_frame(idx, argc, span)?;
                Ok(Called::Entered)
            }
            Value::Closure { func, bound } => {
                let at = self.stack.len() - argc;
                self.stack.splice(at..at, bound.iter().cloned());
                self.call_with(Value::Func(func), argc + bound.len(), span)
            }
            Value::Builtin(name) => {
                let at = self.stack.len() - argc;
                let args = self.stack.split_off(at);
                let v = builtin(self, &name, args, span)?;
                self.stack.push(v);
                Ok(Called::Pushed)
            }
            Value::CtorFn(name) => {
                let want = self.prog.ctor_fields.get(&name).map(|f| f.len()).unwrap_or(0);
                if argc != want {
                    return rt(span, format!("{} expects {} field(s), got {}", name, want, argc));
                }
                let at = self.stack.len() - argc;
                let fields = self.stack.split_off(at);
                self.stack.push(Value::Ctor { name: Rc::from(name.as_str()), fields: Rc::new(fields) });
                Ok(Called::Pushed)
            }
            other => rt(span, format!("cannot call a value of type {}", type_name(&other))),
        }
    }

    fn call_nested(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value> {
        let argc = args.len();
        let depth = self.frames.len();
        self.stack.extend(args);
        if let Called::Entered = self.call_with(f, argc, span)? {
            self.run_loop(depth)?;
        }
        Ok(self.stack.pop().unwrap())
    }

    fn run_loop(&mut self, stop_depth: usize) -> R<()> {
        'outer: loop {
        let func = self.frames.last().unwrap().func.clone();
        let code: &[Op] = &func.code;
        let spans: &[Span] = &func.spans;
        let mut ip = self.frames.last().unwrap().ip;
        let base = self.frames.last().unwrap().base;
        loop {
            let op = code[ip];
            let span = spans[ip];
            ip += 1;
            match op {
                Op::PushInt(v) => self.stack.push(Value::Int(v)),
                Op::PushBool(b) => self.stack.push(Value::Bool(b)),
                Op::PushUnit => self.stack.push(Value::Unit),
                Op::Const(c) => self.stack.push(func.consts[c].clone()),
                Op::Pop => {
                    self.stack.pop();
                }
                Op::LoadLocal(s) => match &self.locals[base + s] {
                    Some(v) => {
                        let v = v.clone();
                        self.stack.push(v)
                    }
                    None => return rt(span, "undefined name"),
                },
                Op::LoadLocalChk(s, r) => {
                    if let Some(v) = &self.locals[base + s] {
                        let v = v.clone();
                        self.stack.push(v);
                    } else {
                        match self.load_ref(&func.refs[r]) {
                            Ok(v) => self.stack.push(v),
                            Err(n) => return rt(span, format!("undefined name '{}'", n)),
                        }
                    }
                }
                Op::LoadGlobal(g, r) => {
                    if let Some(v) = &self.globals[g] {
                        let v = v.clone();
                        self.stack.push(v);
                    } else {
                        match self.load_ref(&func.refs[r]) {
                            Ok(v) => self.stack.push(v),
                            Err(n) => return rt(span, format!("undefined name '{}'", n)),
                        }
                    }
                }
                Op::StoreLocal(s) => {
                    let v = self.stack.pop().unwrap();
                    self.locals[base + s] = Some(v);
                }
                Op::LoadRef(r) => match self.load_ref(&func.refs[r]) {
                    Ok(v) => self.stack.push(v),
                    Err(n) => return rt(span, format!("undefined name '{}'", n)),
                },
                Op::StoreLoc(l) => {
                    let v = self.stack.pop().unwrap();
                    self.set_loc(l, base, Some(v));
                }
                Op::MakeList(n) => {
                    let at = self.stack.len() - n;
                    let items = self.stack.split_off(at);
                    self.stack.push(list(items));
                }
                Op::Neg => {
                    let v = self.stack.pop().unwrap();
                    let r = neg_value(v, span)?;
                    self.stack.push(r);
                }
                Op::Not => match self.stack.pop().unwrap() {
                    Value::Bool(b) => self.stack.push(Value::Bool(!b)),
                    other => return rt(span, format!("'not' expects bool, found {}", type_name(&other))),
                },
                Op::CheckBool => {
                    let ok = matches!(self.stack.last(), Some(Value::Bool(_)));
                    if !ok {
                        let t = type_name(self.stack.last().unwrap());
                        return rt(span, format!("expected bool, found {}", t));
                    }
                }
                Op::Bin(bop) => {
                    let r = self.stack.pop().unwrap();
                    let l = self.stack.pop().unwrap();
                    let fast = fast_bin(bop, &l, &r);
                    let v = match fast {
                        Some(Ok(v)) => v,
                        Some(Err(m)) => return rt(span, m),
                        None => binary(bop, l, r, span)?,
                    };
                    self.stack.push(v);
                }
                Op::BinImm(bop, imm) => {
                    let l = self.stack.pop().unwrap();
                    let r = Value::Int(imm);
                    let v = match fast_bin(bop, &l, &r) {
                        Some(Ok(v)) => v,
                        Some(Err(m)) => return rt(span, m),
                        None => binary(bop, l, r, span)?,
                    };
                    self.stack.push(v);
                }
                Op::Jump(t) => ip = t,
                Op::SetIndex(loc, n, r) => {
                    let at = self.stack.len() - n;
                    let idx: Vec<Value> = self.stack.split_off(at);
                    let value = self.stack.pop().unwrap();
                    let taken = match loc {
                        Loc::Local(i) => self.locals[base + i].take(),
                        Loc::Global(g) => self.globals[g].take(),
                    };
                    let cur = match taken {
                        Some(v) => v,
                        None => match self.load_ref(&func.refs[r]) {
                            Ok(v) => v,
                            Err(nm) => return rt(span, format!("undefined name '{}'", nm)),
                        },
                    };
                    let spans = vec![span; n];
                    let new = set_path(cur, &idx, &spans, value, span)?;
                    self.set_loc(loc, base, Some(new));
                }
                Op::LoopEnter => {
                    let h = self.stack.len();
                    self.frames.last_mut().unwrap().loops.push(h);
                }
                Op::LoopExit => {
                    self.frames.last_mut().unwrap().loops.pop();
                }
                Op::Break(t) | Op::Continue(t) => {
                    let h = *self.frames.last().unwrap().loops.last().unwrap();
                    self.stack.truncate(h);
                    ip = t;
                }
                Op::NativeLoop(ri) => {
                    self.frames.last_mut().unwrap().ip = ip;
                    if let Some(end) = self.try_region(&func, ri)? {
                        ip = end;
                    }
                }
                Op::JumpIfFalse(t) => match self.stack.pop().unwrap() {
                    Value::Bool(true) => {}
                    Value::Bool(false) => ip = t,
                    other => return rt(span, format!("expected bool, found {}", type_name(&other))),
                },
                Op::AndJump(t) => match self.stack.pop().unwrap() {
                    Value::Bool(true) => {}
                    Value::Bool(false) => {
                        self.stack.push(Value::Bool(false));
                        ip = t;
                    }
                    other => return rt(span, format!("expected bool, found {}", type_name(&other))),
                },
                Op::OrJump(t) => match self.stack.pop().unwrap() {
                    Value::Bool(false) => {}
                    Value::Bool(true) => {
                        self.stack.push(Value::Bool(true));
                        ip = t;
                    }
                    other => return rt(span, format!("expected bool, found {}", type_name(&other))),
                },
                Op::Call(argc) => {
                    let at = self.stack.len() - argc - 1;
                    let callee = self.stack.remove(at);
                    self.frames.last_mut().unwrap().ip = ip;
                    if let Called::Entered = self.call_with(callee, argc, span)? {
                        continue 'outer;
                    }
                }
                Op::CallPipe(extra) => {
                    let at = self.stack.len() - extra;
                    let extras = self.stack.split_off(at);
                    let callee = self.stack.pop().unwrap();
                    self.stack.extend(extras);
                    // stack now holds: lhs, extra args (in order)
                    self.frames.last_mut().unwrap().ip = ip;
                    if let Called::Entered = self.call_with(callee, extra + 1, span)? {
                        continue 'outer;
                    }
                }
                Op::CallFn(fi, argc) => {
                    self.frames.last_mut().unwrap().ip = ip;
                    if !self.try_native(fi, argc, span)? {
                        self.push_frame(fi, argc, span)?;
                        continue 'outer;
                    }
                }
                Op::CallBuiltin(bi, argc) => {
                    if let Some(v) = self.fast_builtin(bi, argc) {
                        self.stack.push(v);
                    } else {
                        let at = self.stack.len() - argc;
                        let args = self.stack.split_off(at);
                        let v = builtin(self, BUILTINS[bi], args, span)?;
                        self.stack.push(v);
                    }
                }
                Op::Index => {
                    let i = self.stack.pop().unwrap();
                    let t = self.stack.pop().unwrap();
                    let v = index_value(t, i, span, span)?;
                    self.stack.push(v);
                }
                Op::Field(c) => {
                    let name = match &func.consts[c] {
                        Value::Str(s) => s.clone(),
                        _ => String::new(),
                    };
                    let t = self.stack.pop().unwrap();
                    match &t {
                        Value::Ctor { name: cname, fields } => {
                            let pos = self.prog.ctor_fields.get(&**cname).and_then(|fs| fs.iter().position(|f| *f == name));
                            match pos {
                                Some(p) => self.stack.push(fields[p].clone()),
                                None => return rt(span, format!("{} has no field '{}'", cname, name)),
                            }
                        }
                        other => return rt(span, format!("{} has no field '{}'", type_name(other), name)),
                    }
                }
                Op::Concat(n) => {
                    let start = self.stack.len() - n;
                    let mut s = String::new();
                    for v in &self.stack[start..] {
                        s.push_str(&v.display());
                    }
                    self.stack.truncate(start);
                    self.stack.push(Value::Str(s));
                }
                Op::Return => {
                    let v = self.stack.pop().unwrap_or(Value::Unit);
                    let fr = self.frames.pop().unwrap();
                    self.locals.truncate(fr.base);
                    self.stack.truncate(fr.stack_base);
                    self.stack.push(v);
                    if self.frames.len() == stop_depth {
                        return Ok(());
                    }
                    continue 'outer;
                }
                Op::Fail(c) => {
                    let msg = match &func.consts[c] {
                        Value::Str(s) => s.clone(),
                        _ => String::new(),
                    };
                    return rt(span, msg);
                }
                Op::IterInit(fi) => {
                    let v = self.stack.pop().unwrap();
                    let items = match loop_items(v) {
                        Ok(xs) => xs,
                        Err(other) => return rt(span, format!("cannot loop over {}", type_name(&other))),
                    };
                    let info = func.fors[fi].clone();
                    self.set_loc(info.iter, base, Some(Value::List(items)));
                    self.set_loc(info.idx, base, Some(Value::Int(0)));
                }
                Op::ForNext(fi) => {
                    let info = &func.fors[fi];
                    let (iter, idx) = (info.iter, info.idx);
                    let next = match (self.get_loc(iter, base), self.get_loc(idx, base)) {
                        (Some(Value::List(xs)), Some(Value::Int(k))) => {
                            if (k as usize) < xs.len() {
                                Some((xs[k as usize].clone(), k + 1))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    match next {
                        Some((item, k)) => {
                            self.set_loc(info.var, base, Some(item));
                            self.set_loc(idx, base, Some(Value::Int(k)));
                        }
                        None => ip = info.end,
                    }
                }
                Op::TestPat(ai) => {
                    let arm = &func.arms[ai];
                    let scrut = self.get_loc(arm.scrut, base).unwrap_or(Value::Unit);
                    let mut binds = Vec::new();
                    if match_cpat(&arm.pat, &scrut, &mut binds) {
                        for (target, save) in &arm.binds {
                            let old = self.get_loc(*target, base);
                            self.set_loc(*save, base, old);
                        }
                        for (loc, v) in binds {
                            self.set_loc(loc, base, Some(v));
                        }
                    } else {
                        ip = arm.fail;
                    }
                }
                Op::RestoreArm(ai) => {
                    let arm = &func.arms[ai];
                    for (target, save) in &arm.binds {
                        let old = self.get_loc(*save, base);
                        self.set_loc(*target, base, old);
                    }
                }
                Op::NoMatch(l) => {
                    let v = self.get_loc(l, base).unwrap_or(Value::Unit);
                    return rt(span, format!("no match arm matched {}", v.repr()));
                }
            }
        }
        }
    }

    fn fast_builtin(&mut self, bi: usize, argc: usize) -> Option<Value> {
        let n = self.stack.len();
        let result = match (bi, argc) {
            (B_LEN, 1) => match &self.stack[n - 1] {
                Value::List(xs) => Value::Int(xs.len() as i64),
                Value::Str(s) => Value::Int(s.chars().count() as i64),
                _ => return None,
            },
            (B_IDIV, 2) => match (&self.stack[n - 2], &self.stack[n - 1]) {
                (Value::Int(a), Value::Int(b)) if *b != 0 => Value::Int(a.checked_div(*b)?),
                _ => return None,
            },
            (B_ABS, 1) => match &self.stack[n - 1] {
                Value::Int(i) => Value::Int(i.checked_abs()?),
                Value::Float(f) => Value::Float(f.abs()),
                _ => return None,
            },
            (B_MIN, 2) => match (&self.stack[n - 2], &self.stack[n - 1]) {
                (Value::Int(a), Value::Int(b)) => Value::Int(if *b < *a { *b } else { *a }),
                _ => return None,
            },
            (B_MAX, 2) => match (&self.stack[n - 2], &self.stack[n - 1]) {
                (Value::Int(a), Value::Int(b)) => Value::Int(if *b > *a { *b } else { *a }),
                _ => return None,
            },
            (B_SQRT, 1) => match &self.stack[n - 1] {
                Value::Float(f) if *f >= 0.0 => Value::Float(f.sqrt()),
                Value::Int(i) if *i >= 0 => Value::Float((*i as f64).sqrt()),
                _ => return None,
            },
            _ => return None,
        };
        self.stack.truncate(n - argc);
        Some(result)
    }

    fn emit_out(&mut self, s: &str) {
        use std::io::Write;
        if let Some(buf) = &mut self.capture {
            buf.push_str(s);
        } else {
            let out = std::io::stdout();
            let mut lock = out.lock();
            let _ = lock.write_all(s.as_bytes());
            let _ = lock.flush();
        }
    }
}

impl Host for Vm {
    fn call(&mut self, f: Value, args: Vec<Value>, span: Span) -> R<Value> {
        self.call_nested(f, args, span)
    }
    fn emit(&mut self, s: &str) {
        self.emit_out(s)
    }
    fn field_pos(&self, ctor: &str, field: &str) -> Option<usize> {
        self.prog.ctor_fields.get(ctor).and_then(|fs| fs.iter().position(|f| f == field))
    }
}

pub fn run_program(program: &Program, capture: bool) -> (Result<(), RtError>, String) {
    run_program_with(program, capture, true)
}

pub fn make_native(program: &Program) -> Option<Native> {
    let top: Vec<&Stmt> = program.items.iter().filter_map(|i| if let Item::Stmt(s) = i { Some(s) } else { None }).collect();
    let globals: HashSet<String> = collect_names(&top).into_iter().collect();
    Native::new(program, globals)
}

pub fn run_program_with(program: &Program, capture: bool, native: bool) -> (Result<(), RtError>, String) {
    let (r, out, _) = run_program_stats(program, capture, native);
    (r, out)
}

pub fn run_program_stats(program: &Program, capture: bool, native: bool) -> (Result<(), RtError>, String, u64) {
    let prog = match compile(program) {
        Ok(p) => Rc::new(p),
        Err(e) => return (Err(e), String::new(), 0),
    };
    let mut vm = Vm {
        prog: prog.clone(),
        stack: Vec::with_capacity(256),
        locals: Vec::with_capacity(1024),
        globals: vec![None; prog.nglobals],
        frames: Vec::new(),
        capture: if capture { Some(String::new()) } else { None },
        native: None,
        native_src: if native { Some(program.clone()) } else { None },
    };
    vm.frames.push(Frame { func: prog.main.clone(), ip: 0, base: 0, stack_base: 0, loops: Vec::new() });
    let res = match vm.run_loop(0) {
        Ok(()) => Ok(()),
        Err(Signal::Fail(e)) => Err(e),
        Err(Signal::Return(_)) => Ok(()),
        Err(Signal::Break(sp)) | Err(Signal::Continue(sp)) => Err(RtError { msg: "'break' or 'continue' outside of a loop".into(), line: sp.line, col: sp.col }),
    };
    let out = vm.capture.take().unwrap_or_default();
    let calls = vm.native.as_ref().map(|n| n.calls).unwrap_or(0);
    (res, out, calls)
}

pub fn disasm(prog: &VmProgram) -> String {
    let mut out = String::new();
    let mut all: Vec<&Rc<Func>> = prog.funcs.iter().collect();
    all.push(&prog.main);
    for f in all {
        out.push_str(&format!("fn {}  params={} locals={}\n", f.name, f.nparams, f.nlocals));
        for (i, op) in f.code.iter().enumerate() {
            let note = match op {
                Op::Const(c) => format!("  ; {}", f.consts[*c].repr()),
                Op::Field(c) => format!("  ; .{}", f.consts[*c].display()),
                Op::Fail(c) => format!("  ; {}", f.consts[*c].display()),
                Op::LoadRef(r) | Op::LoadLocalChk(_, r) => format!("  ; {}", ref_desc(prog, &f.refs[*r])),
                Op::CallFn(fi, n) => format!("  ; {}({} args)", prog.funcs[*fi].name, n),
                Op::CallBuiltin(bi, n) => format!("  ; {}({} args)", BUILTINS[*bi], n),
                _ => String::new(),
            };
            out.push_str(&format!("  {:04}  {:<26}{}   [{}:{}]\n", i, format!("{:?}", op), note, f.spans[i].line, f.spans[i].col));
        }
        out.push('\n');
    }
    out
}

fn ref_desc(prog: &VmProgram, r: &Ref) -> String {
    match r {
        Ref::Global(g, fb) => format!("global#{} else {}", g, ref_desc(prog, fb)),
        Ref::Fn(i) => format!("fn {}", prog.funcs[*i].name),
        Ref::Builtin(n) => format!("builtin {}", n),
        Ref::Ctor(n, _) => format!("constructor {}", n),
        Ref::Undefined(n) => format!("undefined {}", n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::Interp;
    use crate::lexer::lex;
    use crate::parser::parse;

    type Outcome = (String, Option<String>);

    fn on_both(src: &str) -> (Outcome, Outcome) {
        let src = src.to_string();
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn(move || {
                let prog = parse(lex(&src).expect("lex")).expect("parse");
                let mut it = Interp::new(true);
                let r = it.run(&prog);
                let a = (it.take_output_any(), r.err().map(|e| e.msg));
                let (r, out) = run_program(&prog, true);
                let b = (out, r.err().map(|e| e.msg));
                (a, b)
            })
            .unwrap()
            .join()
            .unwrap()
    }

    fn same(name: &str, src: &str) {
        let (a, b) = on_both(src);
        assert_eq!(a, b, "engines disagree on `{}`\n--- program ---\n{}", name, src);
    }

    fn vm_out(src: &str) -> Outcome {
        on_both(src).1
    }

    const PROGRAMS: &[(&str, &str)] = &[
        ("print formats", "print(\"hi\", 1, 2.0, true)\nprint()\nwrite(\"a\")\nwrite(\"b\")\nprint([1, \"x\", 2.5])\n"),
        ("arithmetic", "print(1 + 2 * 3, 7 / 2, 7 % 3, idiv(7, 2), 1 + 2.5, -3 + 1, \"a\" + \"b\")\n"),
        ("broadcasting", "print([1, 2, 3] * 2, 10 - [1, 2], [1, 2] + [10, 20], -[1, 2])\n"),
        ("broadcast mismatch", "print([1, 2] + [1, 2, 3])\n"),
        ("pipes", "fn sq(x)\n    x * x\n\nfn even(x)\n    x % 2 == 0\n\nprint(range(1, 7) |> filter(even) |> map(sq) |> sum)\nprint([1, 2, 3] * 2 |> sum)\nprint(range(10, 0, -4))\n"),
        ("vertical pipeline", "r = [1, 2, 3]\n    |> map(abs)\n    |> sum\nprint(r)\n"),
        ("recursion", "fn fib(n)\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)\n\nprint(fib(20))\n"),
        ("deep recursion", "fn down(n)\n    if n == 0\n        return 0\n    down(n - 1)\n\nprint(down(5000))\n"),
        ("recursion limit", "fn f(n)\n    f(n + 1)\n\nf(0)\n"),
        ("adt and match", "type Shape = Circle(r) | Square(s) | Point\n\nfn area(s)\n    match s\n        Circle(r) => 3 * r * r\n        Square(x) => x * x\n        Point => 0\n\nprint(area(Square(3)), area(Circle(2)), area(Point))\nprint(Circle(2.0))\nprint(Point)\n"),
        ("match literals", "fn d(n)\n    match n\n        0 => \"zero\"\n        1 | 2 | 3 => \"small\"\n        _ => \"many\"\n\nprint(d(0), d(2), d(9))\n"),
        ("nested patterns", "type Opt = Some(v) | None\n\nfn f(o)\n    match o\n        Some(Some(x)) => x\n        Some(_) =>\n            y = 100\n            y + 1\n        None => 0\n\nprint(f(Some(Some(7))), f(Some(1)), f(None))\n"),
        ("field access", "type P = P(x, y)\np = P(1, 2)\nprint(p.y)\nprint(p.z)\n"),
        ("loops", "i = 0\nwhile i < 3\n    write(str(i))\n    i = i + 1\nprint()\nfor c in \"ab\"\n    write(c)\nprint()\nm = if i > 2\n    \"big\"\nelse\n    \"small\"\nprint(m)\n"),
        ("short circuit", "print(false and nope)\nprint(true or nope)\nprint(not true)\n"),
        ("strict bool", "if 1\n    print(1)\n"),
        ("hoisting", "print(later(2))\n\nfn later(x)\n    x + 1\n"),
        ("function scope", "x = 1\n\nfn f()\n    x = 5\n    x\n\nprint(f(), x)\ng = 10\n\nfn h()\n    g + 1\n\nprint(h())\n"),
        ("read global then shadow", "x = 1\n\nfn f()\n    y = x + 1\n    x = 10\n    y + x\n\nprint(f(), x)\n"),
        ("math builtins", "print(sqrt(16), pow(2, 10), min(3, 1), max([4, 9, 2]))\nprint(floor(2.7), ceil(2.1), round(2.5), abs(-4))\nprint(sort([3, 1, 2]), reverse([1, 2]), append([1], 2), len(\"hey\"))\nprint(int(\"42\") + 1, float(2), str(3) + \"!\")\n"),
        ("interpolation", "x = 3\nprint(\"x is {x}, double {x * 2}\")\nprint(\"{[1, 2] * 2}|\\{ok\\}\")\n"),
        ("pattern vars do not leak", "type T = A(v) | B\n\nr = 100\nmatch A(1)\n    A(r) => print(r)\n    B => print(0)\nprint(r)\n"),
        ("pattern var leak is an error", "type T = A(v)\n\nmatch A(1)\n    A(fresh) => print(fresh)\nprint(fresh)\n"),
        ("no arm matches", "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n\nprint(f(B))\n"),
        ("todo", "print(todo(\"parser\"))\n"),
        ("errors", "print(nope)\n"),
        ("index out of range", "xs = [1, 2]\nprint(xs[5])\n"),
        ("modulo by zero", "print(1 % 0)\n"),
        ("type error in plus", "print(1 + \"a\")\n"),
        ("arity", "fn f(x)\n    x\n\nf(1, 2)\n"),
        ("return at top level", "return 1\n"),
        ("assert", "assert(1 == 2, \"math broke\")\n"),
        ("overflow", "print(9223372036854775807 + 1)\n"),
        ("duplicate fn", "fn f()\n    1\n\nfn f()\n    2\n"),
        ("duplicate ctor", "type A = X | Y\ntype B = X | Z\n"),
        ("higher order", "fn apply_twice(f, x)\n    f(f(x))\n\nfn inc(n)\n    n + 1\n\nprint(apply_twice(inc, 5), apply_twice(sqrt, 16))\n"),
        ("function values", "f = abs\nprint(f(-3))\nprint(map([1, 2], str))\nprint(Circle)\ntype S = Circle(r)\nprint(map([1, 2], Circle))\n"),
        ("calling a non function", "x = 3\nx(1)\n"),
        ("for over non list", "for x in 5\n    print(x)\n"),
        ("while with early return", "fn find(xs, t)\n    i = 0\n    while i < len(xs)\n        if xs[i] == t\n            return i\n        i = i + 1\n    -1\n\nprint(find([5, 6, 7], 7), find([1], 9))\n"),
        ("nested if values", "fn sign(n)\n    if n < 0\n        \"neg\"\n    else if n == 0\n        \"zero\"\n    else\n        \"pos\"\n\nprint(sign(-1), sign(0), sign(4))\n"),
        ("match as a value", "type T = A | B\n\nx = match B\n    A => 10\n    B => 20\nprint(1 + x)\n"),
        ("global defined later falls back", "fn f()\n    g\n\nprint(f())\ng = 1\n"),
        ("shadow builtin by global", "sum = 5\nprint(sum)\nprint(len([1]))\n"),
        ("shadow builtin by fn", "fn max(a, b)\n    a\n\nprint(max(1, 2))\n"),
        ("equality", "print(1 == 1.0, [1, 2] == [1, 2], \"a\" == \"a\", [1] == [2], 1 != 2)\ntype T = A(x)\nprint(A(1) == A(1), A(1) == A(2))\n"),
        ("float printing", "print(1.0, 0.1 + 0.2, 1 / 3, 2.5 * 2, 1e3)\n"),
        ("collatz", "fn collatz(n)\n    steps = 0\n    x = n\n    while x != 1\n        if x % 2 == 0\n            x = idiv(x, 2)\n        else\n            x = 3 * x + 1\n        steps = steps + 1\n    steps\n\nprint(collatz(27))\n"),
        ("tree", "type Tree = Leaf | Node(left, val, right)\n\nfn insert(t, v)\n    match t\n        Leaf => Node(Leaf, v, Leaf)\n        Node(l, x, r) =>\n            if v < x\n                Node(insert(l, v), x, r)\n            else\n                Node(l, x, insert(r, v))\n\nfn total(t)\n    match t\n        Leaf => 0\n        Node(l, x, r) => total(l) + x + total(r)\n\nt = Leaf\nfor v in [5, 3, 8, 1, 4]\n    t = insert(t, v)\nprint(total(t))\n"),
    ];

    #[test]
    fn handwritten_programs_agree_with_the_interpreter() {
        for (name, src) in PROGRAMS {
            same(name, src);
        }
    }

    #[test]
    fn all_examples_agree_with_the_interpreter() {
        same("hello", include_str!("../examples/hello.bn"));
        same("fizzbuzz", include_str!("../examples/fizzbuzz.bn"));
        same("shapes", include_str!("../examples/shapes.bn"));
        same("pipeline", include_str!("../examples/pipeline.bn"));
        same("syntax_tour", include_str!("../examples/syntax_tour.bn"));
        same("trees_and_stats", include_str!("../examples/trees_and_stats.bn"));
    }

    #[test]
    fn builtin_indexes_used_by_the_fast_paths_are_right() {
        assert_eq!(BUILTINS[B_LEN], "len");
        assert_eq!(BUILTINS[B_ABS], "abs");
        assert_eq!(BUILTINS[B_MIN], "min");
        assert_eq!(BUILTINS[B_MAX], "max");
        assert_eq!(BUILTINS[B_SQRT], "sqrt");
        assert_eq!(BUILTINS[B_IDIV], "idiv");
    }

    #[test]
    fn fast_paths_fall_back_with_the_same_errors() {
        for src in [
            "print(idiv(1, 0))\n",
            "print(idiv(-9223372036854775807 - 1, -1))\n",
            "print(abs(-9223372036854775807 - 1))\n",
            "print(sqrt(-1))\n",
            "print(min(1, 2.5), max(2.5, 1), min(\"a\", \"b\"), abs(-2.5), sqrt(2), len(5))\n",
            "print(len([1, 2]), len(\"héllo\"), idiv(7, -2), min(3, 3), max(-1, -2))\n",
            "x = 5\nprint(x + 1, x < 7, x == 5, x % 3, x / 2, x - 10, x * 4)\n",
            "x = 2.5\nprint(x + 1, x < 7, x == 5, x % 2, x / 2)\n",
            "x = [1, 2]\nprint(x + 1, x * 2, x - 1)\n",
            "x = \"a\"\nprint(x + 1)\n",
            "x = 9223372036854775807\nprint(x + 1)\n",
            "x = 5\nprint(x % 0)\n",
        ] {
            same("fast path", src);
        }
    }

    #[test]
    fn known_outputs_on_the_vm() {
        assert_eq!(vm_out("print(1 + 2)\n"), ("3\n".to_string(), None));
        assert_eq!(
            vm_out("fn fib(n)\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)\n\nprint(fib(20))\n"),
            ("6765\n".to_string(), None)
        );
        let (out, err) = vm_out("print(1)\nprint(nope)\n");
        assert_eq!(out, "1\n");
        assert_eq!(err.as_deref(), Some("undefined name 'nope'"));
    }

    #[test]
    fn deep_recursion_is_limited_not_a_crash() {
        let (_, err) = vm_out("fn f(n)\n    f(n + 1)\n\nf(0)\n");
        assert_eq!(err.as_deref(), Some("recursion limit exceeded"));
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn pick(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn gen(r: &mut Rng, d: u32) -> String {
        if d == 0 {
            return match r.pick(10) {
                0 => "0".into(),
                1 => "1".into(),
                2 => "2".into(),
                3 => "-3".into(),
                4 => "7".into(),
                5 => "2.5".into(),
                6 => "true".into(),
                7 => "\"ab\"".into(),
                8 => "[1, 2, 3]".into(),
                _ => "[]".into(),
            };
        }
        match r.pick(12) {
            0..=3 => {
                let ops = ["+", "-", "*", "/", "%"];
                format!("({} {} {})", gen(r, d - 1), ops[r.pick(5)], gen(r, d - 1))
            }
            4 => {
                let ops = ["<", "<=", ">", ">=", "==", "!="];
                format!("({} {} {})", gen(r, d - 1), ops[r.pick(6)], gen(r, d - 1))
            }
            5 => {
                let ops = ["and", "or"];
                format!("({} {} {})", gen(r, d - 1), ops[r.pick(2)], gen(r, d - 1))
            }
            6 => format!("(not {})", gen(r, d - 1)),
            7 => format!("(-{})", gen(r, d - 1)),
            8 => format!("[{}, {}]", gen(r, d - 1), gen(r, d - 1)),
            9 => format!("{}[{}]", gen(r, d - 1), gen(r, d - 1)),
            10 => {
                let f = ["sum", "len", "abs", "sqrt", "floor", "str", "reverse", "sort"];
                format!("{}({})", f[r.pick(f.len())], gen(r, d - 1))
            }
            _ => {
                let f = ["abs", "len", "sum", "str"];
                format!("({} |> {})", gen(r, d - 1), f[r.pick(f.len())])
            }
        }
    }

    #[test]
    fn random_expressions_agree_with_the_interpreter() {
        let mut r = Rng(0x5eed_1234_abcd);
        for i in 0..400 {
            let e = gen(&mut r, 3);
            let src = format!("print({})\n", e);
            let (a, b) = on_both(&src);
            assert_eq!(a, b, "case {}: engines disagree on `{}`", i, src);
        }
    }

    #[test]
    fn random_programs_with_statements_agree() {
        let mut r = Rng(0xfeed_beef_0042);
        for i in 0..150 {
            let mut src = String::new();
            src.push_str("type T = A(x) | B | C(y, z)\n\n");
            src.push_str(&format!("v = {}\n", gen(&mut r, 2)));
            src.push_str(&format!("w = {}\n", gen(&mut r, 2)));
            src.push_str("fn f(a, b)\n    c = a\n    for i in range(3)\n        c = c + i\n    if c > 2\n        return c\n    b\n\n");
            src.push_str("fn g(t)\n    match t\n        A(x) => x\n        C(y, _) => y\n        B => 0\n\n");
            src.push_str("print(f(v, w))\nprint(g(A(v)), g(B), g(C(w, 1)))\nfor k in [v, w]\n    print(k)\n");
            let (a, b) = on_both(&src);
            assert_eq!(a, b, "case {}: engines disagree on\n{}", i, src);
        }
    }
}
