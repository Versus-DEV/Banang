#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub items: Vec<Item>,
    pub consts: Vec<(String, Span)>,
    pub traits: Vec<TraitDecl>,
    pub impls: Vec<ImplDecl>,
    pub imports: Vec<ImportDecl>,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub path: String,
    pub is_path: bool,
    pub alias: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub methods: Vec<(FnDecl, bool)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImplDecl {
    pub trait_name: Option<String>,
    pub ty: String,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Item {
    Type(TypeDecl),
    Fn(FnDecl),
    Stmt(Stmt),
}

#[derive(Debug, Clone)]
pub struct TypeDecl {
    pub name: String,
    pub params: Vec<String>,
    pub variants: Vec<Variant>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<Field>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub name: String,
    pub args: Vec<TypeExpr>,
    pub unit: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub name: String,
    pub tparams: Vec<String>,
    pub bounds: Vec<(String, String)>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Block,
    pub span: Span,
    pub uses: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

pub type Block = Vec<Stmt>;

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { name: String, ty: Option<TypeExpr>, value: Expr, span: Span },
    Assign { name: String, value: Expr, span: Span },
    Return { value: Option<Expr>, span: Span },
    Break { span: Span },
    Continue { span: Span },
    AssignIndex { name: String, indices: Vec<Expr>, value: Expr, span: Span },
    While { cond: Expr, body: Block, span: Span },
    For { var: String, iter: Expr, body: Block, span: Span },
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add, Sub, Mul, Div, Mod,
    Eq, Ne, Lt, Le, Gt, Ge,
    And, Or,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Ident(String),
    Interp(Vec<InterpPart>),
    List(Vec<Expr>),
    Unary { op: UnOp, expr: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    Pipe { lhs: Box<Expr>, rhs: Box<Expr> },
    Call { callee: Box<Expr>, args: Vec<Expr> },
    Index { target: Box<Expr>, index: Box<Expr> },
    Field { target: Box<Expr>, name: String },
    If { cond: Box<Expr>, then: Block, otherwise: Option<Block> },
    Match { scrutinee: Box<Expr>, arms: Vec<Arm> },
    Lambda { params: Vec<Param>, body: Block },
    Record { name: String, fields: Vec<(String, Expr)> },
    Try(Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum InterpPart {
    Lit(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub pat: Pattern,
    pub body: Block,
}

#[derive(Debug, Clone)]
pub struct Pattern {
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum PatKind {
    Wild,
    Bind(String),
    Ctor(String, Vec<Pattern>),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Or(Vec<Pattern>),
}

pub fn dump_program(p: &Program) -> String {
    let mut out = String::new();
    for item in &p.items {
        match item {
            Item::Type(t) => {
                let vs: Vec<String> = t.variants.iter().map(fmt_variant).collect();
                out.push_str(&format!("type {} = {}\n", t.name, vs.join(" | ")));
            }
            Item::Fn(f) => {
                let ps: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| match &p.ty {
                        Some(t) => format!("{}: {}", p.name, fmt_type(t)),
                        None => p.name.clone(),
                    })
                    .collect();
                let ret = match &f.ret {
                    Some(t) => format!(" -> {}", fmt_type(t)),
                    None => String::new(),
                };
                out.push_str(&format!("fn {}({}){}\n", f.name, ps.join(", "), ret));
                dump_block(&f.body, 1, &mut out);
            }
            Item::Stmt(s) => dump_stmt(s, 0, &mut out),
        }
    }
    out
}

fn pad(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push_str("  ");
    }
}

fn fmt_variant(v: &Variant) -> String {
    if v.fields.is_empty() {
        return v.name.clone();
    }
    let fs: Vec<String> = v
        .fields
        .iter()
        .map(|f| match &f.ty {
            Some(t) => format!("{}: {}", f.name, fmt_type(t)),
            None => f.name.clone(),
        })
        .collect();
    format!("{}({})", v.name, fs.join(", "))
}

pub fn fmt_type(t: &TypeExpr) -> String {
    let mut s = t.name.clone();
    if !t.args.is_empty() {
        let a: Vec<String> = t.args.iter().map(fmt_type).collect();
        s.push_str(&format!("[{}]", a.join(", ")));
    }
    if let Some(u) = &t.unit {
        s.push_str(&format!("<{}>", u));
    }
    s
}

fn dump_block(b: &Block, indent: usize, out: &mut String) {
    for s in b {
        dump_stmt(s, indent, out);
    }
}

fn dump_stmt(s: &Stmt, indent: usize, out: &mut String) {
    match s {
        Stmt::Let { name, ty, value, .. } => {
            let t = match ty {
                Some(t) => format!(": {}", fmt_type(t)),
                None => String::new(),
            };
            dump_expr_at(&format!("let {}{} = ", name, t), value, indent, out);
        }
        Stmt::Assign { name, value, .. } => {
            dump_expr_at(&format!("{} = ", name), value, indent, out);
        }
        Stmt::Return { value, .. } => match value {
            Some(v) => dump_expr_at("return ", v, indent, out),
            None => {
                pad(out, indent);
                out.push_str("return\n");
            }
        },
        Stmt::AssignIndex { name, indices, value, .. } => {
            pad(out, indent);
            let idx: Vec<String> = indices.iter().map(|i| format!("[{}]", inline(i))).collect();
            out.push_str(&format!("{}{} = {}\n", name, idx.concat(), inline(value)));
        }
        Stmt::Break { .. } => {
            pad(out, indent);
            out.push_str("break\n");
        }
        Stmt::Continue { .. } => {
            pad(out, indent);
            out.push_str("continue\n");
        }
        Stmt::While { cond, body, .. } => {
            pad(out, indent);
            out.push_str(&format!("while {}\n", inline(cond)));
            dump_block(body, indent + 1, out);
        }
        Stmt::For { var, iter, body, .. } => {
            pad(out, indent);
            out.push_str(&format!("for {} in {}\n", var, inline(iter)));
            dump_block(body, indent + 1, out);
        }
        Stmt::Expr(e) => dump_expr_at("", e, indent, out),
    }
}

fn is_single_inline(body: &Block) -> Option<&Expr> {
    if body.len() == 1 {
        if let Stmt::Expr(e) = &body[0] {
            if !matches!(e.kind, ExprKind::If { .. } | ExprKind::Match { .. }) {
                return Some(e);
            }
        }
    }
    None
}

fn dump_expr_at(prefix: &str, e: &Expr, indent: usize, out: &mut String) {
    match &e.kind {
        ExprKind::If { cond, then, otherwise } => {
            pad(out, indent);
            out.push_str(&format!("{}if {}\n", prefix, inline(cond)));
            dump_block(then, indent + 1, out);
            if let Some(o) = otherwise {
                pad(out, indent);
                out.push_str("else\n");
                dump_block(o, indent + 1, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            pad(out, indent);
            out.push_str(&format!("{}match {}\n", prefix, inline(scrutinee)));
            for a in arms {
                match is_single_inline(&a.body) {
                    Some(b) => {
                        pad(out, indent + 1);
                        out.push_str(&format!("{} => {}\n", fmt_pat(&a.pat), inline(b)));
                    }
                    None => {
                        pad(out, indent + 1);
                        out.push_str(&format!("{} =>\n", fmt_pat(&a.pat)));
                        dump_block(&a.body, indent + 2, out);
                    }
                }
            }
        }
        _ => {
            pad(out, indent);
            out.push_str(prefix);
            out.push_str(&inline(e));
            out.push('\n');
        }
    }
}

fn block_inline(b: &Block) -> String {
    let mut s = String::new();
    dump_block(b, 0, &mut s);
    let parts: Vec<&str> = s.lines().map(|l| l.trim()).collect();
    format!("[{}]", parts.join("; "))
}

pub fn fmt_pat(p: &Pattern) -> String {
    match &p.kind {
        PatKind::Wild => "_".to_string(),
        PatKind::Bind(n) => n.clone(),
        PatKind::Ctor(n, args) => {
            if args.is_empty() {
                n.clone()
            } else {
                let a: Vec<String> = args.iter().map(fmt_pat).collect();
                format!("{}({})", n, a.join(", "))
            }
        }
        PatKind::Int(v) => v.to_string(),
        PatKind::Float(v) => format!("{:?}", v),
        PatKind::Str(s) => format!("{:?}", s),
        PatKind::Bool(b) => b.to_string(),
        PatKind::Or(alts) => {
            let a: Vec<String> = alts.iter().map(fmt_pat).collect();
            a.join(" | ")
        }
    }
}

pub fn inline(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Lambda { params, body } => {
            let names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
            match body.as_slice() {
                [Stmt::Expr(e)] => format!("fn({}) {}", names.join(", "), inline(e)),
                _ => format!("fn({}) ...", names.join(", ")),
            }
        }
        ExprKind::Record { name, fields } => {
            let fs: Vec<String> = fields.iter().map(|(n, v)| format!("{}: {}", n, inline(v))).collect();
            format!("{} {{ {} }}", name, fs.join(", "))
        }
        ExprKind::Try(e) => format!("{}?", inline(e)),
        ExprKind::Int(v) => v.to_string(),
        ExprKind::Float(v) => format!("{:?}", v),
        ExprKind::Str(s) => format!("{:?}", s),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Ident(n) => n.clone(),
        ExprKind::Interp(parts) => {
            let mut s = String::from("(interp");
            for p in parts {
                match p {
                    InterpPart::Lit(t) => s.push_str(&format!(" {:?}", t)),
                    InterpPart::Expr(e) => {
                        s.push(' ');
                        s.push_str(&inline(e));
                    }
                }
            }
            s.push(')');
            s
        }
        ExprKind::List(xs) => {
            let a: Vec<String> = xs.iter().map(inline).collect();
            if a.is_empty() {
                "(list)".to_string()
            } else {
                format!("(list {})", a.join(" "))
            }
        }
        ExprKind::Unary { op, expr } => {
            let n = match op {
                UnOp::Neg => "neg",
                UnOp::Not => "not",
            };
            format!("({} {})", n, inline(expr))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            format!("({} {} {})", op.symbol(), inline(lhs), inline(rhs))
        }
        ExprKind::Pipe { lhs, rhs } => format!("(|> {} {})", inline(lhs), inline(rhs)),
        ExprKind::Call { callee, args } => {
            let mut s = format!("(call {}", inline(callee));
            for a in args {
                s.push(' ');
                s.push_str(&inline(a));
            }
            s.push(')');
            s
        }
        ExprKind::Index { target, index } => format!("(index {} {})", inline(target), inline(index)),
        ExprKind::Field { target, name } => format!("(. {} {})", inline(target), name),
        ExprKind::If { cond, then, otherwise } => {
            let mut s = format!("(if {} {}", inline(cond), block_inline(then));
            if let Some(o) = otherwise {
                s.push(' ');
                s.push_str(&block_inline(o));
            }
            s.push(')');
            s
        }
        ExprKind::Match { scrutinee, arms } => {
            let mut s = format!("(match {}", inline(scrutinee));
            for a in arms {
                s.push_str(&format!(" [{} => {}]", fmt_pat(&a.pat), block_inline(&a.body)));
            }
            s.push(')');
            s
        }
    }
}
