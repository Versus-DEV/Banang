use crate::arena::{Arena, ArrView};
use crate::ast::*;
use crate::interp::{Value, BUILTINS};
use crate::vm::collect_names;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{self, types, AbiParam, Function, InstBuilder, MemFlags, UserFuncName};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};
use std::collections::{HashMap, HashSet};

const MAX_DEPTH: i64 = 10_000;
const MAX_RANGE: i64 = 10_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum NTy {
    Int,
    Float,
    Bool,
    ArrInt,
    ArrFloat,
}

impl NTy {
    pub fn name(self) -> &'static str {
        match self {
            NTy::Int => "int",
            NTy::Float => "float",
            NTy::Bool => "bool",
            NTy::ArrInt => "[int]",
            NTy::ArrFloat => "[float]",
        }
    }
    fn ident(self) -> &'static str {
        match self {
            NTy::Int => "int",
            NTy::Float => "float",
            NTy::Bool => "bool",
            NTy::ArrInt => "arrint",
            NTy::ArrFloat => "arrfloat",
        }
    }
    fn tag(self) -> u64 {
        match self {
            NTy::Int => 1,
            NTy::Float => 2,
            NTy::Bool => 3,
            NTy::ArrInt => 4,
            NTy::ArrFloat => 5,
        }
    }
    pub fn is_arr(self) -> bool {
        matches!(self, NTy::ArrInt | NTy::ArrFloat)
    }
    fn elem(self) -> NTy {
        if self == NTy::ArrFloat {
            NTy::Float
        } else {
            NTy::Int
        }
    }
    fn clif(self) -> ir::Type {
        match self {
            NTy::Int => types::I64,
            NTy::Float => types::F64,
            NTy::Bool => types::I8,
            NTy::ArrInt | NTy::ArrFloat => types::I64,
        }
    }
}

pub type Key = (String, Vec<NTy>);

pub const BAIL: &str = "native array memory is full";

#[derive(Clone, Debug)]
pub struct Trap {
    pub msg: String,
    pub span: Span,
    pub dynamic: bool,
}

#[repr(C)]
struct RtCtx {
    err: i64,
    depth: i64,
    tmp: i64,
    tmp2: i64,
    out: Vec<u8>,
    direct: bool,
    last: std::time::Instant,
    arena: Arena,
}

const OFF_ERR: i32 = 0;
const OFF_DEPTH: i32 = 8;
const OFF_TMP: i32 = 16;
const OFF_TMP2: i32 = 24;


struct ViewEntry {
    _keep: std::rc::Rc<Vec<Value>>,
    _data: Box<[u64]>,
    view: Box<ArrView>,
    ty: Option<NTy>,
}

fn out_push(ctx: *mut RtCtx, bytes: &[u8]) {
    let c = unsafe { &mut *ctx };
    c.out.extend_from_slice(bytes);
    if c.direct && (c.out.len() > 8192 || c.last.elapsed().as_millis() >= 20) {
        use std::io::Write;
        let out = std::io::stdout();
        let mut lock = out.lock();
        let _ = lock.write_all(&c.out);
        let _ = lock.flush();
        c.out.clear();
        c.last = std::time::Instant::now();
    }
}

extern "C" fn bn_arr_new(ctx: *mut RtCtx, len: i64) -> *const ArrView {
    unsafe { (*ctx).arena.alloc(len as usize) }
}

extern "C" fn bn_arr_copy(ctx: *mut RtCtx, view: *const ArrView) -> *const ArrView {
    unsafe { (*ctx).arena.copy(view) }
}

extern "C" fn bn_arr_push(ctx: *mut RtCtx, view: *const ArrView, bits: u64) -> *const ArrView {
    unsafe { (*ctx).arena.push(view, bits) }
}

extern "C" fn bn_out_int(ctx: *mut RtCtx, v: i64) {
    out_push(ctx, v.to_string().as_bytes());
}

extern "C" fn bn_out_float(ctx: *mut RtCtx, v: f64) {
    out_push(ctx, crate::interp::fmt_float(v).as_bytes());
}

extern "C" fn bn_out_bool(ctx: *mut RtCtx, v: i8) {
    out_push(ctx, if v != 0 { b"true" } else { b"false" });
}

extern "C" fn bn_out_str(ctx: *mut RtCtx, ptr: *const u8, len: i64) {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    out_push(ctx, bytes);
}

const MATH_OPS: &[&str] = &["sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "ln", "log10", "log2"];

extern "C" fn bn_math1(op: i64, x: f64) -> f64 {
    crate::stdlib::unary_float(MATH_OPS[op as usize], x).unwrap_or(f64::NAN)
}

extern "C" fn bn_math2(op: i64, a: f64, b: f64) -> f64 {
    if op == 0 {
        a.atan2(b)
    } else {
        a.hypot(b)
    }
}

extern "C" fn bn_fmod(a: f64, b: f64) -> f64 {
    a % b
}

extern "C" fn bn_round(a: f64) -> f64 {
    a.round()
}

extern "C" fn bn_powf(a: f64, b: f64) -> f64 {
    a.powf(b)
}

extern "C" fn bn_pow_int(ctx: *mut RtCtx, a: i64, b: i64) -> i64 {
    let r = if b > u32::MAX as i64 { None } else { a.checked_pow(b as u32) };
    match r {
        Some(v) => {
            unsafe { (*ctx).tmp = v };
            0
        }
        None => 1,
    }
}

extern "C" fn bn_range_count(start: i64, stop: i64, step: i64) -> i64 {
    if step == 0 {
        return -2;
    }
    let (s, e, st) = (start as i128, stop as i128, step as i128);
    let n = if st > 0 {
        if s >= e {
            0
        } else {
            (e - s + st - 1) / st
        }
    } else if s <= e {
        0
    } else {
        (s - e + (-st) - 1) / (-st)
    };
    if n > MAX_RANGE as i128 {
        -1
    } else {
        n as i64
    }
}

#[derive(Clone, Copy, Debug)]
enum Fail {
    Unsup,
    Conflict,
}

type Res<T> = Result<T, Fail>;

#[derive(Clone, Copy)]
struct Val {
    v: ir::Value,
    t: NTy,
}

enum Flow {
    Val(Val),
    Unit,
    Never,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Probe,
    Final,
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub thunk: extern "C" fn(*const u64) -> u64,
    pub ret: NTy,
}

#[derive(Clone)]
pub struct RegionEntry {
    f: extern "C" fn(*mut u64) -> i64,
    pub out: Vec<Option<NTy>>,
}

pub struct Dump {
    pub name: String,
    pub clif: String,
    pub asm: Option<String>,
}

#[derive(Default, Clone)]
struct Facts {
    allocates: bool,
    prints: bool,
    calls: Vec<Key>,
}

pub struct Native {
    module: JITModule,
    decls: HashMap<String, FnDecl>,
    globals: HashSet<String>,
    rt: Box<RtCtx>,
    traps: Vec<Trap>,
    sigs: HashMap<Key, NTy>,
    ids: HashMap<Key, FuncId>,
    failed: HashSet<Key>,
    entries: HashMap<Key, Option<Entry>>,
    regions: HashMap<(usize, Vec<Option<NTy>>), Option<RegionEntry>>,
    views: HashMap<usize, ViewEntry>,
    view_order: Vec<usize>,
    fast: Vec<Vec<(u64, Option<Entry>)>>,
    stack: Vec<(Key, NTy, HashSet<usize>)>,
    reach: HashSet<Key>,
    h_fmod: FuncId,
    h_round: FuncId,
    h_powf: FuncId,
    h_pow_int: FuncId,
    h_range: FuncId,
    h_math1: FuncId,
    h_math2: FuncId,
    h_out_int: FuncId,
    h_out_float: FuncId,
    h_out_bool: FuncId,
    h_out_str: FuncId,
    h_arr_new: FuncId,
    h_arr_push: FuncId,
    h_arr_copy: FuncId,
    facts: HashMap<Key, Facts>,
    strs: Vec<Box<str>>,
    broken: bool,
    keep_dumps: bool,
    pub dumps: Vec<Dump>,
    pub calls: u64,
}

fn key_name(k: &Key) -> String {
    let t: Vec<&str> = k.1.iter().map(|t| t.name()).collect();
    format!("{}({})", k.0, t.join(", "))
}

impl Native {
    pub fn new(program: &Program, globals: HashSet<String>) -> Option<Native> {
        let mut decls: HashMap<String, FnDecl> = HashMap::new();
        for item in &program.items {
            if let Item::Fn(f) = item {
                if decls.insert(f.name.clone(), f.clone()).is_some() {
                    return None;
                }
            }
        }
        let mut flags = settings::builder();
        flags.set("use_colocated_libcalls", "false").ok()?;
        flags.set("is_pic", "false").ok()?;
        flags.set("opt_level", "speed").ok()?;
        let isa = cranelift_native::builder().ok()?.finish(settings::Flags::new(flags)).ok()?;
        let mut jb = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
        jb.symbol("bn_fmod", bn_fmod as *const u8);
        jb.symbol("bn_round", bn_round as *const u8);
        jb.symbol("bn_powf", bn_powf as *const u8);
        jb.symbol("bn_pow_int", bn_pow_int as *const u8);
        jb.symbol("bn_range_count", bn_range_count as *const u8);
        jb.symbol("bn_math1", bn_math1 as *const u8);
        jb.symbol("bn_math2", bn_math2 as *const u8);
        jb.symbol("bn_out_int", bn_out_int as *const u8);
        jb.symbol("bn_out_float", bn_out_float as *const u8);
        jb.symbol("bn_out_bool", bn_out_bool as *const u8);
        jb.symbol("bn_out_str", bn_out_str as *const u8);
        jb.symbol("bn_arr_new", bn_arr_new as *const u8);
        jb.symbol("bn_arr_push", bn_arr_push as *const u8);
        jb.symbol("bn_arr_copy", bn_arr_copy as *const u8);
        let mut module = JITModule::new(jb);
        let f2 = |m: &mut JITModule, name: &str, params: &[ir::Type], ret: ir::Type| {
            let mut s = m.make_signature();
            for p in params {
                s.params.push(AbiParam::new(*p));
            }
            s.returns.push(AbiParam::new(ret));
            m.declare_function(name, Linkage::Import, &s).ok()
        };
        let h_fmod = f2(&mut module, "bn_fmod", &[types::F64, types::F64], types::F64)?;
        let h_round = f2(&mut module, "bn_round", &[types::F64], types::F64)?;
        let h_powf = f2(&mut module, "bn_powf", &[types::F64, types::F64], types::F64)?;
        let h_pow_int = f2(&mut module, "bn_pow_int", &[types::I64, types::I64, types::I64], types::I64)?;
        let h_range = f2(&mut module, "bn_range_count", &[types::I64, types::I64, types::I64], types::I64)?;
        let h_math1 = f2(&mut module, "bn_math1", &[types::I64, types::F64], types::F64)?;
        let h_math2 = f2(&mut module, "bn_math2", &[types::I64, types::F64, types::F64], types::F64)?;
        let v4 = |m: &mut JITModule, name: &str, params: &[ir::Type]| {
            let mut sg = m.make_signature();
            for p in params {
                sg.params.push(AbiParam::new(*p));
            }
            m.declare_function(name, Linkage::Import, &sg).ok()
        };
        let h_out_int = v4(&mut module, "bn_out_int", &[types::I64, types::I64])?;
        let h_out_float = v4(&mut module, "bn_out_float", &[types::I64, types::F64])?;
        let h_out_bool = v4(&mut module, "bn_out_bool", &[types::I64, types::I8])?;
        let h_out_str = v4(&mut module, "bn_out_str", &[types::I64, types::I64, types::I64])?;
        let h_arr_new = f2(&mut module, "bn_arr_new", &[types::I64, types::I64], types::I64)?;
        let h_arr_push = f2(&mut module, "bn_arr_push", &[types::I64, types::I64, types::I64], types::I64)?;
        let h_arr_copy = f2(&mut module, "bn_arr_copy", &[types::I64, types::I64], types::I64)?;
        Some(Native {
            h_arr_copy,
            h_arr_new,
            h_arr_push,
            facts: HashMap::new(),
            module,
            h_math1,
            h_math2,
            h_out_int,
            h_out_float,
            h_out_bool,
            h_out_str,
            strs: Vec::new(),
            decls,
            globals,
            rt: Box::new(RtCtx { err: 0, depth: 0, tmp: 0, tmp2: 0, out: Vec::new(), direct: false, last: std::time::Instant::now(), arena: Arena::default() }),
            traps: Vec::new(),
            sigs: HashMap::new(),
            ids: HashMap::new(),
            failed: HashSet::new(),
            entries: HashMap::new(),
            regions: HashMap::new(),
            views: HashMap::new(),
            view_order: Vec::new(),
            fast: Vec::new(),
            stack: Vec::new(),
            reach: HashSet::new(),
            h_fmod,
            h_round,
            h_powf,
            h_pow_int,
            h_range,
            broken: false,
            keep_dumps: false,
            dumps: Vec::new(),
            calls: 0,
        })
    }

    pub fn keep_dumps(&mut self) {
        self.keep_dumps = true;
    }

    fn unsafe_to_retry(&self, root: &Facts) -> bool {
        let (mut allocates, mut prints) = (root.allocates, root.prints);
        let mut todo = root.calls.clone();
        let mut seen: HashSet<Key> = HashSet::new();
        while let Some(k) = todo.pop() {
            if seen.insert(k.clone()) {
                if let Some(f) = self.facts.get(&k) {
                    allocates |= f.allocates;
                    prints |= f.prints;
                    todo.extend(f.calls.iter().cloned());
                }
            }
        }
        allocates && prints
    }

    pub fn read_array(&self, ptr: u64, ty: NTy) -> Vec<Value> {
        let view = unsafe { &*(ptr as *const ArrView) };
        let cells = unsafe { std::slice::from_raw_parts(view.data, view.len as usize) };
        cells.iter().map(|&c| if ty == NTy::ArrFloat { Value::Float(f64::from_bits(c)) } else { Value::Int(c as i64) }).collect()
    }

    pub fn finish(&mut self) {
        self.rt.arena.clear();
        self.trim_views(16);
    }

    pub fn give_up(&mut self, fidx: usize) {
        if let Some(row) = self.fast.get_mut(fidx) {
            row.iter_mut().for_each(|r| r.1 = None);
        }
    }

    pub fn give_up_region(&mut self, id: usize) {
        for (k, v) in self.regions.iter_mut() {
            if k.0 == id {
                *v = None;
            }
        }
    }

    fn take_trap(&mut self) -> Trap {
        let mut t = self.traps[(self.rt.err - 1) as usize].clone();
        if t.dynamic {
            t.msg = t.msg.replace("{0}", &self.rt.tmp.to_string()).replace("{1}", &self.rt.tmp2.to_string());
        }
        self.rt.err = 0;
        t
    }

    pub fn view_of(&mut self, xs: &std::rc::Rc<Vec<Value>>) -> Option<(NTy, u64)> {
        let key = std::rc::Rc::as_ptr(xs) as usize;
        if let Some(e) = self.views.get(&key) {
            return e.ty.map(|t| (t, &*e.view as *const ArrView as u64));
        }
        let ty = if xs.iter().all(|v| matches!(v, Value::Int(_))) {
            Some(NTy::ArrInt)
        } else if xs.iter().all(|v| matches!(v, Value::Float(_))) {
            Some(NTy::ArrFloat)
        } else {
            None
        };
        let data: Box<[u64]> = xs
            .iter()
            .map(|v| match v {
                Value::Int(i) => *i as u64,
                Value::Float(f) => f.to_bits(),
                _ => 0,
            })
            .collect();
        let view = Box::new(ArrView { len: data.len() as i64, data: data.as_ptr() });
        if self.views.len() >= 256 {
            self.trim_views(0);
            return None;
        }
        let ptr = &*view as *const ArrView as u64;
        self.views.insert(key, ViewEntry { _keep: xs.clone(), _data: data, view, ty });
        self.view_order.push(key);
        ty.map(|t| (t, ptr))
    }

    fn trim_views(&mut self, keep: usize) {
        while self.view_order.len() > keep {
            let old = self.view_order.remove(0);
            self.views.remove(&old);
        }
    }

    pub fn entry_fast(&mut self, fidx: usize, name: &str, tys: &[NTy]) -> Option<Entry> {
        let mut code: u64 = 0;
        for t in tys {
            code = (code << 3) | t.tag();
        }
        if let Some(row) = self.fast.get(fidx) {
            for (c, e) in row {
                if *c == code {
                    return *e;
                }
            }
        }
        let e = self.entry(name, tys);
        while self.fast.len() <= fidx {
            self.fast.push(Vec::new());
        }
        self.fast[fidx].push((code, e));
        e
    }

    pub fn set_direct(&mut self, d: bool) {
        self.rt.direct = d;
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.rt.out)
    }

    pub fn set_depth(&mut self, d: i64) {
        self.rt.depth = d;
    }

    pub fn call(&mut self, e: Entry, args: &[u64]) -> Result<u64, Trap> {
        self.rt.err = 0;
        self.calls += 1;
        let r = (e.thunk)(args.as_ptr());
        if self.rt.err != 0 {
            return Err(self.take_trap());
        }
        Ok(r)
    }

    pub fn entry(&mut self, name: &str, tys: &[NTy]) -> Option<Entry> {
        let key: Key = (name.to_string(), tys.to_vec());
        if let Some(e) = self.entries.get(&key) {
            return *e;
        }
        let r = if self.broken { None } else { self.compile_entry(&key) };
        self.entries.insert(key, r);
        r
    }

    fn compile_entry(&mut self, key: &Key) -> Option<Entry> {
        self.reach.clear();
        let ids = &self.ids;
        self.sigs.retain(|k, _| ids.contains_key(k));
        self.stack.clear();
        if self.callee_ret(key).is_err() {
            return None;
        }
        if !self.settle() {
            return None;
        }
        let root = Facts { calls: vec![key.clone()], ..Facts::default() };
        if self.unsafe_to_retry(&root) {
            return None;
        }
        let ret = self.sigs[key];
        let thunk = self.make_thunk(key, ret)?;
        if self.module.finalize_definitions().is_err() {
            self.broken = true;
            return None;
        }
        let p = self.module.get_finalized_function(thunk);
        let f: extern "C" fn(*const u64) -> u64 = unsafe { std::mem::transmute(p) };
        Some(Entry { thunk: f, ret })
    }

    fn settle(&mut self) -> bool {
        loop {
            let pending: Vec<Key> = self.reach.iter().filter(|k| !self.sigs.contains_key(*k)).cloned().collect();
            if pending.is_empty() {
                break;
            }
            for k in pending {
                if self.callee_ret(&k).is_err() {
                    return false;
                }
            }
        }
        let mut todo: Vec<Key> = self.reach.iter().filter(|k| !self.ids.contains_key(*k)).cloned().collect();
        todo.sort_by(|a, b| key_name(a).cmp(&key_name(b)));
        for k in &todo {
            let sig = self.fn_sig(k);
            let name = format!("bn_{}_{}", k.0, k.1.iter().map(|t| t.ident()).collect::<Vec<_>>().join("_"));
            match self.module.declare_function(&name, Linkage::Local, &sig) {
                Ok(id) => {
                    self.ids.insert(k.clone(), id);
                }
                Err(_) => {
                    self.broken = true;
                    return false;
                }
            }
        }
        for k in &todo {
            let func = match self.gen(k, Mode::Final) {
                Ok((f, _)) => f,
                Err(_) => {
                    self.broken = true;
                    return false;
                }
            };
            if !self.define(k, func) {
                self.broken = true;
                return false;
            }
        }
        true
    }

    pub fn region(&mut self, id: usize, stmt: &Stmt, vars: &[String], tys: &[Option<NTy>]) -> Option<RegionEntry> {
        let ck = (id, tys.to_vec());
        if let Some(e) = self.regions.get(&ck) {
            return e.clone();
        }
        let r = if self.broken { None } else { self.compile_region(id, stmt, vars, tys) };
        self.regions.insert(ck, r.clone());
        r
    }

    fn compile_region(&mut self, id: usize, stmt: &Stmt, vars: &[String], tys: &[Option<NTy>]) -> Option<RegionEntry> {
        self.reach.clear();
        let ids = &self.ids;
        self.sigs.retain(|k, _| ids.contains_key(k));
        self.stack.clear();
        let mark = self.traps.len();
        let probe = self.gen_region(id, stmt, vars, tys, Mode::Probe);
        self.traps.truncate(mark);
        if probe.is_err() {
            return None;
        }
        if !self.settle() {
            return None;
        }
        let (func, out) = match self.gen_region(id, stmt, vars, tys, Mode::Final) {
            Ok((_, _, facts)) if self.unsafe_to_retry(&facts) => return None,
            Ok((f, o, _)) => (f, o),
            Err(_) => {
                self.broken = true;
                return None;
            }
        };
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let name = format!("bn_region_{}_{}", id, self.regions.len());
        let fid = self.module.declare_function(&name, Linkage::Local, &sig).ok()?;
        let mut func = func;
        func.name = UserFuncName::user(2, fid.as_u32());
        let mut ctx = Context::for_function(func);
        if self.keep_dumps {
            ctx.set_disasm(true);
        }
        let clif = ctx.func.display().to_string();
        if self.module.define_function(fid, &mut ctx).is_err() {
            self.broken = true;
            return None;
        }
        if self.keep_dumps {
            let asm = ctx.compiled_code().and_then(|c| c.vcode.clone());
            self.dumps.push(Dump { name: format!("<loop #{}>", id), clif, asm });
        }
        if self.module.finalize_definitions().is_err() {
            self.broken = true;
            return None;
        }
        let p = self.module.get_finalized_function(fid);
        let f: extern "C" fn(*mut u64) -> i64 = unsafe { std::mem::transmute(p) };
        Some(RegionEntry { f, out })
    }

    pub fn call_region(&mut self, e: &RegionEntry, buf: &mut [u64]) -> Result<(), Trap> {
        self.rt.err = 0;
        self.rt.depth = 0;
        self.calls += 1;
        (e.f)(buf.as_mut_ptr());
        if self.rt.err != 0 {
            return Err(self.take_trap());
        }
        Ok(())
    }

    fn gen_region(&mut self, id: usize, stmt: &Stmt, vars: &[String], tys: &[Option<NTy>], mode: Mode) -> Res<(Function, Vec<Option<NTy>>, Facts)> {
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let mut func = Function::with_name_signature(UserFuncName::user(2, id as u32), sig);
        let mut fctx = FunctionBuilderContext::new();
        let rt_addr = &*self.rt as *const RtCtx as i64;
        let locals: HashSet<String> = vars.iter().cloned().collect();
        let out: Vec<Option<NTy>>;
        let facts;
        {
            let mut g = Gen {
                nat: self,
                b: FunctionBuilder::new(&mut func, &mut fctx),
                mode,
                my_ret: NTy::Int,
                rt_addr,
                vars: HashMap::new(),
                nvars: 0,
                defined: Some(HashSet::new()),
                locals,
                seen: None,
                region: Some(HashMap::new()),
                loops: Vec::new(),
                facts: Facts::default(),
                owned: HashMap::new(),
                borrowing: false,
            };
            g.run_region(stmt, vars, tys)?;
            facts = g.facts.clone();
            out = vars.iter().map(|n| g.vars.get(n).map(|x| x.1)).collect();
            g.b.seal_all_blocks();
            g.b.finalize();
        }
        Ok((func, out, facts))
    }

    fn fn_sig(&self, k: &Key) -> ir::Signature {
        let mut s = self.module.make_signature();
        for t in &k.1 {
            s.params.push(AbiParam::new(t.clif()));
        }
        s.returns.push(AbiParam::new(self.sigs[k].clif()));
        s
    }

    fn define(&mut self, k: &Key, func: Function) -> bool {
        let id = self.ids[k];
        let mut ctx = Context::for_function(func);
        if self.keep_dumps {
            ctx.set_disasm(true);
        }
        let clif = ctx.func.display().to_string();
        if self.module.define_function(id, &mut ctx).is_err() {
            return false;
        }
        if self.keep_dumps {
            let asm = ctx.compiled_code().and_then(|c| c.vcode.clone());
            self.dumps.push(Dump { name: key_name(k), clif, asm });
        }
        true
    }

    fn make_thunk(&mut self, k: &Key, ret: NTy) -> Option<FuncId> {
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let name = format!("bn_thunk_{}_{}", self.module.declarations().get_functions().count(), k.0);
        let id = self.module.declare_function(&name, Linkage::Local, &sig).ok()?;
        let mut func = Function::with_name_signature(UserFuncName::user(1, id.as_u32()), sig);
        let mut fctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut func, &mut fctx);
            let blk = b.create_block();
            b.append_block_params_for_function_params(blk);
            b.switch_to_block(blk);
            let base = b.block_params(blk)[0];
            let mut args = Vec::new();
            for (i, t) in k.1.iter().enumerate() {
                let v = b.ins().load(t.clif(), MemFlags::trusted(), base, (i * 8) as i32);
                args.push(v);
            }
            let fr = self.module.declare_func_in_func(self.ids[k], b.func);
            let inst = b.ins().call(fr, &args);
            let r = b.inst_results(inst)[0];
            let out = match ret {
                NTy::Int => r,
                NTy::Float => b.ins().bitcast(types::I64, MemFlags::new(), r),
                NTy::Bool => b.ins().uextend(types::I64, r),
                _ => r,
            };
            b.ins().return_(&[out]);
            b.seal_all_blocks();
            b.finalize();
        }
        let mut ctx = Context::for_function(func);
        self.module.define_function(id, &mut ctx).ok()?;
        Some(id)
    }

    fn callee_ret(&mut self, key: &Key) -> Res<NTy> {
        if let Some(t) = self.sigs.get(key) {
            let t = *t;
            if !self.ids.contains_key(key) {
                self.reach.insert(key.clone());
            }
            return Ok(t);
        }
        if self.failed.contains(key) {
            return Err(Fail::Unsup);
        }
        if let Some(pos) = self.stack.iter().position(|f| f.0 == *key) {
            let t = self.stack[pos].1;
            for f in &mut self.stack[pos + 1..] {
                f.2.insert(pos);
            }
            self.reach.insert(key.clone());
            return Ok(t);
        }
        self.solve(key)
    }

    fn solve(&mut self, key: &Key) -> Res<NTy> {
        let ok = match self.decls.get(&key.0) {
            Some(d) => d.params.len() == key.1.len(),
            None => false,
        };
        if !ok {
            self.failed.insert(key.clone());
            return Err(Fail::Unsup);
        }
        self.reach.insert(key.clone());
        for g in [NTy::Int, NTy::Float, NTy::Bool, NTy::ArrInt, NTy::ArrFloat] {
            let own = self.stack.len();
            self.stack.push((key.clone(), g, HashSet::new()));
            let mark = self.traps.len();
            let r = self.gen(key, Mode::Probe);
            self.traps.truncate(mark);
            let (_, _, mut deps) = self.stack.pop().unwrap();
            if let Ok((_, t)) = r {
                if t == g {
                    deps.remove(&own);
                    if deps.is_empty() {
                        self.sigs.insert(key.clone(), g);
                    } else {
                        for d in deps {
                            for f in &mut self.stack[d + 1..] {
                                f.2.insert(d);
                            }
                        }
                    }
                    return Ok(g);
                }
            }
        }
        if self.stack.is_empty() {
            self.failed.insert(key.clone());
        }
        Err(Fail::Unsup)
    }

    fn gen(&mut self, key: &Key, mode: Mode) -> Res<(Function, NTy)> {
        let decl = self.decls[&key.0].clone();
        let my_ret = if mode == Mode::Final {
            self.sigs[key]
        } else {
            self.stack.last().map(|f| f.1).unwrap_or(NTy::Int)
        };
        let mut sig = self.module.make_signature();
        for t in &key.1 {
            sig.params.push(AbiParam::new(t.clif()));
        }
        sig.returns.push(AbiParam::new(my_ret.clif()));
        let uid = self.ids.get(key).map(|i| i.as_u32()).unwrap_or(0);
        let mut func = Function::with_name_signature(UserFuncName::user(0, uid), sig);
        let mut fctx = FunctionBuilderContext::new();
        let rt_addr = &*self.rt as *const RtCtx as i64;
        let mut locals: HashSet<String> = decl.params.iter().map(|p| p.name.clone()).collect();
        let body_refs: Vec<&Stmt> = decl.body.iter().collect();
        for n in collect_names(&body_refs) {
            locals.insert(n);
        }
        let seen;
        let facts;
        {
            let mut g = Gen {
                nat: self,
                b: FunctionBuilder::new(&mut func, &mut fctx),
                mode,
                my_ret,
                rt_addr,
                vars: HashMap::new(),
                nvars: 0,
                defined: Some(HashSet::new()),
                locals,
                seen: None,
                region: None,
                loops: Vec::new(),
                facts: Facts::default(),
                owned: HashMap::new(),
                borrowing: false,
            };
            g.run(&decl, key)?;
            seen = g.seen;
            facts = g.facts.clone();
            g.b.seal_all_blocks();
            g.b.finalize();
        }
        if mode == Mode::Final {
            self.facts.insert(key.clone(), facts);
        }
        match seen {
            Some(t) => Ok((func, t)),
            None => Err(Fail::Unsup),
        }
    }
}

struct Gen<'a, 'f> {
    nat: &'a mut Native,
    b: FunctionBuilder<'f>,
    mode: Mode,
    my_ret: NTy,
    rt_addr: i64,
    vars: HashMap<String, (Variable, NTy)>,
    nvars: usize,
    defined: Option<HashSet<String>>,
    locals: HashSet<String>,
    seen: Option<NTy>,
    region: Option<HashMap<String, Variable>>,
    loops: Vec<(ir::Block, ir::Block)>,
    facts: Facts,
    owned: HashMap<String, Variable>,
    borrowing: bool,
}

fn written_names(block: &Block, out: &mut HashSet<String>) {
    for s in block {
        match s {
            Stmt::AssignIndex { name, .. } => {
                out.insert(name.clone());
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => written_names(body, out),
            Stmt::Expr(e) | Stmt::Assign { value: e, .. } | Stmt::Let { value: e, .. } | Stmt::Return { value: Some(e), .. } => {
                if let ExprKind::If { then, otherwise, .. } = &e.kind {
                    written_names(then, out);
                    if let Some(o) = otherwise {
                        written_names(o, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn plain_read(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Ident(_) => true,
        ExprKind::Unary { expr, .. } => plain_read(expr),
        ExprKind::Binary { lhs, rhs, .. } => plain_read(lhs) && plain_read(rhs),
        _ => false,
    }
}

fn join_def(a: Option<HashSet<String>>, b: Option<HashSet<String>>) -> Option<HashSet<String>> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(a.intersection(&b).cloned().collect()),
    }
}

impl<'a, 'f> Gen<'a, 'f> {
    fn run(&mut self, decl: &FnDecl, key: &Key) -> Res<()> {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        let params: Vec<ir::Value> = self.b.block_params(entry).to_vec();
        self.track_writes(&decl.body);
        for (i, p) in decl.params.iter().enumerate() {
            if self.vars.contains_key(&p.name) {
                return Err(Fail::Unsup);
            }
            let t = key.1[i];
            let var = self.new_var(t);
            self.b.def_var(var, params[i]);
            self.vars.insert(p.name.clone(), (var, t));
            self.defined.as_mut().unwrap().insert(p.name.clone());
        }
        let flow = self.block(&decl.body, true)?;
        match flow {
            Flow::Val(v) => self.do_return(v),
            Flow::Never => Ok(()),
            Flow::Unit => Err(Fail::Unsup),
        }
    }

    fn run_region(&mut self, stmt: &Stmt, vars: &[String], tys: &[Option<NTy>]) -> Res<()> {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        let base = self.b.block_params(entry)[0];
        self.track_writes(&vec![stmt.clone()]);
        for (i, name) in vars.iter().enumerate() {
            match tys[i] {
                Some(t) => {
                    let v = self.b.ins().load(t.clif(), MemFlags::trusted(), base, (i * 16) as i32);
                    let var = self.new_var(t);
                    self.b.def_var(var, v);
                    self.vars.insert(name.clone(), (var, t));
                    self.defined.as_mut().unwrap().insert(name.clone());
                }
                None => {
                    let fl = self.new_var(NTy::Bool);
                    let z = self.b.ins().iconst(types::I8, 0);
                    self.b.def_var(fl, z);
                    self.region.as_mut().unwrap().insert(name.clone(), fl);
                }
            }
        }
        match self.stmt(stmt, false)? {
            Flow::Unit => {}
            _ => return Err(Fail::Unsup),
        }
        for (i, name) in vars.iter().enumerate() {
            if let Some((var, t)) = self.vars.get(name).copied() {
                let v = self.b.use_var(var);
                let bits = match t {
                    NTy::Int => v,
                    NTy::Float => self.b.ins().bitcast(types::I64, MemFlags::new(), v),
                    NTy::Bool => self.b.ins().uextend(types::I64, v),
                    NTy::ArrInt | NTy::ArrFloat => v,
                };
                self.b.ins().store(MemFlags::trusted(), bits, base, (i * 16) as i32);
                let flag = match self.region.as_ref().unwrap().get(name).copied() {
                    Some(fl) => {
                        let f = self.b.use_var(fl);
                        self.b.ins().uextend(types::I64, f)
                    }
                    None => self.b.ins().iconst(types::I64, 1),
                };
                self.b.ins().store(MemFlags::trusted(), flag, base, (i * 16 + 8) as i32);
            }
        }
        let z = self.b.ins().iconst(types::I64, 0);
        self.b.ins().return_(&[z]);
        Ok(())
    }

    fn track_writes(&mut self, body: &Block) {
        let mut names = HashSet::new();
        written_names(body, &mut names);
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        for n in names {
            let flag = self.new_var(NTy::Bool);
            self.share_flag(flag);
            self.owned.insert(n, flag);
        }
    }

    fn share_flag(&mut self, flag: Variable) {
        let zero = self.b.ins().iconst(types::I8, 0);
        self.b.def_var(flag, zero);
    }

    fn each_element(&mut self, keep: bool, source: &Expr, f: &str, span: Span) -> Res<Flow> {
        let src = self.val(source)?;
        if !src.t.is_arr() {
            return Err(Fail::Unsup);
        }
        let elem = src.t.elem();
        let ret = self.nat.callee_ret(&(f.to_string(), vec![elem]))?;
        let out_t = match (keep, ret) {
            (true, NTy::Bool) => src.t,
            (false, NTy::Int) => NTy::ArrInt,
            (false, NTy::Float) => NTy::ArrFloat,
            _ => return Err(Fail::Unsup),
        };
        let ctx = self.rt_ptr();
        let zero = self.b.ins().iconst(types::I64, 0);
        let empty = self.allocate(self.nat.h_arr_new, &[ctx, zero], span);
        let out = self.new_var(out_t);
        self.b.def_var(out, empty);
        let len = self.b.ins().load(types::I64, MemFlags::trusted(), src.v, 0);
        let data = self.b.ins().load(types::I64, MemFlags::trusted(), src.v, 8);
        let k = self.new_var(NTy::Int);
        let start = self.b.ins().iconst(types::I64, 0);
        self.b.def_var(k, start);
        let head = self.b.create_block();
        let body = self.b.create_block();
        let next = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(head, &[]);
        self.b.switch_to_block(head);
        let at = self.b.use_var(k);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, at, len);
        self.b.ins().brif(more, body, &[], exit, &[]);
        self.b.switch_to_block(body);
        self.b.seal_block(body);
        let at = self.b.use_var(k);
        let offset = self.b.ins().ishl_imm(at, 3);
        let address = self.b.ins().iadd(data, offset);
        let item = self.b.ins().load(elem.clif(), MemFlags::trusted(), address, 0);
        let result = self.user_call(f, vec![Val { v: item, t: elem }], span)?;
        if keep {
            let push = self.b.create_block();
            self.b.ins().brif(result.v, push, &[], next, &[]);
            self.b.switch_to_block(push);
            self.b.seal_block(push);
            self.push_to(out, item, elem, span);
        } else {
            self.push_to(out, result.v, result.t, span);
        }
        self.b.ins().jump(next, &[]);
        self.b.switch_to_block(next);
        self.b.seal_block(next);
        let at = self.b.use_var(k);
        let after = self.b.ins().iadd_imm(at, 1);
        self.b.def_var(k, after);
        self.b.ins().jump(head, &[]);
        self.b.seal_block(head);
        self.b.switch_to_block(exit);
        self.b.seal_block(exit);
        let v = self.b.use_var(out);
        Ok(Flow::Val(Val { v, t: out_t }))
    }

    fn push_to(&mut self, out: Variable, value: ir::Value, t: NTy, span: Span) {
        let bits = if t == NTy::Float { self.b.ins().bitcast(types::I64, MemFlags::new(), value) } else { value };
        let ctx = self.rt_ptr();
        let view = self.b.use_var(out);
        let grown = self.allocate(self.nat.h_arr_push, &[ctx, view, bits], span);
        self.b.def_var(out, grown);
    }

    fn assign_index(&mut self, name: &str, indices: &[Expr], value: &Expr, span: Span) -> Res<Flow> {
        if indices.len() != 1 || !self.locals.contains(name) || !self.defined.as_ref().map_or(true, |d| d.contains(name)) {
            return Err(Fail::Unsup);
        }
        let v = self.val(value)?;
        let i = self.val(&indices[0])?;
        let (var, t) = *self.vars.get(name).ok_or(Fail::Unsup)?;
        let flag = *self.owned.get(name).ok_or(Fail::Unsup)?;
        if !t.is_arr() || v.t != t.elem() || i.t != NTy::Int {
            return Err(Fail::Unsup);
        }
        let view = self.b.use_var(var);
        let len = self.b.ins().load(types::I64, MemFlags::trusted(), view, 0);
        let oob = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i.v, len);
        self.trap_dyn(oob, "index {0} out of range for array of length {1}", indices[0].span, i.v, len);
        let owned = self.b.use_var(flag);
        let copy = self.b.create_block();
        let write = self.b.create_block();
        self.b.ins().brif(owned, write, &[], copy, &[]);
        self.b.switch_to_block(copy);
        self.b.seal_block(copy);
        let ctx = self.rt_ptr();
        let old = self.b.use_var(var);
        let fresh = self.allocate(self.nat.h_arr_copy, &[ctx, old], span);
        self.b.def_var(var, fresh);
        self.b.ins().jump(write, &[]);
        self.b.switch_to_block(write);
        self.b.seal_block(write);
        let view = self.b.use_var(var);
        let data = self.b.ins().load(types::I64, MemFlags::trusted(), view, 8);
        let offset = self.b.ins().ishl_imm(i.v, 3);
        let at = self.b.ins().iadd(data, offset);
        self.b.ins().store(MemFlags::trusted(), v.v, at, 0);
        let one = self.b.ins().iconst(types::I8, 1);
        self.b.def_var(flag, one);
        if let Some(fl) = self.region.as_ref().and_then(|m| m.get(name)).copied() {
            let one = self.b.ins().iconst(types::I8, 1);
            self.b.def_var(fl, one);
        }
        Ok(Flow::Unit)
    }

    fn new_var(&mut self, t: NTy) -> Variable {
        let v = Variable::from_u32(self.nvars as u32);
        self.nvars += 1;
        self.b.declare_var(v, t.clif());
        v
    }

    fn dummy(&mut self, t: NTy) -> ir::Value {
        match t {
            NTy::Int => self.b.ins().iconst(types::I64, 0),
            NTy::Float => self.b.ins().f64const(0.0),
            NTy::Bool => self.b.ins().iconst(types::I8, 0),
            _ => self.b.ins().iconst(types::I64, 0),
        }
    }

    fn see(&mut self, t: NTy) -> Res<()> {
        match self.seen {
            None => {
                self.seen = Some(t);
                Ok(())
            }
            Some(s) if s == t => Ok(()),
            Some(_) => Err(Fail::Conflict),
        }
    }

    fn do_return(&mut self, v: Val) -> Res<()> {
        self.see(v.t)?;
        if v.t == self.my_ret {
            self.b.ins().return_(&[v.v]);
        } else {
            let d = self.dummy(self.my_ret);
            self.b.ins().return_(&[d]);
        }
        Ok(())
    }

    fn fail_return(&mut self) {
        let d = self.dummy(self.my_ret);
        self.b.ins().return_(&[d]);
    }

    fn rt_ptr(&mut self) -> ir::Value {
        self.b.ins().iconst(types::I64, self.rt_addr)
    }

    fn trap_if(&mut self, cond: ir::Value, msg: &str, span: Span) {
        let code = self.add_trap(msg, span);
        let tb = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(tb);
        self.b.ins().brif(cond, tb, &[], cont, &[]);
        self.b.switch_to_block(tb);
        let p = self.rt_ptr();
        let c = self.b.ins().iconst(types::I64, code);
        self.b.ins().store(MemFlags::trusted(), c, p, OFF_ERR);
        self.fail_return();
        self.b.switch_to_block(cont);
    }

    fn trap_dyn(&mut self, cond: ir::Value, msg: &str, span: Span, a: ir::Value, b: ir::Value) {
        let code = self.nat.traps.len() as i64 + 1;
        self.nat.traps.push(Trap { msg: msg.to_string(), span, dynamic: true });
        let tb = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(tb);
        self.b.ins().brif(cond, tb, &[], cont, &[]);
        self.b.switch_to_block(tb);
        let p = self.rt_ptr();
        self.b.ins().store(MemFlags::trusted(), a, p, OFF_TMP);
        self.b.ins().store(MemFlags::trusted(), b, p, OFF_TMP2);
        let c = self.b.ins().iconst(types::I64, code);
        self.b.ins().store(MemFlags::trusted(), c, p, OFF_ERR);
        self.fail_return();
        self.b.switch_to_block(cont);
    }

    fn add_trap(&mut self, msg: &str, span: Span) -> i64 {
        self.nat.traps.push(Trap { msg: msg.to_string(), span, dynamic: false });
        self.nat.traps.len() as i64
    }

    fn val(&mut self, e: &Expr) -> Res<Val> {
        match self.expr(e, true)? {
            Flow::Val(v) => Ok(v),
            _ => Err(Fail::Unsup),
        }
    }

    fn block(&mut self, stmts: &Block, want: bool) -> Res<Flow> {
        if stmts.is_empty() {
            return Ok(Flow::Unit);
        }
        let n = stmts.len();
        let mut last = Flow::Unit;
        for (i, s) in stmts.iter().enumerate() {
            last = self.stmt(s, want && i + 1 == n)?;
            if let Flow::Never = last {
                return Ok(Flow::Never);
            }
        }
        Ok(last)
    }

    fn assign(&mut self, name: &str, v: Val) -> Res<()> {
        if !self.locals.contains(name) {
            return Err(Fail::Unsup);
        }
        let var = match self.vars.get(name) {
            Some((var, t)) => {
                if *t != v.t {
                    return Err(Fail::Conflict);
                }
                *var
            }
            None => {
                let var = self.new_var(v.t);
                self.vars.insert(name.to_string(), (var, v.t));
                var
            }
        };
        self.b.def_var(var, v.v);
        if let Some(owned) = self.owned.get(name).copied() {
            self.share_flag(owned);
        }
        let flag = self.region.as_ref().and_then(|m| m.get(name)).copied();
        if let Some(fl) = flag {
            let one = self.b.ins().iconst(types::I8, 1);
            self.b.def_var(fl, one);
        }
        if let Some(d) = self.defined.as_mut() {
            d.insert(name.to_string());
        }
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt, want: bool) -> Res<Flow> {
        match s {
            Stmt::Let { name, value, .. } | Stmt::Assign { name, value, .. } => {
                let v = self.val(value)?;
                self.assign(name, v)?;
                Ok(Flow::Unit)
            }
            Stmt::Return { value, .. } => {
                if self.region.is_some() {
                    return Err(Fail::Unsup);
                }
                let e = value.as_ref().ok_or(Fail::Unsup)?;
                let v = self.val(e)?;
                self.do_return(v)?;
                self.defined = None;
                Ok(Flow::Never)
            }
            Stmt::AssignIndex { name, indices, value, span } => self.assign_index(name, indices, value, *span),
            Stmt::Break { .. } | Stmt::Continue { .. } => {
                let (cont, brk) = *self.loops.last().ok_or(Fail::Unsup)?;
                let target = if matches!(s, Stmt::Break { .. }) { brk } else { cont };
                self.b.ins().jump(target, &[]);
                self.defined = None;
                Ok(Flow::Never)
            }
            Stmt::While { cond, body, .. } => {
                let hdr = self.b.create_block();
                let bod = self.b.create_block();
                let exit = self.b.create_block();
                self.b.ins().jump(hdr, &[]);
                self.b.switch_to_block(hdr);
                let c = self.val(cond)?;
                if c.t != NTy::Bool {
                    return Err(Fail::Unsup);
                }
                let before = self.defined.clone();
                self.b.ins().brif(c.v, bod, &[], exit, &[]);
                self.b.switch_to_block(bod);
                self.loops.push((hdr, exit));
                let f = self.block(body, false);
                self.loops.pop();
                let f = f?;
                if !matches!(f, Flow::Never) {
                    self.b.ins().jump(hdr, &[]);
                }
                self.defined = before;
                self.b.switch_to_block(exit);
                Ok(Flow::Unit)
            }
            Stmt::For { var, iter, body, .. } => self.for_range(var, iter, body),
            Stmt::Expr(e) => self.expr(e, want),
        }
    }

    fn for_array(&mut self, var: &str, iter: &Expr, body: &Block) -> Res<Flow> {
        let a = self.val(iter)?;
        if !a.t.is_arr() {
            return Err(Fail::Unsup);
        }
        let et = a.t.elem();
        let len = self.b.ins().load(types::I64, MemFlags::trusted(), a.v, 0);
        let data = self.b.ins().load(types::I64, MemFlags::trusted(), a.v, 8);
        let k = self.new_var(NTy::Int);
        let zero = self.b.ins().iconst(types::I64, 0);
        self.b.def_var(k, zero);
        let hdr = self.b.create_block();
        let bod = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(hdr, &[]);
        self.b.switch_to_block(hdr);
        let kv = self.b.use_var(k);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, kv, len);
        let before = self.defined.clone();
        self.b.ins().brif(more, bod, &[], exit, &[]);
        self.b.switch_to_block(bod);
        let kv = self.b.use_var(k);
        let off = self.b.ins().ishl_imm(kv, 3);
        let addr = self.b.ins().iadd(data, off);
        let x = self.b.ins().load(et.clif(), MemFlags::trusted(), addr, 0);
        self.assign(var, Val { v: x, t: et })?;
        let inc = self.b.create_block();
        self.loops.push((inc, exit));
        let f = self.block(body, false);
        self.loops.pop();
        let f = f?;
        if !matches!(f, Flow::Never) {
            self.b.ins().jump(inc, &[]);
        }
        self.b.switch_to_block(inc);
        let kv = self.b.use_var(k);
        let k1 = self.b.ins().iadd_imm(kv, 1);
        self.b.def_var(k, k1);
        self.b.ins().jump(hdr, &[]);
        self.defined = before;
        self.b.switch_to_block(exit);
        Ok(Flow::Unit)
    }

    fn for_range(&mut self, var: &str, iter: &Expr, body: &Block) -> Res<Flow> {
        let (args, span) = match &iter.kind {
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Ident(n) if n == "range" && self.plain_builtin("range") => (args, iter.span),
                _ => return self.for_array(var, iter, body),
            },
            _ => return self.for_array(var, iter, body),
        };
        if args.is_empty() || args.len() > 3 {
            return Err(Fail::Unsup);
        }
        let mut vs = Vec::new();
        for a in args {
            let v = self.val(a)?;
            if v.t != NTy::Int {
                return Err(Fail::Unsup);
            }
            vs.push(v.v);
        }
        let zero = self.b.ins().iconst(types::I64, 0);
        let one = self.b.ins().iconst(types::I64, 1);
        let (start, stop, step) = match vs.len() {
            1 => (zero, vs[0], one),
            2 => (vs[0], vs[1], one),
            _ => (vs[0], vs[1], vs[2]),
        };
        let fr = self.nat.module.declare_func_in_func(self.nat.h_range, self.b.func);
        let inst = self.b.ins().call(fr, &[start, stop, step]);
        let count = self.b.inst_results(inst)[0];
        let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, count, 0);
        let c_large = self.add_trap("range is too large", span);
        let c_step = self.add_trap("range step cannot be zero", span);
        let tb = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(tb);
        self.b.ins().brif(neg, tb, &[], cont, &[]);
        self.b.switch_to_block(tb);
        let is2 = self.b.ins().icmp_imm(IntCC::Equal, count, -2);
        let cl = self.b.ins().iconst(types::I64, c_large);
        let cs = self.b.ins().iconst(types::I64, c_step);
        let code = self.b.ins().select(is2, cs, cl);
        let p = self.rt_ptr();
        self.b.ins().store(MemFlags::trusted(), code, p, OFF_ERR);
        self.fail_return();
        self.b.switch_to_block(cont);

        let k = self.new_var(NTy::Int);
        self.b.def_var(k, zero);
        let hdr = self.b.create_block();
        let bod = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(hdr, &[]);
        self.b.switch_to_block(hdr);
        let kv = self.b.use_var(k);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, kv, count);
        let before = self.defined.clone();
        self.b.ins().brif(more, bod, &[], exit, &[]);
        self.b.switch_to_block(bod);
        let kv = self.b.use_var(k);
        let off = self.b.ins().imul(kv, step);
        let x = self.b.ins().iadd(start, off);
        self.assign(var, Val { v: x, t: NTy::Int })?;
        let inc = self.b.create_block();
        self.loops.push((inc, exit));
        let f = self.block(body, false);
        self.loops.pop();
        let f = f?;
        if !matches!(f, Flow::Never) {
            self.b.ins().jump(inc, &[]);
        }
        self.b.switch_to_block(inc);
        let kv = self.b.use_var(k);
        let k1 = self.b.ins().iadd_imm(kv, 1);
        self.b.def_var(k, k1);
        self.b.ins().jump(hdr, &[]);
        self.defined = before;
        self.b.switch_to_block(exit);
        Ok(Flow::Unit)
    }

    fn plain_builtin(&self, n: &str) -> bool {
        !self.locals.contains(n) && !self.nat.globals.contains(n) && !self.nat.decls.contains_key(n) && BUILTINS.contains(&n)
    }

    fn expr(&mut self, e: &Expr, want: bool) -> Res<Flow> {
        let span = e.span;
        match &e.kind {
            ExprKind::Int(i) => {
                let v = self.b.ins().iconst(types::I64, *i);
                Ok(Flow::Val(Val { v, t: NTy::Int }))
            }
            ExprKind::Float(f) => {
                let v = self.b.ins().f64const(*f);
                Ok(Flow::Val(Val { v, t: NTy::Float }))
            }
            ExprKind::List(xs) => {
                let mut vals = Vec::with_capacity(xs.len());
                for x in xs {
                    vals.push(self.val(x)?);
                }
                let empty = if self.my_ret == NTy::ArrFloat { NTy::Float } else { NTy::Int };
                let et = vals.first().map_or(empty, |v| v.t);
                let t = match et {
                    NTy::Int if vals.iter().all(|v| v.t == et) => NTy::ArrInt,
                    NTy::Float if vals.iter().all(|v| v.t == et) => NTy::ArrFloat,
                    _ => return Err(Fail::Unsup),
                };
                let ctx = self.rt_ptr();
                let len = self.b.ins().iconst(types::I64, vals.len() as i64);
                let view = self.allocate(self.nat.h_arr_new, &[ctx, len], span);
                let data = self.b.ins().load(types::I64, MemFlags::trusted(), view, 8);
                for (i, v) in vals.iter().enumerate() {
                    self.b.ins().store(MemFlags::trusted(), v.v, data, (i * 8) as i32);
                }
                Ok(Flow::Val(Val { v: view, t }))
            }
            ExprKind::Bool(x) => {
                let v = self.b.ins().iconst(types::I8, *x as i64);
                Ok(Flow::Val(Val { v, t: NTy::Bool }))
            }
            ExprKind::Ident(n) => {
                if !self.locals.contains(n) {
                    return Err(Fail::Unsup);
                }
                let ok = match &self.defined {
                    Some(d) => d.contains(n),
                    None => true,
                };
                if !ok {
                    return Err(Fail::Unsup);
                }
                let (var, t) = *self.vars.get(n).ok_or(Fail::Unsup)?;
                let v = self.b.use_var(var);
                if !std::mem::take(&mut self.borrowing) {
                    if let Some(owned) = self.owned.get(n).copied() {
                        self.share_flag(owned);
                    }
                }
                Ok(Flow::Val(Val { v, t }))
            }
            ExprKind::Unary { op, expr } => {
                let a = self.val(expr)?;
                match (op, a.t) {
                    (UnOp::Neg, NTy::Int) => {
                        let m = self.b.ins().icmp_imm(IntCC::Equal, a.v, i64::MIN);
                        self.trap_if(m, "integer overflow", span);
                        let v = self.b.ins().ineg(a.v);
                        Ok(Flow::Val(Val { v, t: NTy::Int }))
                    }
                    (UnOp::Neg, NTy::Float) => {
                        let v = self.b.ins().fneg(a.v);
                        Ok(Flow::Val(Val { v, t: NTy::Float }))
                    }
                    (UnOp::Not, NTy::Bool) => {
                        let v = self.b.ins().icmp_imm(IntCC::Equal, a.v, 0);
                        Ok(Flow::Val(Val { v, t: NTy::Bool }))
                    }
                    _ => Err(Fail::Unsup),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And | BinOp::Or => self.logic(*op == BinOp::And, lhs, rhs),
                _ => {
                    let a = self.val(lhs)?;
                    let b = self.val(rhs)?;
                    let v = self.binary(*op, a, b, span)?;
                    Ok(Flow::Val(v))
                }
            },
            ExprKind::Call { callee, args } => {
                let name = match &callee.kind {
                    ExprKind::Ident(n) => n.clone(),
                    _ => return Err(Fail::Unsup),
                };
                if (name == "print" || name == "write") && self.plain_builtin(&name) {
                    if want || (name == "write" && args.len() != 1) {
                        return Err(Fail::Unsup);
                    }
                    return self.print_call(name == "print", args);
                }
                if (name == "map" || name == "filter") && args.len() == 2 && self.plain_builtin(&name) {
                    if let ExprKind::Ident(f) = &args[1].kind {
                        if self.nat.decls.contains_key(f) && !self.locals.contains(f) {
                            return self.each_element(name == "filter", &args[0], f, e.span);
                        }
                    }
                }
                let mut vals = Vec::new();
                let mut lits = Vec::new();
                let measures = (name == "len" || name == "sum") && args.len() == 1 && self.plain_builtin(&name);
                for a in args {
                    self.borrowing = measures && matches!(a.kind, ExprKind::Ident(_));
                    vals.push(self.val(a)?);
                    lits.push(if let ExprKind::Int(i) = &a.kind { Some(*i) } else { None });
                }
                Ok(Flow::Val(self.call(&name, vals, lits, span)?))
            }
            ExprKind::Pipe { lhs, rhs } => {
                let l = self.val(lhs)?;
                let mut vals = vec![l];
                let mut lits = vec![if let ExprKind::Int(i) = &lhs.kind { Some(*i) } else { None }];
                let name = match &rhs.kind {
                    ExprKind::Call { callee, args } => {
                        let n = match &callee.kind {
                            ExprKind::Ident(n) => n.clone(),
                            _ => return Err(Fail::Unsup),
                        };
                        for a in args {
                            vals.push(self.val(a)?);
                            lits.push(if let ExprKind::Int(i) = &a.kind { Some(*i) } else { None });
                        }
                        n
                    }
                    ExprKind::Ident(n) => n.clone(),
                    _ => return Err(Fail::Unsup),
                };
                Ok(Flow::Val(self.call(&name, vals, lits, rhs.span)?))
            }
            ExprKind::If { cond, then, otherwise } => self.if_expr(cond, then, otherwise.as_ref(), want),
            ExprKind::Index { target, index } => {
                let t = { self.borrowing = matches!(target.kind, ExprKind::Ident(_)) && plain_read(index); self.val(target) }?;
                let i = self.val(index)?;
                if !t.t.is_arr() || i.t != NTy::Int {
                    return Err(Fail::Unsup);
                }
                let len = self.b.ins().load(types::I64, MemFlags::trusted(), t.v, 0);
                let oob = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i.v, len);
                self.trap_dyn(oob, "index {0} out of range for array of length {1}", index.span, i.v, len);
                let data = self.b.ins().load(types::I64, MemFlags::trusted(), t.v, 8);
                let off = self.b.ins().ishl_imm(i.v, 3);
                let addr = self.b.ins().iadd(data, off);
                let et = t.t.elem();
                let v = self.b.ins().load(et.clif(), MemFlags::trusted(), addr, 0);
                Ok(Flow::Val(Val { v, t: et }))
            }
            _ => Err(Fail::Unsup),
        }
    }

    fn allocate(&mut self, id: FuncId, args: &[ir::Value], span: Span) -> ir::Value {
        self.facts.allocates = true;
        let view = self.helper(id, args);
        let full = self.b.ins().icmp_imm(IntCC::Equal, view, 0);
        self.trap_if(full, BAIL, span);
        view
    }

    fn out_str(&mut self, text: &str) {
        let boxed: Box<str> = text.to_string().into_boxed_str();
        let ptr = boxed.as_ptr() as i64;
        let len = boxed.len() as i64;
        self.nat.strs.push(boxed);
        let p = self.rt_ptr();
        let pv = self.b.ins().iconst(types::I64, ptr);
        let lv = self.b.ins().iconst(types::I64, len);
        let id = self.nat.h_out_str;
        let fr = self.nat.module.declare_func_in_func(id, self.b.func);
        self.b.ins().call(fr, &[p, pv, lv]);
    }

    fn print_call(&mut self, newline: bool, args: &[Expr]) -> Res<Flow> {
        enum Item {
            S(String),
            V(Val),
        }
        let mut items = Vec::new();
        for a in args {
            match &a.kind {
                ExprKind::Str(s) => items.push(Item::S(s.clone())),
                _ => {
                    let v = self.val(a)?;
                    if v.t.is_arr() {
                        return Err(Fail::Unsup);
                    }
                    items.push(Item::V(v));
                }
            }
        }
        self.facts.prints = true;
        for (i, it) in items.iter().enumerate() {
            if newline && i > 0 {
                self.out_str(" ");
            }
            match it {
                Item::S(s) => self.out_str(s),
                Item::V(v) => {
                    let p = self.rt_ptr();
                    let id = match v.t {
                        NTy::Int => self.nat.h_out_int,
                        NTy::Float => self.nat.h_out_float,
                        _ => self.nat.h_out_bool,
                    };
                    let fr = self.nat.module.declare_func_in_func(id, self.b.func);
                    self.b.ins().call(fr, &[p, v.v]);
                }
            }
        }
        if newline {
            self.out_str("\n");
        }
        Ok(Flow::Unit)
    }

    fn logic(&mut self, is_and: bool, lhs: &Expr, rhs: &Expr) -> Res<Flow> {
        let a = self.val(lhs)?;
        if a.t != NTy::Bool {
            return Err(Fail::Unsup);
        }
        let before = self.defined.clone();
        let rhs_b = self.b.create_block();
        let merge = self.b.create_block();
        self.b.append_block_param(merge, types::I8);
        if is_and {
            self.b.ins().brif(a.v, rhs_b, &[], merge, &[a.v]);
        } else {
            self.b.ins().brif(a.v, merge, &[a.v], rhs_b, &[]);
        }
        self.b.switch_to_block(rhs_b);
        let r = self.val(rhs)?;
        if r.t != NTy::Bool {
            return Err(Fail::Unsup);
        }
        self.b.ins().jump(merge, &[r.v]);
        self.defined = before;
        self.b.switch_to_block(merge);
        let v = self.b.block_params(merge)[0];
        Ok(Flow::Val(Val { v, t: NTy::Bool }))
    }

    fn branch_end(&mut self, flow: Flow, want: bool, merge: ir::Block, mty: &mut Option<NTy>) -> Res<bool> {
        match flow {
            Flow::Never => Ok(false),
            Flow::Unit => {
                if want {
                    return Err(Fail::Unsup);
                }
                self.b.ins().jump(merge, &[]);
                Ok(true)
            }
            Flow::Val(v) => {
                if want {
                    match mty {
                        None => {
                            *mty = Some(v.t);
                            self.b.append_block_param(merge, v.t.clif());
                        }
                        Some(t) if *t != v.t => return Err(Fail::Conflict),
                        _ => {}
                    }
                    self.b.ins().jump(merge, &[v.v]);
                } else {
                    self.b.ins().jump(merge, &[]);
                }
                Ok(true)
            }
        }
    }

    fn if_expr(&mut self, cond: &Expr, then: &Block, otherwise: Option<&Block>, want: bool) -> Res<Flow> {
        let c = self.val(cond)?;
        if c.t != NTy::Bool {
            return Err(Fail::Unsup);
        }
        if want && otherwise.is_none() {
            return Err(Fail::Unsup);
        }
        let then_b = self.b.create_block();
        let else_b = self.b.create_block();
        let merge = self.b.create_block();
        self.b.ins().brif(c.v, then_b, &[], else_b, &[]);
        let before = self.defined.clone();
        let mut mty: Option<NTy> = None;
        self.b.switch_to_block(then_b);
        let tf = self.block(then, want)?;
        let d_then = self.defined.clone();
        let r1 = self.branch_end(tf, want, merge, &mut mty)?;
        self.defined = before;
        self.b.switch_to_block(else_b);
        let ef = match otherwise {
            Some(o) => self.block(o, want)?,
            None => Flow::Unit,
        };
        let d_else = self.defined.clone();
        let r2 = self.branch_end(ef, want, merge, &mut mty)?;
        self.defined = join_def(d_then, d_else);
        if !r1 && !r2 {
            self.defined = None;
            return Ok(Flow::Never);
        }
        self.b.switch_to_block(merge);
        if want {
            let v = self.b.block_params(merge)[0];
            Ok(Flow::Val(Val { v, t: mty.ok_or(Fail::Unsup)? }))
        } else {
            Ok(Flow::Unit)
        }
    }

    fn to_f(&mut self, v: Val) -> ir::Value {
        match v.t {
            NTy::Int => self.b.ins().fcvt_from_sint(types::F64, v.v),
            _ => v.v,
        }
    }

    fn binary(&mut self, op: BinOp, a: Val, b: Val, span: Span) -> Res<Val> {
        if a.t.is_arr() || b.t.is_arr() {
            return Err(Fail::Unsup);
        }
        if a.t == NTy::Bool || b.t == NTy::Bool {
            return match (op, a.t, b.t) {
                (BinOp::Eq, NTy::Bool, NTy::Bool) => {
                    let v = self.b.ins().icmp(IntCC::Equal, a.v, b.v);
                    Ok(Val { v, t: NTy::Bool })
                }
                (BinOp::Ne, NTy::Bool, NTy::Bool) => {
                    let v = self.b.ins().icmp(IntCC::NotEqual, a.v, b.v);
                    Ok(Val { v, t: NTy::Bool })
                }
                _ => Err(Fail::Unsup),
            };
        }
        let both_int = a.t == NTy::Int && b.t == NTy::Int;
        match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let v = if both_int {
                    let cc = match op {
                        BinOp::Eq => IntCC::Equal,
                        BinOp::Ne => IntCC::NotEqual,
                        BinOp::Lt => IntCC::SignedLessThan,
                        BinOp::Le => IntCC::SignedLessThanOrEqual,
                        BinOp::Gt => IntCC::SignedGreaterThan,
                        _ => IntCC::SignedGreaterThanOrEqual,
                    };
                    self.b.ins().icmp(cc, a.v, b.v)
                } else {
                    let x = self.to_f(a);
                    let y = self.to_f(b);
                    let cc = match op {
                        BinOp::Eq => FloatCC::Equal,
                        BinOp::Ne => FloatCC::NotEqual,
                        BinOp::Lt => FloatCC::LessThan,
                        BinOp::Le => FloatCC::LessThanOrEqual,
                        BinOp::Gt => FloatCC::GreaterThan,
                        _ => FloatCC::GreaterThanOrEqual,
                    };
                    self.b.ins().fcmp(cc, x, y)
                };
                Ok(Val { v, t: NTy::Bool })
            }
            BinOp::Div => {
                let x = self.to_f(a);
                let y = self.to_f(b);
                let v = self.b.ins().fdiv(x, y);
                Ok(Val { v, t: NTy::Float })
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul if both_int => {
                let (r, of) = match op {
                    BinOp::Add => self.b.ins().sadd_overflow(a.v, b.v),
                    BinOp::Sub => self.b.ins().ssub_overflow(a.v, b.v),
                    _ => self.b.ins().smul_overflow(a.v, b.v),
                };
                self.trap_if(of, "integer overflow", span);
                Ok(Val { v: r, t: NTy::Int })
            }
            BinOp::Mod if both_int => {
                let z = self.b.ins().icmp_imm(IntCC::Equal, b.v, 0);
                self.trap_if(z, "modulo by zero", span);
                let (r, ovf) = self.guarded_div(a.v, b.v, false);
                self.trap_if(ovf, "integer overflow", span);
                Ok(Val { v: r, t: NTy::Int })
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let x = self.to_f(a);
                let y = self.to_f(b);
                let v = match op {
                    BinOp::Add => self.b.ins().fadd(x, y),
                    BinOp::Sub => self.b.ins().fsub(x, y),
                    _ => self.b.ins().fmul(x, y),
                };
                Ok(Val { v, t: NTy::Float })
            }
            BinOp::Mod => {
                let x = self.to_f(a);
                let y = self.to_f(b);
                let v = self.helper(self.nat.h_fmod, &[x, y]);
                Ok(Val { v, t: NTy::Float })
            }
            _ => Err(Fail::Unsup),
        }
    }

    fn guarded_div(&mut self, a: ir::Value, b: ir::Value, is_div: bool) -> (ir::Value, ir::Value) {
        let m1 = self.b.ins().icmp_imm(IntCC::Equal, b, -1);
        let amin = self.b.ins().icmp_imm(IntCC::Equal, a, i64::MIN);
        let ovf = self.b.ins().band(m1, amin);
        let one = self.b.ins().iconst(types::I64, 1);
        let safe = self.b.ins().select(m1, one, b);
        let r = if is_div {
            let q = self.b.ins().sdiv(a, safe);
            let n = self.b.ins().ineg(a);
            self.b.ins().select(m1, n, q)
        } else {
            let q = self.b.ins().srem(a, safe);
            let zero = self.b.ins().iconst(types::I64, 0);
            self.b.ins().select(m1, zero, q)
        };
        (r, ovf)
    }

    fn helper(&mut self, id: FuncId, args: &[ir::Value]) -> ir::Value {
        let fr = self.nat.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(fr, args);
        self.b.inst_results(inst)[0]
    }

    fn call(&mut self, name: &str, args: Vec<Val>, lits: Vec<Option<i64>>, span: Span) -> Res<Val> {
        if self.locals.contains(name) || self.nat.globals.contains(name) {
            return Err(Fail::Unsup);
        }
        if self.nat.decls.contains_key(name) {
            return self.user_call(name, args, span);
        }
        if BUILTINS.contains(&name) {
            return self.builtin(name, args, lits, span);
        }
        Err(Fail::Unsup)
    }

    fn user_call(&mut self, name: &str, args: Vec<Val>, span: Span) -> Res<Val> {
        let key: Key = (name.to_string(), args.iter().map(|a| a.t).collect());
        let ret = self.nat.callee_ret(&key)?;
        self.facts.calls.push(key.clone());
        if self.mode == Mode::Probe {
            let v = self.dummy(ret);
            return Ok(Val { v, t: ret });
        }
        let p = self.rt_ptr();
        let d = self.b.ins().load(types::I64, MemFlags::trusted(), p, OFF_DEPTH);
        let over = self.b.ins().icmp_imm(IntCC::SignedGreaterThanOrEqual, d, MAX_DEPTH);
        self.trap_if(over, "recursion limit exceeded", span);
        let d1 = self.b.ins().iadd_imm(d, 1);
        self.b.ins().store(MemFlags::trusted(), d1, p, OFF_DEPTH);
        let id = self.nat.ids[&key];
        let fr = self.nat.module.declare_func_in_func(id, self.b.func);
        let argv: Vec<ir::Value> = args.iter().map(|a| a.v).collect();
        let inst = self.b.ins().call(fr, &argv);
        let r = self.b.inst_results(inst)[0];
        let e = self.b.ins().load(types::I64, MemFlags::trusted(), p, OFF_ERR);
        let bad = self.b.ins().icmp_imm(IntCC::NotEqual, e, 0);
        let tb = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(tb);
        self.b.ins().brif(bad, tb, &[], cont, &[]);
        self.b.switch_to_block(tb);
        self.fail_return();
        self.b.switch_to_block(cont);
        self.b.ins().store(MemFlags::trusted(), d, p, OFF_DEPTH);
        Ok(Val { v: r, t: ret })
    }

    fn builtin(&mut self, name: &str, a: Vec<Val>, lits: Vec<Option<i64>>, span: Span) -> Res<Val> {
        let n = a.len();
        match name {
            "append" if n == 2 && a[0].t.is_arr() && a[1].t == a[0].t.elem() => {
                let bits = if a[1].t == NTy::Float { self.b.ins().bitcast(types::I64, MemFlags::new(), a[1].v) } else { a[1].v };
                let ctx = self.rt_ptr();
                let view = self.allocate(self.nat.h_arr_push, &[ctx, a[0].v, bits], span);
                Ok(Val { v: view, t: a[0].t })
            }
            "len" if n == 1 && a[0].t.is_arr() => {
                let v = self.b.ins().load(types::I64, MemFlags::trusted(), a[0].v, 0);
                Ok(Val { v, t: NTy::Int })
            }
            "sum" if n == 1 && a[0].t == NTy::ArrInt => {
                let len = self.b.ins().load(types::I64, MemFlags::trusted(), a[0].v, 0);
                let data = self.b.ins().load(types::I64, MemFlags::trusted(), a[0].v, 8);
                let acc = self.new_var(NTy::Int);
                let k = self.new_var(NTy::Int);
                let zero = self.b.ins().iconst(types::I64, 0);
                self.b.def_var(acc, zero);
                self.b.def_var(k, zero);
                let hdr = self.b.create_block();
                let bod = self.b.create_block();
                let exit = self.b.create_block();
                self.b.ins().jump(hdr, &[]);
                self.b.switch_to_block(hdr);
                let kv = self.b.use_var(k);
                let more = self.b.ins().icmp(IntCC::SignedLessThan, kv, len);
                self.b.ins().brif(more, bod, &[], exit, &[]);
                self.b.switch_to_block(bod);
                let kv = self.b.use_var(k);
                let off = self.b.ins().ishl_imm(kv, 3);
                let addr = self.b.ins().iadd(data, off);
                let x = self.b.ins().load(types::I64, MemFlags::trusted(), addr, 0);
                let av = self.b.use_var(acc);
                let (r, of) = self.b.ins().sadd_overflow(av, x);
                self.trap_if(of, "integer overflow", span);
                self.b.def_var(acc, r);
                let k1 = self.b.ins().iadd_imm(kv, 1);
                self.b.def_var(k, k1);
                self.b.ins().jump(hdr, &[]);
                self.b.switch_to_block(exit);
                let v = self.b.use_var(acc);
                Ok(Val { v, t: NTy::Int })
            }
            "abs" if n == 1 => match a[0].t {
                NTy::Int => {
                    let m = self.b.ins().icmp_imm(IntCC::Equal, a[0].v, i64::MIN);
                    self.trap_if(m, "integer overflow", span);
                    let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, a[0].v, 0);
                    let n = self.b.ins().ineg(a[0].v);
                    let v = self.b.ins().select(neg, n, a[0].v);
                    Ok(Val { v, t: NTy::Int })
                }
                NTy::Float => {
                    let v = self.b.ins().fabs(a[0].v);
                    Ok(Val { v, t: NTy::Float })
                }
                _ => Err(Fail::Unsup),
            },
            "min" | "max" if n == 2 && a[0].t == a[1].t && !a[0].t.is_arr() && a[0].t != NTy::Bool => {
                let is_min = name == "min";
                let (x, y) = (a[0].v, a[1].v);
                let v = if a[0].t == NTy::Int {
                    let cc = if is_min { IntCC::SignedLessThan } else { IntCC::SignedGreaterThan };
                    let c = self.b.ins().icmp(cc, y, x);
                    self.b.ins().select(c, y, x)
                } else {
                    let ux = self.b.ins().fcmp(FloatCC::Unordered, x, x);
                    let uy = self.b.ins().fcmp(FloatCC::Unordered, y, y);
                    let any = self.b.ins().bor(ux, uy);
                    let msg = format!("{} needs values that can be compared", name);
                    self.trap_if(any, &msg, span);
                    let cc = if is_min { FloatCC::LessThan } else { FloatCC::GreaterThan };
                    let c = self.b.ins().fcmp(cc, y, x);
                    self.b.ins().select(c, y, x)
                };
                Ok(Val { v, t: a[0].t })
            }
            _ if n == 1 && !a[0].t.is_arr() && a[0].t != NTy::Bool && MATH_OPS.contains(&name) => {
                let f = self.to_f(a[0]);
                match name {
                    "asin" | "acos" => {
                        let lo = self.b.ins().f64const(-1.0);
                        let hi = self.b.ins().f64const(1.0);
                        let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, f, lo);
                        let le = self.b.ins().fcmp(FloatCC::LessThanOrEqual, f, hi);
                        let ok = self.b.ins().band(ge, le);
                        let bad = self.b.ins().icmp_imm(IntCC::Equal, ok, 0);
                        let msg = format!("{} needs a value between -1 and 1", name);
                        self.trap_if(bad, &msg, span);
                    }
                    "ln" | "log10" | "log2" => {
                        let zero = self.b.ins().f64const(0.0);
                        let gt = self.b.ins().fcmp(FloatCC::GreaterThan, f, zero);
                        let bad = self.b.ins().icmp_imm(IntCC::Equal, gt, 0);
                        let msg = format!("{} of a non-positive number", name);
                        self.trap_if(bad, &msg, span);
                    }
                    _ => {}
                }
                let op = MATH_OPS.iter().position(|m| *m == name).unwrap() as i64;
                let opv = self.b.ins().iconst(types::I64, op);
                let v = self.helper(self.nat.h_math1, &[opv, f]);
                Ok(Val { v, t: NTy::Float })
            }
            "atan2" | "hypot" if n == 2 && a.iter().all(|x| !x.t.is_arr() && x.t != NTy::Bool) => {
                let x = self.to_f(a[0]);
                let y = self.to_f(a[1]);
                let opv = self.b.ins().iconst(types::I64, if name == "atan2" { 0 } else { 1 });
                let v = self.helper(self.nat.h_math2, &[opv, x, y]);
                Ok(Val { v, t: NTy::Float })
            }
            "trunc" if n == 1 => match a[0].t {
                NTy::Int => Ok(a[0]),
                NTy::Float => {
                    self.finite_or_trap(a[0].v, "cannot round float", span);
                    let t = self.b.ins().trunc(a[0].v);
                    let v = self.b.ins().fcvt_to_sint_sat(types::I64, t);
                    Ok(Val { v, t: NTy::Int })
                }
                _ => Err(Fail::Unsup),
            },
            "sign" if n == 1 => match a[0].t {
                NTy::Int => {
                    let pos = self.b.ins().icmp_imm(IntCC::SignedGreaterThan, a[0].v, 0);
                    let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, a[0].v, 0);
                    let p = self.b.ins().uextend(types::I64, pos);
                    let q = self.b.ins().uextend(types::I64, neg);
                    let v = self.b.ins().isub(p, q);
                    Ok(Val { v, t: NTy::Int })
                }
                NTy::Float => {
                    let nan = self.b.ins().fcmp(FloatCC::Unordered, a[0].v, a[0].v);
                    self.trap_if(nan, "sign needs a number that is not NaN", span);
                    let zero = self.b.ins().f64const(0.0);
                    let pos = self.b.ins().fcmp(FloatCC::GreaterThan, a[0].v, zero);
                    let neg = self.b.ins().fcmp(FloatCC::LessThan, a[0].v, zero);
                    let p = self.b.ins().uextend(types::I64, pos);
                    let q = self.b.ins().uextend(types::I64, neg);
                    let v = self.b.ins().isub(p, q);
                    Ok(Val { v, t: NTy::Int })
                }
                _ => Err(Fail::Unsup),
            },
            "clamp" if n == 3 && a.iter().all(|x| !x.t.is_arr() && x.t != NTy::Bool) => {
                if a.iter().all(|x| x.t == NTy::Int) {
                    let bad = self.b.ins().icmp(IntCC::SignedGreaterThan, a[1].v, a[2].v);
                    self.trap_if(bad, "clamp needs lo <= hi", span);
                    let c1 = self.b.ins().icmp(IntCC::SignedGreaterThan, a[1].v, a[0].v);
                    let m = self.b.ins().select(c1, a[1].v, a[0].v);
                    let c2 = self.b.ins().icmp(IntCC::SignedLessThan, a[2].v, m);
                    let v = self.b.ins().select(c2, a[2].v, m);
                    Ok(Val { v, t: NTy::Int })
                } else {
                    let x = self.to_f(a[0]);
                    let lo = self.to_f(a[1]);
                    let hi = self.to_f(a[2]);
                    let ux = self.b.ins().fcmp(FloatCC::Unordered, x, x);
                    let ul = self.b.ins().fcmp(FloatCC::Unordered, lo, lo);
                    let uh = self.b.ins().fcmp(FloatCC::Unordered, hi, hi);
                    let u1 = self.b.ins().bor(ux, ul);
                    let any = self.b.ins().bor(u1, uh);
                    self.trap_if(any, "clamp needs values that can be compared", span);
                    let bad = self.b.ins().fcmp(FloatCC::GreaterThan, lo, hi);
                    self.trap_if(bad, "clamp needs lo <= hi", span);
                    let c1 = self.b.ins().fcmp(FloatCC::LessThan, x, lo);
                    let m = self.b.ins().select(c1, lo, x);
                    let c2 = self.b.ins().fcmp(FloatCC::GreaterThan, x, hi);
                    let v = self.b.ins().select(c2, hi, m);
                    Ok(Val { v, t: NTy::Float })
                }
            }
            "sqrt" if n == 1 && !a[0].t.is_arr() && a[0].t != NTy::Bool => {
                let f = self.to_f(a[0]);
                let zero = self.b.ins().f64const(0.0);
                let ok = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, f, zero);
                let bad = self.b.ins().icmp_imm(IntCC::Equal, ok, 0);
                self.trap_if(bad, "sqrt of a negative number", span);
                let v = self.b.ins().sqrt(f);
                Ok(Val { v, t: NTy::Float })
            }
            "pow" if n == 2 && !a[0].t.is_arr() && !a[1].t.is_arr() && a[0].t != NTy::Bool && a[1].t != NTy::Bool => {
                if a[0].t == NTy::Int && a[1].t == NTy::Int {
                    match lits[1] {
                        Some(k) if k >= 0 => {
                            let p = self.rt_ptr();
                            let st = self.helper(self.nat.h_pow_int, &[p, a[0].v, a[1].v]);
                            let bad = self.b.ins().icmp_imm(IntCC::NotEqual, st, 0);
                            self.trap_if(bad, "integer overflow", span);
                            let p = self.rt_ptr();
                            let v = self.b.ins().load(types::I64, MemFlags::trusted(), p, OFF_TMP);
                            Ok(Val { v, t: NTy::Int })
                        }
                        _ => Err(Fail::Unsup),
                    }
                } else {
                    let x = self.to_f(a[0]);
                    let y = self.to_f(a[1]);
                    let v = self.helper(self.nat.h_powf, &[x, y]);
                    Ok(Val { v, t: NTy::Float })
                }
            }
            "floor" | "ceil" | "round" if n == 1 => match a[0].t {
                NTy::Int => Ok(a[0]),
                NTy::Float => {
                    let f = a[0].v;
                    let r = self.finite_or_trap(f, "cannot round float", span);
                    let _ = r;
                    let rounded = match name {
                        "floor" => self.b.ins().floor(f),
                        "ceil" => self.b.ins().ceil(f),
                        _ => self.helper(self.nat.h_round, &[f]),
                    };
                    let v = self.b.ins().fcvt_to_sint_sat(types::I64, rounded);
                    Ok(Val { v, t: NTy::Int })
                }
                _ => Err(Fail::Unsup),
            },
            "idiv" if n == 2 && a[0].t == NTy::Int && a[1].t == NTy::Int => {
                let z = self.b.ins().icmp_imm(IntCC::Equal, a[1].v, 0);
                self.trap_if(z, "division by zero", span);
                let (r, ovf) = self.guarded_div(a[0].v, a[1].v, true);
                self.trap_if(ovf, "integer overflow", span);
                Ok(Val { v: r, t: NTy::Int })
            }
            "int" if n == 1 => match a[0].t {
                NTy::Int => Ok(a[0]),
                NTy::Bool => {
                    let v = self.b.ins().uextend(types::I64, a[0].v);
                    Ok(Val { v, t: NTy::Int })
                }
                NTy::Float => {
                    self.finite_or_trap(a[0].v, "cannot convert float to int", span);
                    let t = self.b.ins().trunc(a[0].v);
                    let v = self.b.ins().fcvt_to_sint_sat(types::I64, t);
                    Ok(Val { v, t: NTy::Int })
                }
                _ => Err(Fail::Unsup),
            },
            "float" if n == 1 => match a[0].t {
                NTy::Int => {
                    let v = self.b.ins().fcvt_from_sint(types::F64, a[0].v);
                    Ok(Val { v, t: NTy::Float })
                }
                NTy::Float => Ok(a[0]),
                _ => Err(Fail::Unsup),
            },
            _ => Err(Fail::Unsup),
        }
    }

    fn finite_or_trap(&mut self, f: ir::Value, msg: &str, span: Span) -> ir::Value {
        let a = self.b.ins().fabs(f);
        let inf = self.b.ins().f64const(f64::INFINITY);
        let fin = self.b.ins().fcmp(FloatCC::LessThan, a, inf);
        let bad = self.b.ins().icmp_imm(IntCC::Equal, fin, 0);
        self.trap_if(bad, msg, span);
        fin
    }
}

#[cfg(test)]
mod tests {
    use crate::interp::Interp;
    use crate::lexer::lex;
    use crate::parser::parse;
    use crate::vm::{run_program_stats, run_program_with};

    type Outcome = (String, Option<String>);

    fn run3(src: &str) -> (Outcome, Outcome, Outcome, u64) {
        let src = src.to_string();
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn(move || {
                let prog = parse(lex(&src).expect("lex")).expect("parse");
                let mut it = Interp::new(true);
                let r = it.run(&prog);
                let a = (it.take_output_any(), r.err().map(|e| e.msg));
                let (r, out) = run_program_with(&prog, true, false);
                let b = (out, r.err().map(|e| e.msg));
                let (r, out, calls) = run_program_stats(&prog, true, true);
                let c = (out, r.err().map(|e| e.msg));
                (a, b, c, calls)
            })
            .unwrap()
            .join()
            .unwrap()
    }

    fn agree(name: &str, src: &str, expect_native: bool) {
        let (a, b, c, calls) = run3(src);
        assert_eq!(a, c, "native disagrees with interpreter on `{}`\n{}", name, src);
        assert_eq!(b, c, "native disagrees with VM on `{}`\n{}", name, src);
        if expect_native {
            assert!(calls > 0, "native tier was not used for `{}`\n{}", name, src);
        } else {
            assert_eq!(calls, 0, "native tier was used for `{}` but should have fallen back\n{}", name, src);
        }
    }

    fn p(body: &str, call: &str) -> String {
        format!("{}\n\nprint({})\n", body, call)
    }

    #[test]
    fn scalar_functions_run_natively_and_agree() {
        let cases: Vec<(&str, String)> = vec![
            ("fib", p("fn fib(n)\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)", "fib(20)")),
            ("collatz", p("fn collatz(n)\n    steps = 0\n    x = n\n    while x != 1\n        if x % 2 == 0\n            x = idiv(x, 2)\n        else\n            x = 3 * x + 1\n        steps = steps + 1\n    steps", "collatz(27)")),
            ("float arithmetic", p("fn f(x)\n    x * 2.5 - 1 / 3 + x % 2", "f(7.5)")),
            ("int division is float", p("fn f(a, b)\n    a / b", "f(7, 2)")),
            ("int modulo signs", p("fn f(a, b)\n    a % b", "f(-7, 3)")),
            ("mixed int float", p("fn f(a, b)\n    a + b * 2", "f(1, 2.5)")),
            ("comparisons mixed", p("fn f(a, b)\n    a < b and a != b or a == b", "f(1, 1.5)")),
            ("float equality int", p("fn f(a, b)\n    a == b", "f(1, 1.0)")),
            ("bool param", p("fn f(a, n)\n    if a\n        n + 1\n    else\n        n - 1", "f(true, 5)")),
            ("not", p("fn f(a)\n    not a", "f(false)")),
            ("nan compare", p("fn f(x)\n    y = x - x\n    z = x / y - x / y\n    z == z", "f(0.0)")),
            ("nan ne", p("fn f(x)\n    z = (x / x) - (x / x)\n    z != z", "f(0.0)")),
            ("for range", p("fn f(n)\n    t = 0\n    for i in range(n)\n        t = t + i * i\n    t", "f(100)")),
            ("for range step", p("fn f(a, b)\n    t = 0\n    for i in range(a, b, -3)\n        t = t + i\n    t", "f(20, 0)")),
            ("range empty", p("fn f(n)\n    t = 7\n    for i in range(n, 0)\n        t = t + i\n    t", "f(5)")),
            ("abs int", p("fn f(x)\n    abs(x)", "f(-9)")),
            ("abs float", p("fn f(x)\n    abs(x)", "f(-9.5)")),
            ("min max int", p("fn f(a, b)\n    min(a, b) * 100 + max(a, b)", "f(3, 8)")),
            ("min max float", p("fn f(a, b)\n    min(a, b) + max(a, b) * 10", "f(3.5, 8.25)")),
            ("sqrt", p("fn f(x)\n    sqrt(x)", "f(2)")),
            ("sqrt float", p("fn f(x)\n    sqrt(x * 3.0)", "f(2.0)")),
            ("pow literal", p("fn f(x)\n    pow(x, 5)", "f(7)")),
            ("pow float", p("fn f(x)\n    pow(x, 0.5)", "f(9.0)")),
            ("floor ceil round", p("fn f(x)\n    floor(x) * 10000 + ceil(x) * 100 + round(x)", "f(-2.5)")),
            ("round half", p("fn f(x)\n    round(x)", "f(2.5)")),
            ("int of float", p("fn f(x)\n    int(x) + int(true)", "f(-7.9)")),
            ("float of int", p("fn f(x)\n    float(x) / 2", "f(5)")),
            ("neg", p("fn f(x)\n    -x + -(x * 2)", "f(4)")),
            ("pipe", p("fn sq(x)\n    x * x\n\nfn add(a, b)\n    a + b", "3 |> sq |> add(4)")),
            ("mutual recursion", p("fn even(n)\n    if n == 0\n        return true\n    odd(n - 1)\n\nfn odd(n)\n    if n == 0\n        return false\n    even(n - 1)", "even(101)")),
            ("call chain types", p("fn half(x)\n    x / 2\n\nfn f(n)\n    half(n) + half(half(n))", "f(10)")),
            ("let annotated", p("fn f(x)\n    let y: int = x + 1\n    y * 2", "f(4)")),
            ("annotated param called with int", p("fn f(x: float)\n    x * 2", "f(3)")),
            ("nested loops", p("fn f(n)\n    t = 0\n    for i in range(n)\n        for j in range(i)\n            if (i + j) % 3 == 0\n                t = t + 1\n    t", "f(60)")),
            ("early return in loop", p("fn f(n)\n    i = 0\n    while true\n        if i * i > n\n            return i\n        i = i + 1\n    0", "f(1000)")),
            ("deep recursion", p("fn down(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1", "down(9000)")),
        ];
        for (name, src) in &cases {
            agree(name, src, true);
        }
    }

    #[test]
    fn native_errors_match_the_interpreter() {
        let cases: Vec<(&str, String)> = vec![
            ("add overflow", p("fn f(x)\n    x + 1", "f(9223372036854775807)")),
            ("sub overflow", p("fn f(x)\n    x - 1", "f(-9223372036854775807 - 1)")),
            ("mul overflow", p("fn f(x)\n    x * 3037000500", "f(3037000500)")),
            ("mod by zero", p("fn f(a, b)\n    a % b", "f(5, 0)")),
            ("mod min by -1", p("fn f(a, b)\n    a % b", "f(-9223372036854775807 - 1, -1)")),
            ("mod by -1", p("fn f(a, b)\n    a % b", "f(5, -1)")),
            ("idiv zero", p("fn f(a, b)\n    idiv(a, b)", "f(5, 0)")),
            ("idiv min by -1", p("fn f(a, b)\n    idiv(a, b)", "f(-9223372036854775807 - 1, -1)")),
            ("idiv by -1", p("fn f(a, b)\n    idiv(a, b)", "f(9, -1)")),
            ("idiv negative", p("fn f(a, b)\n    idiv(a, b)", "f(-7, 2)")),
            ("neg min", p("fn f(x)\n    -x", "f(-9223372036854775807 - 1)")),
            ("abs min", p("fn f(x)\n    abs(x)", "f(-9223372036854775807 - 1)")),
            ("sqrt negative", p("fn f(x)\n    sqrt(x)", "f(-1)")),
            ("pow overflow", p("fn f(x)\n    pow(x, 70)", "f(3)")),
            ("pow big exponent", p("fn f(x)\n    pow(x, 99999999999)", "f(1)")),
            ("round infinity", p("fn f(x)\n    round(x / 0.0)", "f(1.0)")),
            ("int of nan", p("fn f(x)\n    y = x / 0.0\n    int(y - y)", "f(0.0)")),
            ("min nan", p("fn f(x)\n    y = x / 0.0\n    min(y - y, 1.0)", "f(0.0)")),
            ("recursion limit native", p("fn f(n)\n    if n < 0\n        return 0\n    f(n + 1)", "f(0)")),
            ("recursion depth exact", p("fn down(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1", "down(9999)")),
            ("recursion depth exact plus one", p("fn down(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1", "down(10000)")),
            ("range too large", p("fn f(n)\n    t = 0\n    for i in range(n)\n        t = t + 1\n    t", "f(20000000)")),
            ("range step zero", p("fn f(n)\n    t = 0\n    for i in range(0, n, 0)\n        t = t + 1\n    t", "f(5)")),
            ("error inside nested call", p("fn g(x)\n    10 / x + idiv(1, 0)\n\nfn f(x)\n    g(x) + 1", "f(2)")),
            ("overflow after output", "print(1)\n\nfn f(x)\n    x * x\n\nprint(f(4611686018427387904))\nprint(2)\n".to_string()),
        ];
        for (name, src) in &cases {
            agree(name, src, true);
        }
    }

    #[test]
    fn unsupported_code_falls_back_without_changing_behavior() {
        let cases: Vec<(&str, String)> = vec![
            ("array returned", p("fn f(xs)\n    xs", "len(f([1, 2, 3]))")),
            ("array assigned", p("fn f(xs)\n    ys = xs\n    len(ys)", "f([1, 2])")),
            ("array arithmetic", p("fn f(xs)\n    sum(xs * 2)", "f([1, 2])")),
            ("float array sum", p("fn f(xs)\n    sum(xs)", "f([1.5, 2.5])")),
            ("mixed array", p("fn f(xs)\n    len(xs) + xs[0]", "f([1, 2.5])")),
            ("string array", p("fn f(xs)\n    len(xs)", "f([\"a\", \"b\"])")),
            ("string result", p("fn f(x)\n    str(x)", "f(3)")),
            ("print inside", "fn f(x)\n    print(x)\n    x\n\nprint(f(3))\n".to_string()),
            ("reads global", "g = 5\n\nfn f(x)\n    x + g\n\nprint(f(1))\n".to_string()),
            ("read before assign", "fn f(x)\n    y = z\n    z = 2\n    y\n\nz = 9\nprint(f(1))\n".to_string()),
            ("mixed branch types", p("fn f(x)\n    if x > 0\n        1\n    else\n        2.5", "f(1)")),
            ("shadowed builtin", p("fn max(a, b)\n    a\n\nfn f(x)\n    max(x, 9)", "f(1)")),
            ("pow int variable exponent", p("fn f(a, b)\n    pow(a, b)", "f(2, 3)")),
            ("match", p("fn f(n)\n    match n\n        0 => 1\n        _ => 2", "f(0)")),
            ("returns unit", "fn f(x)\n    y = x\n\nprint(f(1))\n".to_string()),
            ("variable type changes", p("fn f(x)\n    y = 1\n    y = 2.5\n    y + x", "f(1)")),
            ("min mixed", p("fn f(a, b)\n    max(a, b)", "f(1, 0.5)")),
            ("bool compare", p("fn f(a, b)\n    a < b", "f(true, false)")),
        ];
        for (name, src) in &cases {
            let (a, b, c, calls) = run3(src);
            assert_eq!(a, c, "native disagrees with interpreter on `{}`\n{}", name, src);
            assert_eq!(b, c, "native disagrees with VM on `{}`\n{}", name, src);
            let _ = calls;
        }
        let (_, _, _, calls) = run3(&p("fn f(xs)\n    len(xs) + xs[0]", "f([1, 2.5])"));
        assert_eq!(calls, 0);
    }

    #[test]
    fn specialization_is_keyed_on_runtime_types() {
        let src = "fn sq(x)\n    x * x\n\nprint(sq(3), sq(2.5), sq(-4), sq(0.5))\nprint(sq(true))\n";
        agree("same function with several types", src, true);
        let src2 = "fn f(a)\n    a + 1\n\nprint(f(1))\nprint(f(\"x\"))\n";
        let (a, b, c, _) = run3(src2);
        assert_eq!(a, c);
        assert_eq!(b, c);
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn pick(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn num_expr(r: &mut Rng, depth: u32, vars: &[&str], float: bool) -> String {
        if depth == 0 || r.pick(4) == 0 {
            return match r.pick(5) {
                0 => if float { format!("{}.{}", r.pick(9), r.pick(10)) } else { format!("{}", r.pick(20) as i64 - 6) },
                1 => if float { format!("{}.5", r.pick(30)) } else { "9223372036854775807".to_string() },
                _ => vars[r.pick(vars.len())].to_string(),
            };
        }
        let a = num_expr(r, depth - 1, vars, float);
        let b = num_expr(r, depth - 1, vars, float);
        if float {
            match r.pick(11) {
                0 => format!("({} + {})", a, b),
                1 => format!("({} - {})", a, b),
                2 => format!("({} * {})", a, b),
                3 => format!("({} / {})", a, b),
                4 => format!("({} % {})", a, b),
                5 => format!("abs({})", a),
                6 => format!("min({}, {})", a, b),
                7 => format!("max({}, {})", a, b),
                8 => format!("sqrt(abs({}))", a),
                9 => format!("float(floor({}))", a),
                _ => format!("(-{})", a),
            }
        } else {
            match r.pick(12) {
                0 => format!("({} + {})", a, b),
                1 => format!("({} - {})", a, b),
                2 => format!("({} * {})", a, b),
                3 => format!("({} % {})", a, b),
                4 => format!("abs({})", a),
                5 => format!("min({}, {})", a, b),
                6 => format!("max({}, {})", a, b),
                7 => format!("idiv({}, {})", a, b),
                8 => format!("int({} / {})", a, b),
                9 => format!("floor({} / 2)", a),
                10 => format!("pow(abs({}) % 50, 3)", a),
                _ => format!("(-{})", a),
            }
        }
    }

    fn bool_expr(r: &mut Rng, depth: u32, vars: &[&str], float: bool) -> String {
        let a = num_expr(r, depth.min(2), vars, float);
        let b = num_expr(r, depth.min(2), vars, float);
        let op = ["<", "<=", ">", ">=", "==", "!="][r.pick(6)];
        let c = format!("{} {} {}", a, op, b);
        match r.pick(4) {
            0 => format!("({} and {} < 3)", c, b),
            1 => format!("({} or {} > 100)", c, a),
            2 => format!("(not ({}))", c),
            _ => format!("({})", c),
        }
    }

    #[test]
    fn random_scalar_programs_agree() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        let mut engaged = 0;
        for i in 0..400 {
            let float = i % 2 == 1;
            let vars = ["a", "b", "t"];
            let e1 = num_expr(&mut r, 3, &vars[..2], float);
            let e2 = num_expr(&mut r, 3, &vars, float);
            let cond = bool_expr(&mut r, 2, &vars, float);
            let n = 1 + r.pick(6);
            let arg = |r: &mut Rng| {
                if float {
                    format!("{}.{}", r.pick(20) as i64 - 5, r.pick(10))
                } else {
                    match r.pick(4) {
                        0 => format!("{}", r.pick(30) as i64 - 10),
                        1 => format!("{}", r.pick(5)),
                        2 => "9223372036854775806".to_string(),
                        _ => format!("{}", r.pick(1000)),
                    }
                }
            };
            let mut src = String::new();
            src.push_str("fn g(a, b)\n");
            src.push_str(&format!("    t = {}\n", e1));
            src.push_str(&format!("    for i in range({})\n", n));
            src.push_str(&format!("        if {}\n            t = {}\n", cond, e2));
            src.push_str("    t\n\n");
            src.push_str("fn h(a, b)\n    if a < b\n        return g(a, b)\n    g(b, a) + g(a, a)\n\n");
            for _ in 0..3 {
                let (x, y) = (arg(&mut r), arg(&mut r));
                src.push_str(&format!("print(h({}, {}))\n", x, y));
            }
            let (a, b, c, calls) = run3(&src);
            assert_eq!(a, c, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(b, c, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 250, "random programs rarely reached the native tier ({} of 400)", engaged);
    }

    #[test]
    fn top_level_loops_run_natively_and_leave_the_same_state() {
        let cases: Vec<(&str, &str)> = vec![
            ("plain while", "total = 0\ni = 0\nwhile i < 1000\n    if i % 3 == 0\n        total = total + i\n    i = i + 1\nprint(total, i)\n"),
            ("for range state", "t = 0\nfor k in range(10)\n    t = t + k\nprint(t, k)\n"),
            ("var first assigned inside loop", "best = 0\nfor n in range(1, 50)\n    s = n * n % 7\n    if s > best\n        best = s\nprint(best, s, n)\n"),
            ("zero iterations leaves unset", "t = 5\nfor k in range(0)\n    u = 1\n    t = t + 1\nprint(t)\nprint(u)\n"),
            ("zero iterations while", "i = 10\nwhile i < 5\n    z = 1\n    i = i + 1\nprint(i)\nprint(z)\n"),
            ("float globals", "x = 1.5\ni = 0\nwhile i < 10\n    x = x * 1.5 + i\n    i = i + 1\nprint(x, i)\n"),
            ("bool global", "flag = false\ni = 0\nwhile i < 5\n    flag = not flag\n    i = i + 1\nprint(flag)\n"),
            ("calls native function", "fn sq(x)\n    x * x\n\ns = 0\nfor i in range(100)\n    s = s + sq(i)\nprint(s)\n"),
            ("two loops in sequence", "a = 0\nfor i in range(5)\n    a = a + i\nb = 0\nwhile b < a\n    b = b + 3\nprint(a, b, i)\n"),
            ("nested loops", "c = 0\nfor i in range(20)\n    for j in range(i)\n        c = c + j % 4\nprint(c)\n"),
            ("loop variable reused", "i = 99\nfor i in range(3)\n    pass_ = i\nprint(i, pass_)\n"),
            ("type stays", "x = 1\nwhile x < 100\n    x = x * 2\nprint(x)\n"),
            ("step range", "t = 0\nfor k in range(10, 0, -2)\n    t = t * 10 + k\nprint(t)\n"),
            ("array global falls back", "xs = [1, 2, 3]\nt = 0\nfor i in range(len(xs))\n    t = t + xs[i]\nprint(t)\n"),
            ("print inside", "for i in range(3)\n    print(i)\n"),
            ("int to float conflict falls back", "x = 1\nfor i in range(3)\n    x = x + 0.5\nprint(x)\n"),
            ("overflow mid loop", "x = 1\nfor i in range(100)\n    x = x * 10\nprint(x)\n"),
            ("overflow keeps earlier output", "print(1)\nx = 1\nwhile true\n    x = x * 7\nprint(2)\n"),
            ("division by zero in loop", "t = 0\nfor i in range(5)\n    t = t + idiv(10, 3 - i)\nprint(t)\n"),
            ("range too large", "t = 0\nfor i in range(20000000)\n    t = t + 1\nprint(t)\n"),
            ("recursion limit from loop", "fn f(n)\n    if n < 0\n        return 0\n    f(n + 1)\n\nfor i in range(1)\n    z = f(0)\n"),
        ];
        let mut engaged = 0;
        for (name, src) in &cases {
            let (a, b, c, calls) = run3(src);
            assert_eq!(a, c, "native vs interpreter on `{}`\n{}", name, src);
            assert_eq!(b, c, "native vs VM on `{}`\n{}", name, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged >= 16, "only {} loop programs reached native", engaged);
        for (name, src) in [
            ("mixed array global falls back", "xs = [1, 2.5, 3]\nt = 0.0\nfor i in range(len(xs))\n    t = t + xs[i]\nprint(t)\n"),
            ("interpolated string falls back", "for i in range(3)\n    print(\"i = {i}\")\n"),
        ] {
            let (_, _, _, calls) = run3(src);
            assert_eq!(calls, 0, "`{}` should not run natively", name);
        }
        let (_, _, _, calls) = run3("t = 0\ni = 0\nwhile i < 10\n    t = t + i\n    i = i + 1\nprint(t)\n");
        assert!(calls > 0);
    }

    #[test]
    fn random_loop_programs_agree() {
        let mut r = Rng(0x1234_5678_9abc_def1);
        let mut engaged = 0;
        for i in 0..200 {
            let float = i % 2 == 1;
            let vars = ["a", "b", "t"];
            let init = if float { "0.5" } else { "1" };
            let e1 = num_expr(&mut r, 3, &vars, float);
            let cond = bool_expr(&mut r, 2, &vars, float);
            let n = 1 + r.pick(40);
            let mut src = String::new();
            src.push_str(&format!("a = {}\nb = {}\nt = {}\n", init, init, init));
            src.push_str(&format!("for i in range({})\n", n));
            src.push_str(&format!("    if {}\n        t = {}\n    else\n        a = {}\n    b = b + {}\n", cond, e1, num_expr(&mut r, 2, &vars, float), init));
            src.push_str("print(a, b, t, i)\n");
            let (x, y, z, calls) = run3(&src);
            assert_eq!(x, z, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(y, z, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 120, "only {} of 200 random loops reached native", engaged);
    }

    #[test]
    fn arrays_are_read_natively_and_agree() {
        let cases: Vec<(&str, String)> = vec![
            ("len", p("fn f(xs)\n    len(xs)", "f([4, 5, 6])")),
            ("len empty", p("fn f(xs)\n    len(xs)", "f([])")),
            ("index", p("fn f(xs, i)\n    xs[i] * 2", "f([4, 5, 6], 1)")),
            ("float index", p("fn f(xs, i)\n    xs[i] * 0.5", "f([4.0, 5.5, 6.0], 2)")),
            ("sum int", p("fn f(xs)\n    sum(xs)", "f(range(1, 1001))")),
            ("sum empty", p("fn f(xs)\n    sum(xs)", "f([])")),
            ("sum overflow", p("fn f(xs)\n    sum(xs)", "f([9223372036854775807, 1])")),
            ("for over array", p("fn f(xs)\n    t = 0\n    for v in xs\n        t = t + v * v\n    t", "f(range(1, 101))")),
            ("for over float array", p("fn f(xs)\n    t = 0.0\n    for v in xs\n        t = t + v / 2\n    t", "f([1.5, 2.5, 4.0])")),
            ("for over empty", p("fn f(xs)\n    t = 7\n    for v in xs\n        t = t + 1\n    t", "f([])")),
            ("index out of range", p("fn f(xs, i)\n    xs[i]", "f([1, 2, 3], 3)")),
            ("negative index", p("fn f(xs, i)\n    xs[i]", "f([1, 2, 3], -1)")),
            ("index into empty", p("fn f(xs)\n    xs[0]", "f([])")),
            ("array to inner call", p("fn first(xs)\n    xs[0]\n\nfn f(xs)\n    first(xs) + len(xs)", "f([10, 20])")),
            ("two arrays", p("fn dot(a, b)\n    t = 0\n    for i in range(len(a))\n        t = t + a[i] * b[i]\n    t", "dot([1, 2, 3], [4, 5, 6])")),
            ("two float arrays", p("fn dot(a, b)\n    t = 0.0\n    for i in range(len(a))\n        t = t + a[i] * b[i]\n    t", "dot([1.5, 2.0], [4.0, 0.5])")),
            ("binary search", p("fn find(xs, t)\n    lo = 0\n    hi = len(xs) - 1\n    while lo <= hi\n        mid = idiv(lo + hi, 2)\n        if xs[mid] == t\n            return mid\n        if xs[mid] < t\n            lo = mid + 1\n        else\n            hi = mid - 1\n    -1", "find(range(0, 1000, 3), 2997) + find(range(0, 1000, 3), 5)")),
            ("same array many calls", "fn at(xs, i)\n    xs[i]\n\nxs = range(1, 2001)\nt = 0\nfor i in range(2000)\n    t = t + at(xs, i)\nprint(t)\n".to_string()),
            ("different arrays same shape", "fn s(xs)\n    sum(xs)\n\nprint(s([1, 2]), s([3, 4]), s(append([1], 5)), s(range(10)))\n".to_string()),
            ("int then float array", "fn s(xs)\n    t = xs[0]\n    for v in xs\n        t = t + v\n    t\n\nprint(s([1, 2]), s([1.5, 2.5]))\n".to_string()),
            ("array element max", p("fn mx(xs)\n    m = xs[0]\n    for v in xs\n        if v > m\n            m = v\n    m", "mx([3, 9, 2, 7])")),
        ];
        for (name, src) in &cases {
            agree(name, src, true);
        }
    }

    #[test]
    fn array_loops_at_top_level_agree() {
        let cases: Vec<(&str, &str)> = vec![
            ("sum loop", "xs = range(1, 1001)\ntotal = 0\nfor v in xs\n    total = total + v * 2\nprint(total)\n"),
            ("index loop", "xs = [3, 1, 4, 1, 5, 9, 2, 6]\nbest = 0\ni = 0\nwhile i < len(xs)\n    if xs[i] > best\n        best = xs[i]\n    i = i + 1\nprint(best, i)\n"),
            ("float loop", "xs = [1.5, 2.5, 3.5]\nt = 0.0\nfor v in xs\n    t = t + v\nprint(t, v)\n"),
            ("empty array", "xs = []\nt = 0\nfor v in xs\n    t = t + 1\nprint(t)\nprint(v)\n"),
            ("out of range in loop", "xs = [1, 2, 3]\nt = 0\nfor i in range(5)\n    t = t + xs[i]\nprint(t)\n"),
            ("array var reassigned", "xs = [1, 2]\nfor i in range(3)\n    xs = append(xs, i)\nprint(xs)\n"),
            ("two arrays", "a = [1, 2, 3]\nb = [4, 5, 6]\nt = 0\nfor i in range(3)\n    t = t + a[i] * b[i]\nprint(t)\n"),
        ];
        for (name, src) in &cases {
            let (a, b, c, _) = run3(src);
            assert_eq!(a, c, "native vs interpreter on `{}`\n{}", name, src);
            assert_eq!(b, c, "native vs VM on `{}`\n{}", name, src);
        }
        for src in [cases[0].1, cases[1].1, cases[2].1, cases[5].1, cases[6].1] {
            let (_, _, _, calls) = run3(src);
            assert!(calls > 0, "should run natively:\n{}", src);
        }
    }

    #[test]
    fn random_array_programs_agree() {
        let mut r = Rng(0x0dd_ba11_cafe);
        let mut engaged = 0;
        for i in 0..200 {
            let float = i % 2 == 1;
            let n = r.pick(12);
            let elems: Vec<String> = (0..n)
                .map(|_| if float { format!("{}.{}", r.pick(50) as i64 - 10, r.pick(10)) } else { format!("{}", r.pick(100) as i64 - 30) })
                .collect();
            let arr = format!("[{}]", elems.join(", "));
            let idx = r.pick(15) as i64 - 2;
            let vars = ["t", "v"];
            let e = num_expr(&mut r, 2, &vars, float);
            let init = if float { "0.0" } else { "0" };
            let mut src = String::new();
            src.push_str(&format!("fn g(xs, k)\n    t = {}\n    for v in xs\n        t = {}\n    t + xs[k] + len(xs)\n\n", init, e));
            src.push_str("fn h(xs)\n    if len(xs) == 0\n        return 0\n    g(xs, len(xs) - 1)\n\n");
            src.push_str(&format!("xs = {}\nprint(h(xs))\nprint(g(xs, {}))\n", arr, idx));
            let (a, b, c, calls) = run3(&src);
            assert_eq!(a, c, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(b, c, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 120, "only {} of 200 random array programs reached native", engaged);
    }

    #[test]
    fn printing_from_native_code_matches() {
        let cases: Vec<(&str, String)> = vec![
            ("print ints in loop", "for i in range(5)\n    print(i, i * i)\nprint(\"done\")\n".to_string()),
            ("print floats", "x = 0.5\nfor i in range(4)\n    print(x)\n    x = x * 3.0\nprint(x)\n".to_string()),
            ("print bools", "i = 0\nwhile i < 3\n    print(i % 2 == 0, not (i == 1))\n    i = i + 1\n".to_string()),
            ("print strings and numbers", "for i in range(3)\n    print(\"item\", i, \"=\", i * 1.5, true)\n".to_string()),
            ("print empty", "for i in range(2)\n    print()\nprint(1)\n".to_string()),
            ("write", "for i in range(4)\n    write(i)\nprint(\"\")\n".to_string()),
            ("write string", "for i in range(3)\n    write(\"ab\")\nprint(\"!\")\n".to_string()),
            ("inf and nan", "x = 1.0\nfor i in range(3)\n    y = x / 0.0\n    print(y, y - y, -y)\n".to_string()),
            ("big numbers", "x = 1\nfor i in range(12)\n    x = x * 100\n    print(x, x * 1.5)\n".to_string()),
            ("unicode string", "for i in range(2)\n    print(\"héllo ✓\", i)\n".to_string()),
            ("print in function", "fn show(n)\n    print(\"n =\", n)\n    n * 2\n\nprint(show(4) + show(5))\n".to_string()),
            ("print in recursion", "fn down(n)\n    print(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1\n\nprint(down(4))\n".to_string()),
            ("output before error", "fn f(x)\n    print(\"start\", x)\n    y = x * 4611686018427387904\n    print(\"unreachable\")\n    y\n\nprint(\"a\")\nprint(f(3))\nprint(\"b\")\n".to_string()),
            ("loop output before error", "x = 1\nfor i in range(100)\n    print(i, x)\n    x = x * 10\n".to_string()),
            ("args evaluated before printing", "fn f(x)\n    print(x, x * 4611686018427387904)\n    x\n\nprint(f(3))\n".to_string()),
            ("mixed vm and native output", "print(\"vm 1\")\nfn sq(x)\n    print(\"sq\", x)\n    x * x\n\nprint(sq(3))\nprint(\"vm 2\")\nprint(sq(4))\n".to_string()),
            ("many lines", "for i in range(3000)\n    print(i)\n".to_string()),
            ("print negative zero", "x = 0.0\nfor i in range(2)\n    print(-x, x * -1.0)\n".to_string()),
        ];
        for (name, src) in &cases {
            agree(name, src, true);
        }
        for (name, src) in [
            ("print array", "for i in range(2)\n    print([1, 2], i)\n"),
            ("print as value", "fn f(x)\n    print(x)\n\nprint(f(1))\n"),
            ("eprint", "for i in range(2)\n    eprint(i)\n"),
        ] {
            let (a, b, c, calls) = run3(src);
            assert_eq!(a, c, "native vs interpreter on `{}`", name);
            assert_eq!(b, c, "native vs VM on `{}`", name);
            assert_eq!(calls, 0, "`{}` should not run natively", name);
        }
    }

    #[test]
    fn random_printing_programs_agree() {
        let mut r = Rng(0xfeed_f00d_1234);
        let mut engaged = 0;
        for i in 0..150 {
            let float = i % 2 == 1;
            let vars = ["a", "t"];
            let e = num_expr(&mut r, 3, &vars, float);
            let cond = bool_expr(&mut r, 2, &vars, float);
            let init = if float { "1.5" } else { "2" };
            let n = 1 + r.pick(12);
            let src = format!(
                "fn g(a)\n    t = {init}\n    for i in range({n})\n        t = {e}\n        if {cond}\n            print(\"tick\", i, t, {cond})\n        write(i)\n    print()\n    t\n\nprint(g({init}))\nprint(g({init}) == g({init}))\n",
                init = init, n = n, e = e, cond = cond
            );
            let (a, b, c, calls) = run3(&src);
            assert_eq!(a, c, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(b, c, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 90, "only {} of 150 random printing programs reached native", engaged);
    }

    #[test]
    fn break_and_continue_agree_on_every_engine() {
        let native_cases: Vec<(&str, String)> = vec![
            ("while break", p("fn f(n)\n    i = 0\n    while true\n        i = i + 1\n        if i * i > n\n            break\n    i", "f(1000)")),
            ("while continue", p("fn f(n)\n    i = 0\n    t = 0\n    while i < n\n        i = i + 1\n        if i % 3 == 0\n            continue\n        t = t + i\n    t", "f(100)")),
            ("range break continue", p("fn f(n)\n    t = 0\n    for i in range(n)\n        if i % 3 == 0\n            continue\n        if i > 40\n            break\n        t = t + i\n    t", "f(100)")),
            ("range break first", p("fn f(n)\n    t = 5\n    for i in range(n)\n        break\n    t", "f(10)")),
            ("range continue all", p("fn f(n)\n    t = 5\n    for i in range(n)\n        continue\n    t", "f(10)")),
            ("array loop break", p("fn f(xs)\n    t = 0\n    for v in xs\n        if v < 0\n            break\n        t = t + v\n    t", "f([3, 4, -1, 100])")),
            ("array loop continue", p("fn f(xs)\n    t = 0\n    for v in xs\n        if v < 0\n            continue\n        t = t + v\n    t", "f([3, -4, 5, -1, 100])")),
            ("nested inner break", p("fn f(n)\n    t = 0\n    for i in range(n)\n        for j in range(n)\n            if j > i\n                break\n            t = t + 1\n    t", "f(20)")),
            ("nested outer break from inner flag", p("fn f(n)\n    t = 0\n    done = false\n    for i in range(n)\n        for j in range(n)\n            if i * j > 30\n                done = true\n                break\n            t = t + 1\n        if done\n            break\n    t", "f(20)")),
            ("break then return after loop", p("fn find(n)\n    r = -1\n    for i in range(2, n)\n        if n % i == 0\n            r = i\n            break\n    r", "find(91) + find(97)")),
            ("is prime", p("fn prime(n)\n    if n < 2\n        return false\n    i = 2\n    while i * i <= n\n        if n % i == 0\n            return false\n        i = i + 1\n    true\n\nfn count(n)\n    c = 0\n    for k in range(n)\n        if not prime(k)\n            continue\n        c = c + 1\n    c", "count(200)")),
            ("break with float", p("fn f(x)\n    t = x\n    while true\n        t = t * 1.5\n        if t > 100.0\n            break\n    t", "f(1.0)")),
            ("top level while", "i = 0\ntotal = 0\nwhile true\n    i = i + 1\n    if i > 10\n        break\n    if i % 2 == 0\n        continue\n    total = total + i\nprint(i, total)\n".to_string()),
            ("top level for range", "t = 0\nfor i in range(100)\n    if i == 50\n        break\n    if i % 2 == 1\n        continue\n    t = t + i\nprint(t, i)\n".to_string()),
            ("top level array loop", "xs = range(1, 100)\nt = 0\nfor v in xs\n    if v % 7 == 0\n        continue\n    if v > 60\n        break\n    t = t + v\nprint(t, v)\n".to_string()),
            ("loop var after break", "for i in range(10)\n    if i == 4\n        break\nprint(i)\n".to_string()),
            ("unset after zero iterations", "for i in range(0)\n    break\nprint(\"ok\")\n".to_string()),
            ("print and break", "for i in range(10)\n    print(i)\n    if i == 3\n        break\n".to_string()),
        ];
        for (name, src) in &native_cases {
            agree(name, src, true);
        }
        let vm_cases: Vec<(&str, String)> = vec![
            ("break over string loop", "for c in \"hello\"\n    if c == \"l\"\n        break\n    print(c)\n".to_string()),
            ("break in match arm with pending operands", "for x in [1, 2, 3, 4]\n    y = 100 + 5 * match x\n        3 =>\n            break\n        _ => x\n    print(y)\nprint(\"done\", x)\n".to_string()),
            ("continue in match arm with pending operands", "total = 0\nfor x in [1, 2, 3, 4]\n    y = 100 + 5 * match x\n        2 =>\n            continue\n        _ => x\n    total = total + y\nprint(total)\n".to_string()),
            ("break in if expression with pending operands", "n = 0\nwhile true\n    n = n + 1\n    v = 7 + (n * 2) + if n > 3\n        break\n    else\n        1\n    print(v)\nprint(n)\n".to_string()),
            ("break inside callback loop", "fn f(n)\n    t = 0\n    for i in range(n)\n        if i > 3\n            break\n        t = t + i\n    t\n\nprint(map([5, 10, 2], f))\n".to_string()),
            ("while loop in loop with break", "i = 0\nwhile i < 3\n    j = 0\n    while true\n        j = j + 1\n        if j > i\n            break\n    print(i, j)\n    i = i + 1\n".to_string()),
        ];
        for (name, src) in &vm_cases {
            let (a, b, c, _) = run3(src);
            assert_eq!(a, c, "native vs interpreter on `{}`\n{}", name, src);
            assert_eq!(b, c, "native vs VM on `{}`\n{}", name, src);
            assert!(c.1.is_none(), "`{}` failed: {:?}", name, c.1);
        }
    }

    #[test]
    fn random_loops_with_break_and_continue_agree() {
        let mut r = Rng(0xb4ea_c0de_5eed);
        let mut engaged = 0;
        for i in 0..250 {
            let float = i % 2 == 1;
            let vars = ["a", "t"];
            let e = num_expr(&mut r, 2, &vars, float);
            let c1 = bool_expr(&mut r, 1, &vars, float);
            let c2 = bool_expr(&mut r, 1, &vars, float);
            let init = if float { "1.5" } else { "2" };
            let n = 1 + r.pick(30);
            let kind = r.pick(3);
            let head = match kind {
                0 => format!("    for i in range({})\n", n),
                1 => format!("    for i in range({}, 0, -1)\n", n),
                _ => format!("    i = 0\n    while i < {}\n        i = i + 1\n", n),
            };
            let pad = if kind == 2 { "        " } else { "        " };
            let mut body = String::new();
            body.push_str(&format!("{}if {}\n{}    continue\n", pad, c1, pad));
            body.push_str(&format!("{}t = {}\n", pad, e));
            body.push_str(&format!("{}if {}\n{}    break\n", pad, c2, pad));
            body.push_str(&format!("{}a = a + {}\n", pad, init));
            let src = format!(
                "fn g(a)\n    t = {init}\n{head}{body}    t + a\n\nprint(g({init}))\nprint(g({init} + {init}))\n\ntt = {init}\naa = {init}\nfor q in range(20)\n    if q % 3 == 0\n        continue\n    if q > 14\n        break\n    aa = aa + {init}\nprint(aa, q)\n",
                init = init, head = head, body = body
            );
            let (x, y, z, calls) = run3(&src);
            assert_eq!(x, z, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(y, z, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 150, "only {} of 250 random break/continue programs reached native", engaged);
    }

    #[test]
    fn math_builtins_run_natively_and_agree() {
        let cases: Vec<(&str, String)> = vec![
            ("trig", p("fn f(x)\n    sin(x) * cos(x) + tan(x / 4.0) + atan(x) + sinh(x / 10.0) - cosh(x / 10.0) + tanh(x)", "f(1.25)")),
            ("trig on int", p("fn f(n)\n    sin(n) + cos(n)", "f(3)")),
            ("inverse trig", p("fn f(x)\n    asin(x) + acos(x) * 2.0", "f(0.5)")),
            ("exp and logs", p("fn f(x)\n    exp(x) + ln(x) * 2.0 + log10(x * 100.0) + log2(x * 8.0)", "f(1.5)")),
            ("atan2 hypot", p("fn f(a, b)\n    atan2(a, b) * 4.0 + hypot(a, b)", "f(3.0, 4.0)")),
            ("atan2 ints", p("fn f(a, b)\n    atan2(a, b)", "f(0, -1)")),
            ("trunc", p("fn f(x)\n    trunc(x) * 100 + trunc(-x)", "f(2.75)")),
            ("sign float", p("fn f(x)\n    sign(x) * 10 + sign(-x) + sign(0.0)", "f(2.5)")),
            ("sign int", p("fn f(x)\n    sign(x) * 10 + sign(-x) + sign(0)", "f(7)")),
            ("clamp int", p("fn f(x)\n    clamp(x, 0, 10) + clamp(-x, -3, 5) * 100", "f(15)")),
            ("clamp float", p("fn f(x)\n    clamp(x, 0.5, 2.5) + clamp(x * 0.1, 0.5, 2.5)", "f(7.0)")),
            ("clamp mixed", p("fn f(x)\n    clamp(x, 1, 2.5)", "f(9)")),
            ("integrate", p("fn integrate(n)\n    h = 3.141592653589793 / n\n    t = 0.0\n    for i in range(n)\n        t = t + sin((i + 0.5) * h) * h\n    t", "integrate(1000)")),
            ("in a loop with break", p("fn f(x)\n    t = x\n    for i in range(100)\n        t = exp(t / 50.0)\n        if t > 1.5\n            break\n    t", "f(1.0)")),
            ("print results", "for i in range(1, 6)\n    print(i, ln(i), exp(i / 4.0), hypot(i, 2))\n".to_string()),
            ("top-level loop", "t = 0.0\nfor i in range(1, 200)\n    t = t + atan2(i, 100) / log2(i + 1)\nprint(t)\n".to_string()),
        ];
        for (name, src) in &cases {
            agree(name, src, true);
        }
        let errs: Vec<(&str, String)> = vec![
            ("ln zero", p("fn f(x)\n    ln(x)", "f(0.0)")),
            ("ln negative", p("fn f(x)\n    log10(x)", "f(-2.0)")),
            ("log2 int zero", p("fn f(x)\n    log2(x)", "f(0)")),
            ("asin range", p("fn f(x)\n    asin(x)", "f(1.5)")),
            ("acos range", p("fn f(x)\n    acos(x)", "f(-2)")),
            ("asin nan", p("fn f(x)\n    y = x / 0.0\n    asin(y - y)", "f(0.0)")),
            ("ln nan", p("fn f(x)\n    y = x / 0.0\n    ln(y - y)", "f(0.0)")),
            ("trunc inf", p("fn f(x)\n    trunc(x / 0.0)", "f(1.0)")),
            ("sign nan", p("fn f(x)\n    y = x / 0.0\n    sign(y - y)", "f(0.0)")),
            ("clamp bad bounds int", p("fn f(x)\n    clamp(x, 5, 1)", "f(3)")),
            ("clamp bad bounds float", p("fn f(x)\n    clamp(x, 5.0, 1.0)", "f(3.0)")),
            ("clamp nan", p("fn f(x)\n    y = x / 0.0\n    clamp(y - y, 0.0, 1.0)", "f(0.0)")),
        ];
        for (name, src) in &errs {
            agree(name, src, true);
        }
    }

    #[test]
    fn strings_and_array_builtins_agree() {
        let cases: Vec<(&str, &str)> = vec![
            ("case", "print(upper(\"héllo\"), lower(\"ÀBC\"), trim(\"  x y  \"))\n"),
            ("split join", "print(split(\"a,b,,c\", \",\"), split(\"abc\", \",\"), join([\"x\", \"y\", \"z\"], \"-\"), join([], \"-\"))\n"),
            ("replace", "print(replace(\"aXbXc\", \"X\", \"--\"), replace(\"abc\", \"z\", \"y\"))\n"),
            ("contains", "print(contains(\"hello\", \"ell\"), contains(\"hello\", \"z\"), contains([1, 2, 3], 2), contains([1, 2, 3], 9), contains([], 1))\n"),
            ("starts ends", "print(starts_with(\"hello\", \"he\"), ends_with(\"hello\", \"lo\"), starts_with(\"hello\", \"lo\"))\n"),
            ("find", "print(find(\"héllo\", \"l\"), find(\"abc\", \"z\"), find(\"abc\", \"\"))\n"),
            ("repeat", "print(repeat(\"ab\", 3), repeat(\"x\", 0))\n"),
            ("chars", "print(chars(\"hé!\"), len(chars(\"\")))\n"),
            ("parse", "print(parse_int(\" 42 \"), parse_int(\"-7\"), parse_float(\"2.5e2\"), parse_float(\"3\"))\n"),
            ("slice", "xs = [5, 3, 8, 1]\nprint(slice(xs, 1, 3), slice(xs, 2), slice(xs, 0, 0), slice(\"héllo\", 1, 4), slice(\"abc\", 3))\n"),
            ("concat", "print(concat([1], [2, 3]), concat(\"a\", \"b\"), concat([], []))\n"),
            ("index_of", "xs = [5, 3, 8]\nprint(index_of(xs, 8), index_of(xs, 7), index_of([\"a\", \"b\"], \"b\"))\n"),
            ("fold", "fn add(a, b)\n    a + b\nprint(fold([1, 2, 3, 4], 0, add), fold([\"a\", \"b\"], \">\", add), fold([], 7, add))\n"),
            ("any all", "fn big(x)\n    x > 4\nprint(any([1, 5], big), any([1, 2], big), all([5, 6], big), all([5, 1], big), any([], big), all([], big))\n"),
            ("pipeline", "fn big(x)\n    x > 2\nprint([1, 2, 3, 4, 5] |> filter(big) |> map(str) |> join(\"+\"))\n"),
            ("words", "text = \"the quick brown fox\"\nwords = split(text, \" \")\nfor w in words\n    print(upper(slice(w, 0, 1)) + slice(w, 1), len(w))\n"),
            ("err split empty", "print(split(\"abc\", \"\"))\n"),
            ("err replace empty", "print(replace(\"abc\", \"\", \"x\"))\n"),
            ("err parse int", "print(parse_int(\"12x\"))\n"),
            ("err parse float", "print(parse_float(\"abc\"))\n"),
            ("err slice range", "print(slice([1, 2, 3], 1, 9))\n"),
            ("err slice negative", "print(slice(\"abc\", -1))\n"),
            ("err slice order", "print(slice([1, 2, 3], 2, 1))\n"),
            ("err repeat negative", "print(repeat(\"a\", -1))\n"),
            ("err repeat huge", "print(repeat(\"abc\", 1000000000000))\n"),
            ("err join non-str", "print(join([1, 2], \",\"))\n"),
            ("err any non-bool", "fn f(x)\n    x\nprint(any([1], f))\n"),
            ("err upper int", "print(upper(5))\n"),
        ];
        for (name, src) in &cases {
            let (a, b, c, calls) = run3(src);
            assert_eq!(a, c, "native vs interpreter on `{}`\n{}", name, src);
            assert_eq!(b, c, "native vs VM on `{}`\n{}", name, src);
            let _ = calls;
        }
        let ok = run3("print(upper(\"abc\"), parse_int(\"5\") + 1)\n");
        assert_eq!(ok.2 .0, "ABC 6\n");
        let bad = run3("print(parse_int(\"zz\"))\n");
        assert_eq!(bad.2 .1.as_deref(), Some("cannot parse \"zz\" as an int"));
    }

    #[test]
    fn random_math_programs_agree() {
        let mut r = Rng(0x5eed_ab1e_f00d);
        let mut engaged = 0;
        for i in 0..250 {
            let un = ["sin", "cos", "tan", "atan", "sinh", "cosh", "tanh", "exp"];
            let dom = ["ln", "log10", "log2"];
            let pick = |r: &mut Rng, v: &[&str]| v[r.pick(v.len())].to_string();
            let mut e = String::from("x");
            for _ in 0..(1 + r.pick(4)) {
                e = match r.pick(7) {
                    0 | 1 => format!("{}({} / 3.0)", pick(&mut r, &un), e),
                    2 => format!("{}(abs({}) + 0.5)", pick(&mut r, &dom), e),
                    3 => format!("atan2({}, y + 0.25)", e),
                    4 => format!("hypot({}, y)", e),
                    5 => format!("clamp({}, -2.5, 3.5)", e),
                    _ => format!("({} * 0.5 + {})", e, e),
                };
            }
            let n = 1 + r.pick(8);
            let src = format!(
                "fn g(x, y)\n    t = 0.0\n    for i in range({n})\n        t = t + {e}\n        x = x + 0.5\n    t + trunc(t) + sign(t)\n\nprint(g({a}, {b}))\nprint(g(1.0, 2.0))\n",
                n = n, e = e, a = format!("{}.{}", r.pick(5), r.pick(10)), b = format!("{}.{}", r.pick(4), r.pick(10))
            );
            let (x, y, z, calls) = run3(&src);
            assert_eq!(x, z, "case {}: native vs interpreter\n{}", i, src);
            assert_eq!(y, z, "case {}: native vs VM\n{}", i, src);
            if calls > 0 {
                engaged += 1;
            }
        }
        assert!(engaged > 200, "only {} of 250 random math programs reached native", engaged);
    }

    fn check_errors(src: &str) -> Vec<String> {
        let toks = match crate::lexer::lex(src) {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let prog = match crate::parser::parse(toks) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };
        crate::types::check(&prog).diags.iter().filter(|d| d.code.starts_with('E')).map(|d| format!("{}: {}", d.code, d.msg)).collect()
    }

    fn agree_any(name: &str, src: &str) {
        let (a, b, c, _) = run3(src);
        assert_eq!(a, c, "native vs interpreter on `{}`\n{}", name, src);
        assert_eq!(b, c, "native vs VM on `{}`\n{}", name, src);
        if c.1.is_none() {
            let errs = check_errors(src);
            assert!(errs.is_empty(), "`{}` runs fine but the type checker rejects it: {:?}\n{}", name, errs, src);
        }
    }

    #[test]
    fn lambdas_and_closures_agree() {
        let cases: Vec<(&str, &str)> = vec![
            ("plain lambda", "f = fn(x) x + 1\nprint(f(2), map([1, 2, 3], fn(x) x * 2))\n"),
            ("two params", "g = fn(a, b) a * 10 + b\nprint(g(4, 2), fold([1, 2, 3], 0, fn(acc, x) acc * 10 + x))\n"),
            ("capture local", "fn scale(xs, k)\n    map(xs, fn(x) x * k)\nprint(scale([1, 2, 3], 10), scale([], 5))\n"),
            ("capture two locals", "fn f(a, b)\n    map([1, 2], fn(x) x * a + b)\nprint(f(10, 3))\n"),
            ("capture top-level", "k = 100\nprint(map([1, 2], fn(x) x + k), filter([1, 5, 9], fn(x) x > 3))\n"),
            ("capture by value", "k = 1\nf = fn(x) x + k\nk = 50\nprint(f(1), k)\n"),
            ("closure returned", "fn adder(n)\n    fn(x) x + n\nadd5 = adder(5)\nprint(add5(1), add5(10), adder(2)(3))\n"),
            ("curried", "fn curry(a)\n    fn(b) fn(c) a * 100 + b * 10 + c\nprint(curry(1)(2)(3))\n"),
            ("many closures", "fn adder(n)\n    fn(x) x + n\nfs = [adder(1), adder(10), adder(100)]\nfor f in fs\n    print(f(1))\n"),
            ("lambda in loop", "total = 0\nfor i in range(4)\n    g = fn(x) x * i\n    total = total + g(10)\nprint(total)\n"),
            ("pipe", "print([1, 2, 3, 4] |> filter(fn(x) x % 2 == 0) |> map(fn(x) x * x) |> sum)\n"),
            ("any all", "print(any([1, 5], fn(x) x > 4), all([1, 5], fn(x) x > 4), any([], fn(x) true))\n"),
            ("floats", "f = fn(x) x * 0.5 + 1\nprint(f(3), f(2.5), map([1.0, 2.0], f))\n"),
            ("strings", "f = fn(s) upper(s) + \"!\"\nprint(map([\"a\", \"b\"], f))\n"),
            ("captured array", "xs = [10, 20, 30]\nf = fn(i) xs[i] + 1\nprint(f(0), f(2), map([0, 1], f))\n"),
            ("lambda calls lambda", "double = fn(x) x * 2\ninc = fn(x) double(x) + 1\nprint(inc(5))\n"),
            ("lambda calls named fn", "fn sq(x)\n    x * x\nf = fn(x) sq(x) + 1\nprint(f(4), map([1, 2], f))\n"),
            ("higher order param", "fn apply(f, x)\n    f(x)\nprint(apply(fn(y) y + 1, 5), apply(fn(y) y * y, 7))\n"),
            ("compose", "fn compose(f, g)\n    fn(x) f(g(x))\nh = compose(fn(x) x + 1, fn(x) x * 2)\nprint(h(5))\n"),
            ("lambda param shadows", "x = 100\nf = fn(x) x + 1\nprint(f(1), x)\n"),
            ("closure equality and display", "fn adder(n)\n    fn(x) x + n\na = adder(1)\nb = adder(1)\nprint(a == a, a == b, adder(1) == adder(2))\nf = fn(x) x\nprint(f == f)\n"),
            ("error inside lambda", "print(map([1, 2, 0], fn(x) idiv(10, x)))\n"),
            ("overflow inside closure", "fn f(k)\n    fn(x) x * k\nprint(f(4611686018427387904)(3))\n"),
            ("wrong call arity at runtime", "f = fn(a, b) a + b\nprint(f(1))\n"),
            ("recursion through closure arg", "fn repeat_apply(f, n, x)\n    if n == 0\n        return x\n    repeat_apply(f, n - 1, f(x))\nprint(repeat_apply(fn(v) v * 2, 10, 1))\n"),
            ("break inside loop with lambda", "for i in range(10)\n    f = fn(x) x + i\n    if f(0) > 3\n        break\n    print(f(100))\n"),
        ];
        for (name, src) in &cases {
            agree_any(name, src);
        }
        let (_, _, c, calls) = run3("fn scale(xs, k)\n    map(xs, fn(x) x * k + 1)\nprint(scale(range(0, 50), 3))\n");
        assert!(c.1.is_none());
        assert!(calls > 0, "lambdas with scalar captures should run natively");
        let shown = run3("fn adder(n)\n    fn(x) x + n\nprint(adder(1))\nf = fn(x) x\nprint(f)\n");
        assert_eq!(shown.2 .0, "<closure lambda_1>\n<fn lambda_2>\n");
    }

    #[test]
    fn assigning_into_arrays_agrees() {
        let cases: Vec<(&str, &str)> = vec![
            ("basic", "xs = [1, 2, 3]\nxs[0] = 9\nxs[2] = xs[2] * 10\nprint(xs)\n"),
            ("aliasing is by value", "xs = [1, 2, 3]\nys = xs\nxs[0] = 99\nprint(xs, ys)\n"),
            ("alias after assign", "xs = [1, 2, 3]\nxs[1] = 7\nys = xs\nxs[1] = 8\nprint(xs, ys)\n"),
            ("nested", "g = [[0, 0], [0, 0]]\nh = g\ng[1][0] = 5\ng[0][1] = 7\nprint(g, h)\n"),
            ("nested row shared", "row = [0, 0]\ng = [row, row]\ng[0][0] = 1\nprint(g, row)\n"),
            ("three deep", "t = [[[1, 2], [3]], [[4]]]\nt[0][1][0] = 30\nt[1][0][0] = 40\nprint(t)\n"),
            ("function param is a copy", "fn bump(a)\n    a[0] = a[0] + 1\n    a\nxs = [1, 2]\nprint(bump(xs), xs)\n"),
            ("function reads global then assigns", "xs = [1, 2, 3]\nfn f()\n    xs[1] = 50\n    xs\nprint(f(), xs)\n"),
            ("array of arrays element", "m = [[1, 2], [3, 4]]\nm[0] = [9, 9]\nprint(m)\n"),
            ("assign array value", "xs = [[1], [2]]\nys = [7, 8]\nxs[1] = ys\nys[0] = 0\nprint(xs, ys)\n"),
            ("strings in arrays", "w = [\"a\", \"b\"]\nw[1] = upper(w[0]) + \"!\"\nprint(w)\n"),
            ("floats", "v = [1.5, 2.5]\nv[0] = v[0] * 2.0\nprint(v)\n"),
            ("bubble sort", "fn bsort(a)\n    n = len(a)\n    for i in range(n)\n        for j in range(n - 1 - i)\n            if a[j] > a[j + 1]\n                t = a[j]\n                a[j] = a[j + 1]\n                a[j + 1] = t\n    a\nprint(bsort([5, 2, 9, 1, 5, 6, 0]))\n"),
            ("sieve", "n = 60\nis_p = map(range(0, n), fn(i) i >= 2)\ni = 2\nwhile i * i < n\n    if is_p[i]\n        j = i * i\n        while j < n\n            is_p[j] = false\n            j = j + i\n    i = i + 1\nprimes = []\nfor k in range(n)\n    if is_p[k]\n        primes = append(primes, k)\nprint(primes)\n"),
            ("matrix", "fn matmul(a, b, n)\n    c = map(range(0, n), fn(i) map(range(0, n), fn(j) 0))\n    for i in range(n)\n        for j in range(n)\n            for k in range(n)\n                c[i][j] = c[i][j] + a[i][k] * b[k][j]\n    c\nprint(matmul([[1, 2], [3, 4]], [[5, 6], [7, 8]], 2))\n"),
            ("counting", "counts = [0, 0, 0]\nfor x in [0, 2, 2, 1, 2, 0]\n    counts[x] = counts[x] + 1\nprint(counts)\n"),
            ("evaluation order", "fn f(x)\n    print(\"f\", x)\n    x\nxs = [0, 0, 0]\nxs[f(1)] = f(2)\nprint(xs)\n"),
            ("with break and continue", "xs = [1, 2, 3, 4, 5]\nfor i in range(5)\n    if i == 1\n        continue\n    if i == 4\n        break\n    xs[i] = 0\nprint(xs)\n"),
            ("in closure body via helper", "fn set(a, i, v)\n    a[i] = v\n    a\nprint(map([0, 1, 2], fn(i) set([9, 9, 9], i, 5)))\n"),
            ("error out of range", "xs = [1, 2]\nxs[5] = 1\n"),
            ("error negative", "xs = [1, 2]\nxs[-1] = 1\n"),
            ("error nested range", "g = [[1, 2], [3]]\ng[1][1] = 0\n"),
            ("error after output", "xs = [1]\nprint(\"a\")\nxs[3] = 2\nprint(\"b\")\n"),
            ("error index rhs first", "fn f()\n    print(\"rhs\")\n    1\nxs = [0]\nxs[9] = f()\n"),
            ("error non array", "s = \"abc\"\ns[0] = \"x\"\n"),
            ("error undefined", "ys[0] = 1\n"),
        ];
        for (name, src) in &cases {
            agree_any(name, src);
        }
    }

    #[test]
    fn random_array_mutation_programs_agree() {
        let mut r = Rng(0xa55e_4401_77aa);
        for i in 0..120 {
            let n = 1 + r.pick(6);
            let init: Vec<String> = (0..n).map(|_| format!("{}", r.pick(20))).collect();
            let mut src = format!("xs = [{}]\nys = xs\ng = [xs, xs]\n", init.join(", "));
            for _ in 0..(3 + r.pick(8)) {
                let idx = r.pick(n + 1) as i64 - if r.pick(8) == 0 { 2 } else { 0 };
                let val = r.pick(100);
                match r.pick(4) {
                    0 => src.push_str(&format!("xs[{}] = {}\n", idx, val)),
                    1 => src.push_str(&format!("g[{}][{}] = {}\n", r.pick(2), idx, val)),
                    2 => src.push_str(&format!("ys = xs\nxs[{}] = xs[{}] + {}\n", idx, r.pick(n), val)),
                    _ => src.push_str(&format!("print(xs, ys, g)\n")),
                }
            }
            src.push_str("print(xs, ys, g)\n");
            agree_any(&format!("random {}", i), &src);
        }
    }

    fn run_files(files: &[(&str, &str)]) -> Result<(Outcome, Outcome, Outcome), String> {
        use crate::modules::{resolve_and_lift, MapFs};
        let map: std::collections::HashMap<String, String> = files.iter().map(|(p, s)| (p.to_string(), s.to_string())).collect();
        let main_path = files[0].0.to_string();
        let main_src = files[0].1.to_string();
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn(move || -> Result<(Outcome, Outcome, Outcome), String> {
                let toks = crate::lexer::lex(&main_src).map_err(|e| e.msg)?;
                let prog0 = crate::parser::parse_unlifted(toks).map_err(|e| e.msg)?;
                let mut rec = Vec::new();
                let prog = resolve_and_lift(&main_path, prog0, &MapFs(map), &mut rec).map_err(|e| e.msg)?;
                let mut it = Interp::new(true);
                let r = it.run(&prog);
                let a = (it.take_output_any(), r.err().map(|e| e.msg));
                let (r, out) = run_program_with(&prog, true, false);
                let b = (out, r.err().map(|e| e.msg));
                let (r, out, _) = run_program_stats(&prog, true, true);
                let c = (out, r.err().map(|e| e.msg));
                Ok((a, b, c))
            })
            .unwrap()
            .join()
            .unwrap()
    }

    fn agree_files(name: &str, files: &[(&str, &str)]) -> Outcome {
        let (a, b, c) = run_files(files).unwrap_or_else(|e| panic!("`{}` failed to load: {}", name, e));
        assert_eq!(a, c, "native vs interpreter on `{}`", name);
        assert_eq!(b, c, "native vs VM on `{}`", name);
        c
    }

    fn all_agree(cases: &[(&str, &str)]) {
        for (name, src) in cases {
            agree_any(name, src);
        }
    }

    #[test]
    fn ranges_slices_strings_and_symbols_agree() {
        all_agree(&[
            ("range exclusive", "print(0..5, sum(1..11), len(3..3))\n"),
            ("range inclusive", "print(1..=4, sum(1..=100), len(5..=4))\n"),
            ("range in for", "t = 0\nfor i in 0..10\n    t = t + i\nprint(t)\nfor j in 1..=3\n    print(j)\n"),
            ("range expressions", "n = 5\nprint(0..n - 1, 0..n * 2, (1 + 1)..=(n))\n"),
            ("range native loop", "fn f(n)\n    t = 0\n    for i in 0..n\n        t = t + i * i\n    t\nprint(f(100))\n"),
            ("slices array", "xs = [10, 20, 30, 40, 50]\nprint(xs[1:3], xs[:2], xs[3:], xs[:], xs[2:2], xs[0:5])\n"),
            ("slices string", "s = \"héllo wörld\"\nprint(s[1:4], s[:3], s[6:], s[:])\n"),
            ("slice errors", "print([1, 2, 3][1:9])\n"),
            ("slice error order", "print([1, 2, 3][2:1])\n"),
            ("slice in expression", "xs = range(0, 10)\nprint(sum(xs[2:5]) + len(xs[:3]), xs[1:3] == [1, 2])\n"),
            ("string index", "s = \"héy\"\nprint(s[0], s[1], s[2], \"abc\"[1] + \"x\")\n"),
            ("string index error", "print(\"abc\"[3])\n"),
            ("string index negative", "print(\"abc\"[-1])\n"),
            ("unicode operators", "x = 3\nprint(x² + x³, 2 × 3, 7 ÷ 2, 1 ≤ 2 ∧ 2 ≠ 3, 5 − 2, 3 ≥ 3 ∨ false, ¬ true)\n"),
            ("unicode sqrt and constants", "print(√16, √(2 + 2), π > 3 ∧ π < 4, τ / 2 == π, ∞ > 1000, 2 × π)\n"),
            ("constants", "print(PI, TAU, E, INF, -INF, NAN != NAN, atan2(0, -1) == PI)\n"),
            ("constant in function", "fn circle(r)\n    PI * r * r\nprint(circle(2.0))\n"),
        ]);
    }

    #[test]
    fn tuples_and_destructuring_agree() {
        all_agree(&[
            ("create and access", "t = (1, \"a\", 2.5)\nprint(t, t.0, t.1, t.2, t._2)\n"),
            ("one tuple", "print((7,), (7,).0)\n"),
            ("tuple equality", "print((1, 2) == (1, 2), (1, 2) == (1, 3), (1, (2, 3)) == (1, (2, 3)))\n"),
            ("destructure parens", "(a, b) = (10, 20)\nprint(a, b)\n"),
            ("destructure bare", "x, y, z = (1, 2, 3)\nprint(x + y + z)\n"),
            ("bare tuple rhs", "a, b = 1, 2\nprint(a, b)\n"),
            ("swap", "a, b = 1, 2\na, b = b, a\nprint(a, b)\n"),
            ("nested", "((p, q), r) = ((1, 2), 3)\nprint(p, q, r)\n"),
            ("wildcard", "a, _, c = (1, 2, 3)\nprint(a, c)\n"),
            ("let destructure", "let (a, b) = (5, 6)\nprint(a * b)\n"),
            ("function returns tuple", "fn divmod(a, b)\n    (idiv(a, b), a % b)\nq, r = divmod(17, 5)\nprint(q, r, divmod(9, 4))\n"),
            ("return bare tuple", "fn mm(xs)\n    return min(xs), max(xs)\nlo, hi = mm([3, 1, 2])\nprint(lo, hi)\n"),
            ("for destructure", "for (n, w) in [(1, \"one\"), (2, \"two\")]\n    print(n, w)\nfor a, b in [(1, 2), (3, 4)]\n    print(a + b)\n"),
            ("for destructure nested", "for (k, (a, b)) in [(1, (2, 3)), (4, (5, 6))]\n    print(k + a + b)\n"),
            ("match tuple", "fn f(p)\n    match p\n        (0, y) => y\n        (x, 0) => x * 10\n        (x, y) => x + y\nprint(f((0, 5)), f((3, 0)), f((2, 2)))\n"),
            ("match nested tuple", "fn f(p)\n    match p\n        (1, (a, b)) => a + b\n        _ => -1\nprint(f((1, (2, 3))), f((2, (2, 3))))\n"),
            ("tuples in arrays", "ps = [(1, 2), (3, 4)]\nt = 0\nfor p in ps\n    t = t + p.0 * p.1\nprint(t, ps)\n"),
            ("tuple in lambda", "print(map([(1, 2), (3, 4)], fn(p) p.0 + p.1))\n"),
            ("tuple type annotation", "fn swap<A, B>(p: (A, B)) -> (B, A)\n    (p.1, p.0)\nprint(swap((1, \"a\")))\n"),
            ("wrong field", "t = (1, 2)\nprint(t.5)\n"),
            ("destructure wrong size", "a, b, c = (1, 2)\nprint(a)\n"),
            ("not a tuple", "a, b = 5\nprint(a)\n"),
        ]);
    }

    #[test]
    fn records_and_field_assignment_agree() {
        all_agree(&[
            ("record sugar", "type Point = { x: float, y: float }\np = Point { y: 2.5, x: 1.0 }\nprint(p, p.x, p.y)\n"),
            ("record shorthand", "type P = { a, b }\na = 1\nb = 2\nprint(P { a, b })\n"),
            ("record untyped fields", "type P = { x, y }\nprint(P { x: 1, y: \"s\" })\n"),
            ("field assign value semantics", "type P = { x, y }\np = P { x: 1, y: 2 }\nq = p\np.x = 9\nprint(p, q)\n"),
            ("field assign nested record", "type In = { v }\ntype Out = { inner, n }\no = Out { inner: In { v: 1 }, n: 0 }\no.inner.v = 5\no.n = 2\nprint(o)\n"),
            ("field assign with array", "type B = { items, label }\nb = B { items: [1, 2, 3], label: \"a\" }\nb.items[1] = 20\nb.label = \"z\"\nprint(b)\n"),
            ("array of records", "type P = { n, tags }\nps = [P { n: 1, tags: [] }, P { n: 2, tags: [\"x\"] }]\nps[1].n = 5\nps[0].tags = [\"q\"]\nprint(ps)\n"),
            ("record in function", "type Acc = { total, count }\nfn add(a, v)\n    a.total = a.total + v\n    a.count = a.count + 1\n    a\nprint(add(add(Acc { total: 0, count: 0 }, 5), 7))\n"),
            ("record fields in match", "type P = { x, y }\nfn f(p)\n    match p\n        P(x, y) => x + y\nprint(f(P { x: 3, y: 4 }))\n"),
            ("assign unknown field", "type P = { x, y }\np = P { x: 1, y: 2 }\np.z = 4\n"),
            ("assign field of non-record", "n = 5\nn.x = 1\n"),
            ("generic record", "type Pair<A, B> = { first: A, second: B }\nprint(Pair { first: 1, second: \"b\" })\n"),
            ("block lambda", "f = fn(x)\n    y = x * 2\n    if y > 5\n        return y\n    y + 100\nprint(f(1), f(4), map([1, 3], f))\n"),
            ("block lambda captures", "fn mk(k)\n    fn(x)\n        t = x + k\n        t * 2\nprint(mk(10)(1))\n"),
            ("block lambda in call chain", "g = fn(xs)\n    total = 0\n    for x in xs\n        total = total + x\n    total\nprint(g([1, 2, 3]), g([]))\n"),
        ]);
    }

    #[test]
    fn format_specs_agree() {
        all_agree(&[
            ("fixed", "x = 3.14159\nprint(\"{x:.2} {x:.0} {x:.4} {x:8.3f}|\")\n"),
            ("width and align", "n = 42\nprint(\"{n:5}| {n:<5}| {n:^7}| {n:>5}| {n:*^7}| {n:-<6}|\")\n"),
            ("zero and plus", "n = 42\nm = -7\nprint(\"{n:05} {m:05} {n:+d} {m:+d} {n:+}\")\n"),
            ("radix", "n = 255\nprint(\"{n:x} {n:X} {n:b} {n:o} {n:08b}\")\n"),
            ("scientific percent", "x = 1234.5\nprint(\"{x:e} {x:.2e} {0.256:.1%} {0.5:%}\")\n"),
            ("strings", "s = \"hello\"\nprint(\"{s:10}| {s:>10}| {s:^9}| {s:.3}| {s:s}\")\n"),
            ("int as float", "n = 3\nprint(\"{n:.2f} {n:f}\")\n"),
            ("expression and nesting", "xs = [1, 2, 3]\nprint(\"{sum(xs):4d}|{xs[1:3]}|{len(xs):<3}|\")\n"),
            ("bool and plain", "print(\"{true:>6} {2.5} {[1, 2]:>8}\")\n"),
            ("negative numbers", "print(\"{-3.5:8.2f}|{-42:08d}|{-0.0:.1f}\")\n"),
            ("table", "for (n, v) in [(\"a\", 1.5), (\"bcd\", 22.25)]\n    print(\"{n:<5}{v:>8.2f}\")\n"),
            ("bad d on float", "x = 1.5\nprint(\"{x:d}\")\n"),
            ("bad precision on int", "n = 3\nprint(\"{n:.2}\")\n"),
            ("bad x on str", "s = \"a\"\nprint(\"{s:x}\")\n"),
        ]);
    }

    #[test]
    fn maps_and_sets_agree() {
        all_agree(&[
            ("literal and index", "m = {\"b\": 2, \"a\": 1}\nprint(m, m[\"a\"], len(m), m == {\"a\": 1, \"b\": 2})\n"),
            ("assign", "m = {\"a\": 1}\nm[\"b\"] = 2\nm[\"a\"] = m[\"a\"] + 10\nprint(m)\n"),
            ("has keys values", "m = {3: \"c\", 1: \"a\"}\nprint(has(m, 1), has(m, 2), keys(m), values(m))\n"),
            ("items destructure", "m = {1: \"one\", 2: \"two\"}\nfor (k, v) in items(m)\n    print(k, v)\nprint(items(m))\n"),
            ("loop over map", "m = {\"x\": 1, \"y\": 2}\nfor k in m\n    print(k, m[k])\n"),
            ("word count", "counts = {}\nfor w in split(\"a b a c b a\", \" \")\n    counts[w] = get_or(counts, w, 0) + 1\nprint(counts)\n"),
            ("value semantics", "a = {\"x\": 1}\nb = a\na[\"x\"] = 99\nprint(a, b)\n"),
            ("nested map", "m = {\"p\": {\"q\": 1}}\nm[\"p\"][\"q\"] = 5\nm[\"p\"][\"r\"] = 6\nprint(m)\n"),
            ("map of arrays", "m = {\"a\": [1, 2]}\nm[\"a\"][0] = 9\nprint(m)\n"),
            ("tuple keys", "g = {}\ng[(0, 1)] = \"a\"\ng[(2, 3)] = \"b\"\nprint(g, g[(0, 1)], has(g, (2, 3)), has(g, (9, 9)))\n"),
            ("bool keys and ordering", "m = {true: 1, false: 0}\nprint(m, keys({\"b\": 1, \"a\": 2, \"c\": 3}))\n"),
            ("put merge remove get_or", "m = {\"a\": 1}\nprint(put(m, \"b\", 2), merge(m, {\"c\": 3, \"a\": 0}), remove(m, \"a\"), get_or(m, \"z\", 7), m)\n"),
            ("map_get option", "m = {\"a\": 1}\nprint(map_get(m, \"a\"), map_get(m, \"q\"))\n"),
            ("map in function", "fn bump(c, w)\n    c[w] = get_or(c, w, 0) + 1\n    c\nprint(bump(bump({}, \"x\"), \"x\"))\n"),
            ("set basics", "s = {3, 1, 2, 3}\nprint(s, len(s), has(s, 2), has(s, 9), to_list(s))\n"),
            ("set ops", "a = {1, 2, 3}\nb = {2, 3, 4}\nprint(union(a, b), intersect(a, b), difference(a, b), add(a, 9), remove(a, 1), a)\n"),
            ("set from array", "print(set([1, 1, 2]), set([]), {1, 2} == {2, 1}, set([\"b\", \"a\"]))\n"),
            ("loop over set", "for x in {5, 1, 3}\n    print(x)\n"),
            ("set of tuples", "s = {(1, 2), (0, 5)}\nprint(s, has(s, (1, 2)))\n"),
            ("empty literals", "print({}, set([]), len({}), len(set([])))\n"),
            ("str of map", "print(\"m = {str({\"a\": [1, 2]})}\")\n"),
            ("closure over map", "m = {\"k\": 5}\nf = fn(x) m[\"k\"] + x\nprint(f(1))\n"),
            ("missing key", "m = {\"a\": 1}\nprint(m[\"b\"])\n"),
            ("missing nested key", "m = {\"a\": {}}\nm[\"z\"][\"q\"] = 1\n"),
            ("float key", "m = {}\nm[1.5] = 2\n"),
            ("float key literal", "print({1.5: 2})\n"),
            ("array key", "m = {}\nm[[1]] = 2\n"),
            ("assign into set", "s = {1}\ns[1] = 2\n"),
            ("put on non-map", "print(put([1], 0, 2))\n"),
            ("loop over int", "for x in 5\n    print(x)\n"),
        ]);
    }

    #[test]
    fn result_option_and_question_mark_agree() {
        all_agree(&[
            ("try_parse", "print(try_parse_int(\"42\"), try_parse_int(\"x\"), try_parse_float(\"2.5\"), try_parse_float(\"nope\"))\n"),
            ("unwrap family", "r = try_parse_int(\"7\")\nprint(unwrap(r), unwrap_or(try_parse_int(\"z\"), -1), is_ok(r), is_err(r), is_ok(try_parse_int(\"q\")))\n"),
            ("unwrap err panics", "print(unwrap(try_parse_int(\"x\")))\n"),
            ("map_ok and_then", "f = fn(n) Ok(n * 2)\nprint(map_ok(try_parse_int(\"4\"), fn(n) n + 1), and_then(try_parse_int(\"4\"), f), and_then(try_parse_int(\"x\"), f))\n"),
            ("option helpers", "xs = [10, 20]\nprint(get(xs, 1), get(xs, 5), get(xs, -1), first(xs), last(xs), last([]), opt_or(get(xs, 9), 0))\n"),
            ("option functions", "o = Some(3)\nprint(is_some(o), is_none(o), unwrap_opt(o), map_some(o, fn(x) x + 1), map_some(None, fn(x) x), ok_or(None, \"e\"), to_option(Ok(1)))\n"),
            ("unwrap_opt panics", "print(unwrap_opt(None))\n"),
            ("find_first", "print(find_first([1, 4, 6], fn(x) x % 2 == 0), find_first([1, 3], fn(x) x % 2 == 0))\n"),
            ("match on result", "r = try_parse_int(\"12\")\nmatch r\n    Ok(n) => print(\"ok\", n)\n    Err(e) => print(\"err\", e)\n"),
            ("question mark chain", "fn parse_sum(a, b)\n    x = try_parse_int(a)?\n    y = try_parse_int(b)?\n    Ok(x + y)\nprint(parse_sum(\"1\", \"2\"), parse_sum(\"1\", \"z\"), parse_sum(\"q\", \"2\"))\n"),
            ("question mark nested in expression", "fn f(a)\n    Ok(try_parse_int(a)? * 2 + 1)\nprint(f(\"4\"), f(\"x\"))\n"),
            ("question mark with option", "fn first_even(xs)\n    for x in xs\n        if x % 2 == 0\n            return Some(x)\n    None\nfn twice(xs)\n    Some(first_even(xs)? * 2)\nprint(twice([1, 4, 5]), twice([1, 3]))\n"),
            ("question mark in branch", "fn f(a, b)\n    if a == \"\"\n        return Err(\"empty\")\n    n = try_parse_int(b)?\n    Ok(n)\nprint(f(\"\", \"1\"), f(\"x\", \"2\"), f(\"x\", \"z\"))\n"),
            ("question mark in lambda", "g = fn(s)\n    n = try_parse_int(s)?\n    Ok(n + 1)\nprint(map([\"1\", \"x\"], g))\n"),
            ("question mark on non-result", "fn f()\n    x = 5?\n    Ok(x)\nprint(f())\n"),
            ("user defined result type", "type Result = Ok(value) | Err(error)\nfn f(x)\n    if x > 0\n        Ok(x)\n    else\n        Err(\"neg\")\nprint(f(1), f(-1))\n"),
            ("user shadows prelude function", "fn first(xs)\n    \"mine\"\nprint(first([1]))\n"),
        ]);
    }

    #[test]
    fn traits_and_methods_agree() {
        all_agree(&[
            ("adt impl with default", "type Shape = Circle(r: float) | Rect(w: float, h: float)\ntrait Describe\n    fn area(self) -> float\n    fn name(self) -> str\n    fn describe(self)\n        \"{name(self)} with area {area(self)}\"\nimpl Describe for Shape\n    fn area(self) -> float\n        match self\n            Circle(r) => 3.0 * r * r\n            Rect(w, h) => w * h\n    fn name(self) -> str\n        match self\n            Circle(_) => \"circle\"\n            Rect(_, _) => \"rect\"\nfor s in [Circle(2.0), Rect(3.0, 4.0)]\n    print(s.describe(), s.area())\n"),
            ("override default", "type T = A | B\ntrait Greet\n    fn hi(self)\n        \"default\"\nimpl Greet for A\n    fn hi(self)\n        \"custom\"\nimpl Greet for B\nprint(A.hi(), B.hi())\n"),
            ("builtin types", "trait Double\n    fn double(self)\nimpl Double for int\n    fn double(self)\n        self * 2\nimpl Double for str\n    fn double(self)\n        self + self\nimpl Double for array\n    fn double(self)\n        map(self, fn(x) x * 2)\nprint(4.double(), \"ab\".double(), [1, 2].double(), double(21))\n"),
            ("per constructor", "type Animal = Dog | Cat\nimpl Dog\n    fn speak(self)\n        \"woof\"\nimpl Cat\n    fn speak(self)\n        \"meow\"\nprint(Dog.speak(), Cat.speak())\n"),
            ("methods with args", "type V = V(x, y)\nimpl V\n    fn add(self, o)\n        V(self.x + o.x, self.y + o.y)\n    fn scale(self, k)\n        V(self.x * k, self.y * k)\nprint(V(1, 2).add(V(3, 4)).scale(10))\n"),
            ("method chain builtins", "print(\"a,b,c\".split(\",\").len(), [3, 1, 2].sort().reverse(), \" hi \".trim().upper())\n"),
            ("field holding closure", "type Box = Box(f)\nb = Box(fn(x) x + 1)\nprint(b.f(4))\n"),
            ("generic bound", "trait Show\n    fn show(self)\nimpl Show for int\n    fn show(self)\n        \"int:{self}\"\nfn display<T: Show>(x: T)\n    x.show()\nprint(display(5))\n"),
            ("trait in map", "trait Size\n    fn size(self)\nimpl Size for array\n    fn size(self)\n        len(self)\nimpl Size for str\n    fn size(self)\n        len(self)\nprint(map([[1, 2], [3]], fn(x) x.size()), map([\"ab\", \"abc\"], fn(x) x.size()))\n"),
            ("no impl at runtime", "trait T\n    fn a(self)\nimpl T for int\n    fn a(self)\n        1\nprint(a(2), a(\"s\"))\n"),
            ("method on ctor with fields", "type P = P(n)\nimpl P\n    fn inc(self)\n        P(self.n + 1)\nprint(P(1).inc().inc())\n"),
        ]);
        for (name, src, want) in [
            ("missing method", "trait T\n    fn a(self)\n    fn b(self)\ntype X = X(v)\nimpl T for X\n    fn a(self)\n        1\nprint(1)\n", "impl T for X is missing the method 'b'"),
            ("unknown trait method", "trait T\n    fn a(self)\ntype X = X(v)\nimpl T for X\n    fn a(self)\n        1\n    fn z(self)\n        2\nprint(1)\n", "the trait 'T' has no method 'z'"),
            ("unknown trait", "type X = X(v)\nimpl Nope for X\n    fn a(self)\n        1\n", "unknown trait 'Nope'"),
            ("unknown type", "trait T\n    fn a(self)\nimpl T for Ghost\n    fn a(self)\n        1\n", "impl for an unknown type 'Ghost'"),
            ("method clashes with function", "trait T\n    fn a(self)\nfn a(x)\n    1\n", "clashes with a function of the same name"),
            ("arity mismatch", "trait T\n    fn a(self)\nimpl T for int\n    fn a(self, b)\n        1\n", "parameter"),
        ] {
            let src = src.replace("\n", "\n");
            let toks = crate::lexer::lex(&src).unwrap();
            let err = crate::parser::parse(toks).err().unwrap_or_else(|| panic!("`{}` should not parse", name));
            assert!(err.msg.contains(want), "`{}`: got '{}', wanted '{}'", name, err.msg, want);
        }
    }

    #[test]
    fn modules_work_across_all_engines() {
        let lib = "const SCALE = 10\ncount = 0\ntype Pt = { x, y }\nfn _secret(n)\n    n + 1000\nfn scale(n)\n    count = count + 1\n    n * SCALE\nfn bump(n)\n    _secret(scale(n))\nfn make(a, b)\n    Pt { x: a, y: b }\nfn norm1(p)\n    abs(p.x) + abs(p.y)\n".replace("\n", "\n");
        let strs = "import mathx\nfn shout(s)\n    upper(s) + \"!\" + \"{mathx.scale(2)}\"\n".replace("\n", "\n");
        let app = "import mathx\nimport \"lib/strs.bn\" as strs\nprint(mathx.scale(3), mathx.bump(1), mathx.SCALE)\np = mathx.make(-3, 4)\nprint(p, mathx.norm1(p), p.x)\nprint(strs.shout(\"hi\"))\ncount = 99\nprint(count, mathx.count)\nprint(map([1, 2], mathx.scale))\n".replace("\n", "\n");
        let out = agree_files("two modules", &[("app.bn", &app), ("mathx.bn", &lib), ("lib/strs.bn", &strs)]);
        assert_eq!(out.0, "30 1010 10\nPt(-3, 4) 7 -3\nHI!20\n99 0\n[10, 20]\n");
        assert!(out.1.is_none());

        let shadow = "total = 5\nfn tick()\n    total = total + 1\n    total\nfn param(total)\n    total * 2\n".replace("\n", "\n");
        let main = "import m\ntotal = 100\nprint(m.tick(), m.tick(), m.param(7), total, m.total)\n".replace("\n", "\n");
        let out = agree_files("module global read through local", &[("main.bn", &main), ("m.bn", &shadow)]);
        assert_eq!(out.0, "6 6 14 100 5\n");

        let aliased = "import \"util.bn\" as u\nimport util as v\nprint(u.f(1), v.f(2))\n".replace("\n", "\n");
        let util = "fn f(x)\n    x + 1\nprint(\"util loaded\")\n".replace("\n", "\n");
        let out = agree_files("same module twice runs once", &[("a.bn", &aliased), ("util.bn", &util)]);
        assert_eq!(out.0, "util loaded\n2 3\n");

        let modroot = "import deep.x\n".replace("\n", "\n");
        let _ = modroot;
        let types_main = "import shapes\nprint(area(Sq(3)), shapes.perimeter(Sq(3)))\nfn area(s)\n    match s\n        Sq(n) => n * n\n".replace("\n", "\n");
        let shapes = "type Shape = Sq(n)\nfn perimeter(s)\n    match s\n        Sq(n) => n * 4\n".replace("\n", "\n");
        let out = agree_files("constructors are global", &[("main.bn", &types_main), ("shapes.bn", &shapes)]);
        assert_eq!(out.0, "9 12\n");

        let tr_main = "import shp\nprint(Circle(1.0).area() > 3.0, Sq(2.0).area())\n".replace("\n", "\n");
        let tr = "type S = Circle(r) | Sq(s)\ntrait Area\n    fn area(self)\nimpl Area for S\n    fn area(self)\n        match self\n            Circle(r) => 3.14159 * r * r\n            Sq(s) => s * s\n".replace("\n", "\n");
        let out = agree_files("traits across modules", &[("main.bn", &tr_main), ("shp.bn", &tr)]);
        assert_eq!(out.0, "true 4.0\n");

        for (name, files, want) in [
            ("private", vec![("a.bn", "import m\nprint(m._secret(1))\n"), ("m.bn", "fn _secret(n)\n    n\n")], "is private to the module"),
            ("missing member", vec![("a.bn", "import m\nprint(m.nope(1))\n"), ("m.bn", "fn f(n)\n    n\n")], "has no member 'nope'"),
            ("missing module", vec![("a.bn", "import ghost\n")], "cannot find the module 'ghost'"),
            ("cycle", vec![("a.bn", "import b\n"), ("b.bn", "import a\n")], "circular import"),
            ("assign into module", vec![("a.bn", "import m\nm.X = 1\n"), ("m.bn", "X = 1\n")], "cannot assign to a member of the module"),
            ("syntax error in module", vec![("a.bn", "import m\n"), ("m.bn", "fn (\n")], "expected"),
        ] {
            let err = run_files(&files).err().unwrap_or_else(|| panic!("`{}` should fail", name));
            assert!(err.contains(want), "`{}`: got '{}', wanted '{}'", name, err, want);
        }
    }

    #[test]
    fn record_and_declaration_errors_are_reported() {
        for (name, src, want) in [
            ("missing field", "type P = { x, y }\nprint(P { x: 1 })\n", "P is missing the field 'y'"),
            ("extra field", "type P = { x, y }\nprint(P { x: 1, y: 2, z: 3 })\n", "P has no field 'z'"),
            ("duplicate field", "type P = { x, y }\nprint(P { x: 1, y: 2, x: 3 })\n", "the field 'x' is given twice"),
            ("not a record", "print(Nope { x: 1 })\n", "'Nope' is not a type with named fields"),
            ("tuple too big", "print((1, 2, 3, 4, 5, 6, 7, 8, 9))\n", "at most 8 elements"),
            ("question mark outside function", "x = try_parse_int(\"3\")?\n", "'?' can only be used inside a function"),
            ("question mark in loop condition", "fn f(s)\n    while try_parse_int(s)? > 0\n        return 1\n    0\n", "cannot be used in the condition of a loop"),
            ("bad format spec", "print(\"{1:.}\")\n", "bad format"),
            ("set with a colon", "print({1, 2: 3})\n", "a set has no values"),
        ] {
            let src = src.replace("\\n", "\n");
            let toks = crate::lexer::lex(&src).unwrap();
            let err = crate::parser::parse(toks).err().unwrap_or_else(|| panic!("`{}` should not parse", name));
            assert!(err.msg.contains(want), "`{}`: got '{}', wanted '{}'", name, err.msg, want);
        }
    }

    #[test]
    fn prelude_names_inside_methods_and_the_shipped_examples_work() {
        agree_any(
            "constant used only inside an impl method",
            "type S = C(r: float)\ntrait A\n    fn area(self) -> float\nimpl A for S\n    fn area(self) -> float\n        PI * self.r * self.r\nprint(C(1.0).area() > 3.1)\n",
        );
        agree_any(
            "prelude function used only in a trait default",
            "type S = C\ntrait T\n    fn safe(self)\n        opt_or(get([1, 2], 5), -1)\nimpl T for S\nprint(C.safe())\n",
        );
        let root = env!("CARGO_MANIFEST_DIR");
        let tour = std::fs::read_to_string(format!("{}/examples/features_tour.bn", root)).unwrap();
        let out = agree_files("features tour", &[("features_tour.bn", &tour)]);
        assert!(out.1.is_none(), "{:?}", out.1);
        assert!(out.0.contains("circle: area 7.07"));
        assert!(check_errors(&tour).is_empty());
        let main = std::fs::read_to_string(format!("{}/examples/modules/main.bn", root)).unwrap();
        let geo = std::fs::read_to_string(format!("{}/examples/modules/geometry.bn", root)).unwrap();
        let out = agree_files("module example", &[("main.bn", &main), ("geometry.bn", &geo)]);
        assert_eq!(out.0, "5.0 10.0\n1.0 Vec2(3.0, 4.0)\n");
    }
}
