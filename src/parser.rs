use crate::ast::*;
use crate::lexer::{lex, StrPart, Tok, Token};

#[derive(Debug)]
pub struct ParseError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
}

type PResult<T> = Result<T, ParseError>;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    consts: Vec<(String, Span)>,
    tmp: usize,
    traits: Vec<TraitDecl>,
    impls: Vec<ImplDecl>,
    imports: Vec<ImportDecl>,
    bodyless_ok: bool,
    contract_inner: Option<FnDecl>,
    depth: usize,
}

pub fn parse(tokens: Vec<Token>) -> PResult<Program> {
    let prog = parse_unlifted(tokens)?;
    crate::lift::lift(prog)
}

pub fn parse_unlifted(tokens: Vec<Token>) -> PResult<Program> {
    let mut p = Parser { toks: tokens, pos: 0, consts: Vec::new(), tmp: 0, traits: Vec::new(), impls: Vec::new(), imports: Vec::new(), bodyless_ok: false, contract_inner: None, depth: 0 };
    p.program()
}

fn upper(n: &str) -> bool {
    n.rsplit('.').next().and_then(|s| s.chars().next()).map_or(false, char::is_uppercase)
}

enum PathElem {
    Index(Expr),
    Field(String),
}

fn set_path_expr(cur: Expr, path: &[PathElem], v: Expr, span: Span) -> Expr {
    let id = |n: &str| Expr { kind: ExprKind::Ident(n.to_string()), span };
    match path.split_first() {
        None => v,
        Some((PathElem::Index(i), rest)) => {
            let inner = Expr { kind: ExprKind::Index { target: Box::new(cur.clone()), index: Box::new(i.clone()) }, span };
            let newv = set_path_expr(inner, rest, v, span);
            Expr { kind: ExprKind::Call { callee: Box::new(id("__set_index")), args: vec![cur, i.clone(), newv] }, span }
        }
        Some((PathElem::Field(f), rest)) => {
            let inner = Expr { kind: ExprKind::Field { target: Box::new(cur.clone()), name: f.clone() }, span };
            let newv = set_path_expr(inner, rest, v, span);
            let fname = Expr { kind: ExprKind::Str(f.clone()), span };
            Expr { kind: ExprKind::Call { callee: Box::new(id("__set_field")), args: vec![cur, fname, newv] }, span }
        }
    }
}

enum DPat {
    Name(String),
    Tuple(Vec<DPat>),
}

pub const PRELUDE_LINE_BASE: usize = 1 << 20;

pub fn tuple_name(n: usize) -> String {
    format!("(tuple{})", n)
}

fn split_spec(src: &str) -> (String, Option<String>) {
    let mut depth = 0i32;
    let mut in_str = false;
    for (i, c) in src.char_indices() {
        match c {
            '"' => in_str = !in_str,
            '(' | '[' | '{' if !in_str => depth += 1,
            ')' | ']' | '}' if !in_str => depth -= 1,
            ':' if !in_str && depth == 0 => return (src[..i].to_string(), Some(src[i + 1..].to_string())),
            _ => {}
        }
    }
    (src.to_string(), None)
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Newline => "end of line".into(),
        Tok::Indent => "an unexpected indent".into(),
        Tok::Dedent => "end of block".into(),
        Tok::Eof => "end of file".into(),
        Tok::Ident(s) => format!("name '{}'", s),
        Tok::Int(v) => format!("number {}", v),
        Tok::Float(v) => format!("number {:?}", v),
        Tok::Str(_) | Tok::FStr(_) => "a string".into(),
        other => format!("{:?}", other),
    }
}

enum Infix {
    Pipe,
    Bin(BinOp),
}

fn infix_info(t: &Tok) -> Option<(Infix, u8, u8)> {
    Some(match t {
        Tok::Pipe => (Infix::Pipe, 1, 2),
        Tok::Or => (Infix::Bin(BinOp::Or), 3, 4),
        Tok::And => (Infix::Bin(BinOp::And), 5, 6),
        Tok::EqEq => (Infix::Bin(BinOp::Eq), 9, 10),
        Tok::NotEq => (Infix::Bin(BinOp::Ne), 9, 10),
        Tok::Lt => (Infix::Bin(BinOp::Lt), 9, 10),
        Tok::Le => (Infix::Bin(BinOp::Le), 9, 10),
        Tok::Gt => (Infix::Bin(BinOp::Gt), 9, 10),
        Tok::Ge => (Infix::Bin(BinOp::Ge), 9, 10),
        Tok::Plus => (Infix::Bin(BinOp::Add), 11, 12),
        Tok::Minus => (Infix::Bin(BinOp::Sub), 11, 12),
        Tok::Star => (Infix::Bin(BinOp::Mul), 13, 14),
        Tok::Slash => (Infix::Bin(BinOp::Div), 13, 14),
        Tok::Percent => (Infix::Bin(BinOp::Mod), 13, 14),
        _ => return None,
    })
}

const NOT_BP: u8 = 8;
const NEG_BP: u8 = 15;

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        let i = (self.pos + n).min(self.toks.len() - 1);
        &self.toks[i].tok
    }

    fn span(&self) -> Span {
        let t = &self.toks[self.pos];
        Span { line: t.line, col: t.col }
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn err_at<T>(&self, span: Span, msg: impl Into<String>) -> PResult<T> {
        Err(ParseError { msg: msg.into(), line: span.line, col: span.col })
    }

    fn expect(&mut self, want: Tok, what: &str) -> PResult<Token> {
        if *self.peek() == want {
            Ok(self.bump())
        } else {
            let sp = self.span();
            self.err_at(sp, format!("expected {}, found {}", what, describe(self.peek())))
        }
    }

    fn ident(&mut self, what: &str) -> PResult<String> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.bump();
                Ok(s)
            }
            other => self.err_at(sp, format!("expected {}, found {}", what, describe(&other))),
        }
    }

    fn skip_newlines(&mut self) {
        while *self.peek() == Tok::Newline {
            self.bump();
        }
    }

    fn end_stmt(&mut self) -> PResult<()> {
        match self.peek() {
            Tok::Newline => {
                self.bump();
                Ok(())
            }
            Tok::Eof | Tok::Dedent => Ok(()),
            _ => {
                if self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Dedent {
                    Ok(())
                } else {
                    let sp = self.span();
                    self.err_at(sp, format!("expected end of line, found {}", describe(self.peek())))
                }
            }
        }
    }

    fn program(&mut self) -> PResult<Program> {
        let mut items = Vec::new();
        self.skip_newlines();
        while *self.peek() != Tok::Eof {
            match self.peek().clone() {
                Tok::Ident(w) if w == "import" && matches!(self.peek_at(1), Tok::Ident(_) | Tok::Str(_)) => {
                    let span = self.span();
                    self.bump();
                    let (path, is_path) = match self.peek().clone() {
                        Tok::Str(s) => {
                            self.bump();
                            (s, true)
                        }
                        _ => (self.ident("a module name")?, false),
                    };
                    let default_alias = path.rsplit('/').next().unwrap_or(&path).trim_end_matches(".bn").to_string();
                    let alias = if matches!(self.peek().clone(), Tok::Ident(ref a) if a == "as") {
                        self.bump();
                        self.ident("a name for the module")?
                    } else {
                        default_alias
                    };
                    self.end_stmt()?;
                    self.qualify(&alias);
                    self.imports.push(ImportDecl { path, is_path, alias, span });
                }
                Tok::Ident(w) if w == "trait" && matches!(self.peek_at(1), Tok::Ident(_)) => {
                    let t = self.trait_decl()?;
                    self.traits.push(t);
                }
                Tok::Ident(w) if w == "impl" && matches!(self.peek_at(1), Tok::Ident(_)) => {
                    let i = self.impl_decl()?;
                    self.impls.push(i);
                }
                Tok::Type | Tok::Fn => {
                    items.push(self.item()?);
                    if let Some(inner) = self.contract_inner.take() {
                        items.push(Item::Fn(inner));
                    }
                }
                _ => {
                    for s in self.stmts()? {
                        items.push(Item::Stmt(s));
                    }
                }
            }
            self.skip_newlines();
        }
        Ok(Program { items, consts: std::mem::take(&mut self.consts), traits: std::mem::take(&mut self.traits), impls: std::mem::take(&mut self.impls), imports: std::mem::take(&mut self.imports) })
    }

    fn method_block(&mut self, in_trait: bool) -> PResult<Vec<(FnDecl, bool)>> {
        self.expect(Tok::Newline, "a line break before the methods")?;
        self.expect(Tok::Indent, "an indented list of methods")?;
        let mut out = Vec::new();
        self.skip_newlines();
        while *self.peek() != Tok::Dedent && *self.peek() != Tok::Eof {
            if *self.peek() != Tok::Fn {
                let sp = self.span();
                return self.err_at(sp, "expected a method declared with 'fn'");
            }
            self.bodyless_ok = in_trait;
            let f = self.fn_decl();
            self.bodyless_ok = false;
            let f = f?;
            if self.contract_inner.take().is_some() {
                return self.err_at(f.span, "'requires' and 'ensures' are only supported on top-level functions");
            }
            let has_body = !f.body.is_empty();
            out.push((f, has_body));
            self.skip_newlines();
        }
        if *self.peek() == Tok::Dedent {
            self.bump();
        }
        Ok(out)
    }

    fn trait_decl(&mut self) -> PResult<TraitDecl> {
        let span = self.span();
        self.bump();
        let name = self.ident("a trait name")?;
        let methods = self.method_block(true)?;
        Ok(TraitDecl { name, methods, span })
    }

    fn impl_decl(&mut self) -> PResult<ImplDecl> {
        let span = self.span();
        self.bump();
        let first = self.ident("a trait or type name")?;
        let (trait_name, ty) = if matches!(self.peek(), Tok::For) {
            self.bump();
            (Some(first), self.ident("a type name")?)
        } else {
            (None, first)
        };
        let methods = if *self.peek() == Tok::Newline && *self.peek_at(1) == Tok::Indent {
            self.method_block(false)?.into_iter().map(|(f, _)| f).collect()
        } else {
            self.end_stmt()?;
            Vec::new()
        };
        Ok(ImplDecl { trait_name, ty, methods, span })
    }

    fn item(&mut self) -> PResult<Item> {
        match self.peek() {
            Tok::Type => Ok(Item::Type(self.type_decl()?)),
            Tok::Fn => Ok(Item::Fn(self.fn_decl()?)),
            _ => Ok(Item::Stmt(self.stmt()?)),
        }
    }

    fn type_decl(&mut self) -> PResult<TypeDecl> {
        let span = self.span();
        self.bump();
        let name = self.ident("a type name")?;
        let mut tparams: Vec<String> = Vec::new();
        if *self.peek() == Tok::Lt {
            self.bump();
            while *self.peek() != Tok::Gt {
                tparams.push(self.ident("a type parameter")?);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::Gt, "'>'")?;
        }
        self.expect(Tok::Eq, "'='")?;
        if *self.peek() == Tok::LBrace {
            self.bump();
            let mut fields = Vec::new();
            while *self.peek() != Tok::RBrace {
                let fname = self.ident("a field name")?;
                let ty = if *self.peek() == Tok::Colon {
                    self.bump();
                    Some(self.type_expr()?)
                } else {
                    None
                };
                fields.push(Field { name: fname, ty });
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RBrace, "'}'")?;
            self.end_stmt()?;
            return Ok(TypeDecl { name: name.clone(), params: tparams, variants: vec![Variant { name, fields, span }], span });
        }
        let mut variants = vec![self.variant()?];
        while *self.peek() == Tok::Bar {
            self.bump();
            variants.push(self.variant()?);
        }
        self.end_stmt()?;
        Ok(TypeDecl { name, params: tparams, variants, span })
    }

    fn variant(&mut self) -> PResult<Variant> {
        let span = self.span();
        let name = self.ident("a variant name")?;
        let mut fields = Vec::new();
        if *self.peek() == Tok::LParen {
            self.bump();
            while *self.peek() != Tok::RParen {
                let fname = self.ident("a field name")?;
                let ty = if *self.peek() == Tok::Colon {
                    self.bump();
                    Some(self.type_expr()?)
                } else {
                    None
                };
                fields.push(Field { name: fname, ty });
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RParen, "')'")?;
        }
        Ok(Variant { name, fields, span })
    }

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        let span = self.span();
        if *self.peek() == Tok::LParen {
            self.bump();
            let mut args = Vec::new();
            while *self.peek() != Tok::RParen {
                args.push(self.type_expr()?);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RParen, "')'")?;
            if args.len() < 2 || args.len() > 8 {
                return self.err_at(span, "a tuple type needs 2 to 8 element types");
            }
            return Ok(TypeExpr { name: tuple_name(args.len()), args, unit: None, span });
        }
        let name = self.ident("a type name")?;
        let mut args = Vec::new();
        let mut unit = None;
        if *self.peek() == Tok::LBracket {
            self.bump();
            loop {
                args.push(self.type_expr()?);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RBracket, "']'")?;
        } else if *self.peek() == Tok::Lt {
            self.bump();
            let mut u = String::new();
            loop {
                match self.peek().clone() {
                    Tok::Ident(s) => u.push_str(&s),
                    Tok::Star => u.push('*'),
                    Tok::Slash => u.push('/'),
                    Tok::Int(n) => u.push_str(&n.to_string()),
                    _ => break,
                }
                self.bump();
            }
            if u.is_empty() {
                let sp = self.span();
                return self.err_at(sp, "expected a unit such as m or m/s after '<'");
            }
            self.expect(Tok::Gt, "'>'")?;
            unit = Some(u);
        }
        Ok(TypeExpr { name, args, unit, span })
    }

    fn fn_decl(&mut self) -> PResult<FnDecl> {
        let span = self.span();
        self.bump();
        let name = self.ident("a function name")?;
        let mut tparams: Vec<String> = Vec::new();
        let mut bounds: Vec<(String, String)> = Vec::new();
        if *self.peek() == Tok::Lt {
            self.bump();
            while *self.peek() != Tok::Gt {
                let tp = self.ident("a type parameter")?;
                if *self.peek() == Tok::Colon {
                    self.bump();
                    let b = self.ident("a trait name")?;
                    bounds.push((tp.clone(), b));
                }
                tparams.push(tp);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::Gt, "'>'")?;
        }
        self.expect(Tok::LParen, "'('")?;
        let mut params = Vec::new();
        let mut refine_in = Vec::new();
        let mut refine_out = Vec::new();
        while *self.peek() != Tok::RParen {
            let psp = self.span();
            let pname = self.ident("a parameter name")?;
            let ty = if *self.peek() == Tok::Colon {
                self.bump();
                Some(self.type_expr()?)
            } else {
                None
            };
            if ty.is_some() && matches!(self.peek(), Tok::Ident(w) if w == "where") {
                self.bump();
                refine_in.push(self.expr(0)?);
            }
            params.push(Param { name: pname, ty, span: psp });
            if *self.peek() == Tok::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(Tok::RParen, "')'")?;
        let ret = if *self.peek() == Tok::Arrow {
            self.bump();
            Some(self.type_expr()?)
        } else {
            None
        };
        if ret.is_some() && matches!(self.peek(), Tok::Ident(w) if w == "where") {
            self.bump();
            refine_out.push(self.expr(0)?);
        }
        let mut uses = None;
        if matches!(self.peek(), Tok::Ident(w) if w == "uses") {
            self.bump();
            self.expect(Tok::LBrace, "'{'")?;
            let mut list = Vec::new();
            while *self.peek() != Tok::RBrace {
                let at = self.span();
                let e = self.ident("an effect name")?;
                if !crate::effects::EFFECTS.contains(&e.as_str()) {
                    return self.err_at(at, format!("unknown effect '{}'; the effects are {}", e, crate::effects::EFFECTS.join(", ")));
                }
                list.push(e);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RBrace, "'}'")?;
            uses = Some(list);
        }
        let mut requires = refine_in;
        let mut ensures = refine_out;
        let body = if self.bodyless_ok && !(*self.peek() == Tok::Newline && *self.peek_at(1) == Tok::Indent) {
            Vec::new()
        } else {
            self.expect(Tok::Newline, "a line break before an indented block")?;
            self.expect(Tok::Indent, "an indented block")?;
            loop {
                let post = match (self.peek(), self.peek_at(1)) {
                    (Tok::Ident(w), next) if (w == "requires" || w == "ensures") && !matches!(next, Tok::Eq | Tok::Newline | Tok::Dot | Tok::LBracket | Tok::Comma) => w == "ensures",
                    _ => break,
                };
                self.bump();
                let e = self.expr(0)?;
                self.end_stmt()?;
                self.skip_newlines();
                if post {
                    ensures.push(e);
                } else {
                    requires.push(e);
                }
            }
            let mut stmts = Vec::new();
            while *self.peek() != Tok::Dedent && *self.peek() != Tok::Eof {
                stmts.extend(self.stmts()?);
                self.skip_newlines();
            }
            self.expect(Tok::Dedent, "end of block")?;
            stmts
        };
        let mut f = FnDecl { name, tparams, bounds, params, ret, body, span, uses };
        if !requires.is_empty() || !ensures.is_empty() {
            self.add_contracts(&mut f, requires, ensures)?;
        }
        Ok(f)
    }

    fn add_contracts(&mut self, f: &mut FnDecl, requires: Vec<Expr>, ensures: Vec<Expr>) -> PResult<()> {
        let name = f.name.clone();
        let check = |kind: &str, e: Expr| {
            let span = e.span;
            let msg = Expr { kind: ExprKind::Str(format!("'{}' of {} failed (line {})", kind, name, span.line)), span };
            let callee = Box::new(Expr { kind: ExprKind::Ident("assert".to_string()), span });
            Stmt::Expr(Expr { kind: ExprKind::Call { callee, args: vec![e, msg] }, span })
        };
        let mut body: Block = requires.into_iter().map(|e| check("requires", e)).collect();
        if ensures.is_empty() {
            body.append(&mut f.body);
        } else {
            if f.params.iter().any(|p| p.name == "result") {
                return self.err_at(f.span, "a function with 'ensures' cannot have a parameter named 'result'");
            }
            let span = f.span;
            let inner = format!("_{}__body", f.name);
            let id = |n: &str| Expr { kind: ExprKind::Ident(n.to_string()), span };
            let args = f.params.iter().map(|p| id(&p.name)).collect();
            let call = Expr { kind: ExprKind::Call { callee: Box::new(id(&inner)), args }, span };
            body.push(Stmt::Assign { name: "result".to_string(), value: call, span });
            body.extend(ensures.into_iter().map(|e| check("ensures", e)));
            body.push(Stmt::Expr(id("result")));
            let mut hidden = f.clone();
            hidden.name = inner;
            hidden.uses = None;
            self.contract_inner = Some(hidden);
        }
        f.body = body;
        Ok(())
    }

    fn qualify(&mut self, alias: &str) {
        let mut i = self.pos;
        while i + 2 < self.toks.len() {
            let joined = match (&self.toks[i].tok, &self.toks[i + 1].tok, &self.toks[i + 2].tok) {
                (Tok::Ident(a), Tok::Dot, Tok::Ident(n)) if a == alias && upper(n) && (i == 0 || self.toks[i - 1].tok != Tok::Dot) => Some(format!("{}.{}", a, n)),
                _ => None,
            };
            if let Some(name) = joined {
                self.toks[i].tok = Tok::Ident(name);
                self.toks.drain(i + 1..i + 3);
            }
            i += 1;
        }
    }

    fn block(&mut self) -> PResult<Block> {
        self.expect(Tok::Newline, "a line break before an indented block")?;
        self.expect(Tok::Indent, "an indented block")?;
        let mut stmts = Vec::new();
        while *self.peek() != Tok::Dedent && *self.peek() != Tok::Eof {
            stmts.extend(self.stmts()?);
            self.skip_newlines();
        }
        self.expect(Tok::Dedent, "end of block")?;
        Ok(stmts)
    }

    fn stmts(&mut self) -> PResult<Vec<Stmt>> {
        if self.is_destructure_head() {
            return self.destructure();
        }
        Ok(vec![self.stmt()?])
    }

    fn is_destructure_head(&self) -> bool {
        let mut i = self.pos;
        if self.toks[i].tok == Tok::Let {
            i += 1;
        }
        match self.toks.get(i).map(|t| &t.tok) {
            Some(Tok::Ident(_)) | Some(Tok::LParen) => {}
            _ => return false,
        }
        let mut depth = 0i32;
        let mut commas = 0;
        while let Some(t) = self.toks.get(i) {
            match &t.tok {
                Tok::Ident(_) => {}
                Tok::Comma => commas += 1,
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                }
                Tok::Eq => return depth == 0 && commas > 0,
                _ => return false,
            }
            i += 1;
        }
        false
    }

    fn dpat(&mut self) -> PResult<DPat> {
        if *self.peek() == Tok::LParen {
            self.bump();
            let mut elems = Vec::new();
            while *self.peek() != Tok::RParen {
                elems.push(self.dpat()?);
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(Tok::RParen, "')'")?;
            return Ok(DPat::Tuple(elems));
        }
        let sp = self.span();
        let n = self.ident("a variable name")?;
        if *self.peek() == Tok::LParen {
            return self.err_at(sp, "only variable names can be assigned to here");
        }
        Ok(DPat::Name(n))
    }

    fn dpat_top(&mut self) -> PResult<DPat> {
        let first = self.dpat()?;
        if *self.peek() != Tok::Comma {
            return Ok(first);
        }
        let mut elems = vec![first];
        while *self.peek() == Tok::Comma {
            self.bump();
            elems.push(self.dpat()?);
        }
        Ok(DPat::Tuple(elems))
    }

    fn expr_or_tuple(&mut self) -> PResult<Expr> {
        let span = self.span();
        let first = self.expr(0)?;
        if *self.peek() != Tok::Comma {
            return Ok(first);
        }
        let mut elems = vec![first];
        while *self.peek() == Tok::Comma {
            self.bump();
            elems.push(self.expr(0)?);
        }
        if elems.len() > 8 {
            return self.err_at(span, "a tuple can have at most 8 elements");
        }
        Ok(Expr { kind: ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident(tuple_name(elems.len())), span }), args: elems }, span })
    }

    fn fresh(&mut self, base: &str) -> String {
        self.tmp += 1;
        format!("__{}{}", base, self.tmp)
    }

    fn lower_dpat(&mut self, p: &DPat, src: &str, span: Span, out: &mut Vec<Stmt>) {
        if let DPat::Tuple(elems) = p {
            for (i, e) in elems.iter().enumerate() {
                let field = Expr {
                    kind: ExprKind::Field { target: Box::new(Expr { kind: ExprKind::Ident(src.to_string()), span }), name: format!("_{}", i) },
                    span,
                };
                match e {
                    DPat::Name(n) if n == "_" => {}
                    DPat::Name(n) => out.push(Stmt::Assign { name: n.clone(), value: field, span }),
                    DPat::Tuple(_) => {
                        let t = self.fresh("d");
                        out.push(Stmt::Assign { name: t.clone(), value: field, span });
                        self.lower_dpat(e, &t, span, out);
                    }
                }
            }
        }
    }

    fn destructure(&mut self) -> PResult<Vec<Stmt>> {
        let span = self.span();
        if *self.peek() == Tok::Let {
            self.bump();
        }
        let pat = self.dpat_top()?;
        self.expect(Tok::Eq, "'='")?;
        let value = self.expr_or_tuple()?;
        self.end_stmt()?;
        let tmp = self.fresh("d");
        let mut out = vec![Stmt::Assign { name: tmp.clone(), value, span }];
        self.lower_dpat(&pat, &tmp, span, &mut out);
        Ok(out)
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Let => {
                self.bump();
                let name = self.ident("a variable name")?;
                let ty = if *self.peek() == Tok::Colon {
                    self.bump();
                    Some(self.type_expr()?)
                } else {
                    None
                };
                self.expect(Tok::Eq, "'='")?;
                let value = self.expr(0)?;
                self.end_stmt()?;
                Ok(Stmt::Let { name, ty, value, span })
            }
            Tok::Return => {
                self.bump();
                let value = match self.peek() {
                    Tok::Newline | Tok::Eof | Tok::Dedent => None,
                    _ => Some(self.expr_or_tuple()?),
                };
                self.end_stmt()?;
                Ok(Stmt::Return { value, span })
            }
            Tok::Break => {
                self.bump();
                self.end_stmt()?;
                Ok(Stmt::Break { span })
            }
            Tok::Continue => {
                self.bump();
                self.end_stmt()?;
                Ok(Stmt::Continue { span })
            }
            Tok::While => {
                self.bump();
                let cond = self.expr(0)?;
                let body = self.block()?;
                Ok(Stmt::While { cond, body, span })
            }
            Tok::For if *self.peek_at(1) == Tok::LParen || (matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Comma) => {
                self.bump();
                let pat = self.dpat_top()?;
                self.expect(Tok::In, "'in'")?;
                let iter = self.expr(0)?;
                let mut body = self.block()?;
                let var = self.fresh("f");
                let mut pre = Vec::new();
                self.lower_dpat(&pat, &var, span, &mut pre);
                pre.extend(body.drain(..));
                Ok(Stmt::For { var, iter, body: pre, span })
            }
            Tok::For => {
                self.bump();
                let var = self.ident("a loop variable")?;
                self.expect(Tok::In, "'in'")?;
                let iter = self.expr(0)?;
                let body = self.block()?;
                Ok(Stmt::For { var, iter, body, span })
            }
            Tok::Ident(name) if *self.peek_at(1) == Tok::Eq => {
                self.bump();
                self.bump();
                let value = self.expr(0)?;
                self.end_stmt()?;
                Ok(Stmt::Assign { name, value, span })
            }
            Tok::Ident(w) if w == "const" && matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Eq => {
                self.bump();
                let name = self.ident("a constant name")?;
                self.bump();
                let value = self.expr(0)?;
                self.end_stmt()?;
                self.consts.push((name.clone(), span));
                Ok(Stmt::Assign { name, value, span })
            }
            _ => {
                let e = self.expr(0)?;
                if *self.peek() == Tok::Eq {
                    let mut path: Vec<PathElem> = Vec::new();
                    let mut cur = e;
                    let name = loop {
                        match cur.kind {
                            ExprKind::Index { target, index } => {
                                path.push(PathElem::Index(*index));
                                cur = *target;
                            }
                            ExprKind::Field { target, name } => {
                                path.push(PathElem::Field(name));
                                cur = *target;
                            }
                            ExprKind::Ident(n) if !path.is_empty() => break n,
                            _ => return self.err_at(span, "only a variable, an element of an array or a field can be assigned to"),
                        }
                    };
                    path.reverse();
                    self.bump();
                    let value = self.expr(0)?;
                    self.end_stmt()?;
                    if path.iter().all(|p| matches!(p, PathElem::Index(_))) {
                        let indices: Vec<Expr> = path.into_iter().map(|p| if let PathElem::Index(i) = p { i } else { unreachable!() }).collect();
                        return Ok(Stmt::AssignIndex { name, indices, value, span });
                    }
                    let base = Expr { kind: ExprKind::Ident(name.clone()), span };
                    let new_value = set_path_expr(base, &path, value, span);
                    return Ok(Stmt::Assign { name, value: new_value, span });
                }
                self.end_stmt()?;
                Ok(Stmt::Expr(e))
            }
        }
    }

    fn expr(&mut self, min_bp: u8) -> PResult<Expr> {
        self.depth += 1;
        if self.depth > 500 {
            let sp = self.span();
            return self.err_at(sp, "this expression is nested too deeply");
        }
        let result = self.expr_inner(min_bp);
        self.depth -= 1;
        result
    }

    fn expr_inner(&mut self, min_bp: u8) -> PResult<Expr> {
        let mut lhs = self.prefix()?;
        loop {
            let tok = self.peek().clone();
            let span = lhs.span;
            if matches!(tok, Tok::LParen | Tok::LBracket) && self.pos > 0 && self.toks[self.pos - 1].tok == Tok::Dedent {
                break;
            }
            match tok {
                Tok::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    while *self.peek() != Tok::RParen {
                        args.push(self.expr(0)?);
                        if *self.peek() == Tok::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.expect(Tok::RParen, "')'")?;
                    lhs = Expr { kind: ExprKind::Call { callee: Box::new(lhs), args }, span };
                    continue;
                }
                Tok::LBracket => {
                    self.bump();
                    let mut start: Option<Expr> = None;
                    if *self.peek() != Tok::Colon {
                        start = Some(self.expr(0)?);
                    }
                    if *self.peek() == Tok::Colon {
                        self.bump();
                        let mut end: Option<Expr> = None;
                        if *self.peek() != Tok::RBracket {
                            end = Some(self.expr(0)?);
                        }
                        self.expect(Tok::RBracket, "']'")?;
                        let zero = Expr { kind: ExprKind::Int(0), span };
                        let mut args = vec![lhs, start.unwrap_or(zero)];
                        if let Some(e) = end {
                            args.push(e);
                        }
                        lhs = Expr { kind: ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident("__slice".to_string()), span }), args }, span };
                        continue;
                    }
                    let index = start.unwrap();
                    self.expect(Tok::RBracket, "']'")?;
                    lhs = Expr {
                        kind: ExprKind::Index { target: Box::new(lhs), index: Box::new(index) },
                        span,
                    };
                    continue;
                }
                Tok::Dot => {
                    self.bump();
                    let name = match self.peek().clone() {
                        Tok::Int(n) => {
                            self.bump();
                            format!("_{}", n)
                        }
                        _ => self.ident("a field name after '.'")?,
                    };
                    lhs = Expr { kind: ExprKind::Field { target: Box::new(lhs), name }, span };
                    continue;
                }
                Tok::Question => {
                    self.bump();
                    lhs = Expr { kind: ExprKind::Try(Box::new(lhs)), span };
                    continue;
                }
                Tok::Sup(n) => {
                    self.bump();
                    let two = Expr { kind: ExprKind::Int(n as i64), span };
                    lhs = Expr { kind: ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident("pow".to_string()), span }), args: vec![lhs, two] }, span };
                    continue;
                }
                Tok::DotDot | Tok::DotDotEq if 2 >= min_bp => {
                    let inclusive = tok == Tok::DotDotEq;
                    self.bump();
                    let rhs = self.expr(3)?;
                    let hi = if inclusive {
                        let one = Expr { kind: ExprKind::Int(1), span };
                        Expr { kind: ExprKind::Binary { op: BinOp::Add, lhs: Box::new(rhs), rhs: Box::new(one) }, span }
                    } else {
                        rhs
                    };
                    lhs = Expr { kind: ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident("range".to_string()), span }), args: vec![lhs, hi] }, span };
                    continue;
                }
                _ => {}
            }
            let (op, lbp, rbp) = match infix_info(&tok) {
                Some(x) => x,
                None => break,
            };
            if lbp < min_bp {
                break;
            }
            self.bump();
            let rhs = self.expr(rbp)?;
            let kind = match op {
                Infix::Pipe => ExprKind::Pipe { lhs: Box::new(lhs), rhs: Box::new(rhs) },
                Infix::Bin(b) => ExprKind::Binary { op: b, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            };
            lhs = Expr { kind, span };
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> PResult<Expr> {
        let t = self.bump();
        let span = Span { line: t.line, col: t.col };
        let kind = match t.tok {
            Tok::Int(v) => ExprKind::Int(v),
            Tok::Float(v) => ExprKind::Float(v),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::FStr(parts) => {
                let mut out = Vec::new();
                for p in parts {
                    match p {
                        StrPart::Lit(t) => out.push(InterpPart::Lit(t)),
                        StrPart::Code { src, line, col } => {
                            let (code, spec) = split_spec(&src);
                            let e = self.interp_expr(&code, line, col)?;
                            match spec {
                                None => out.push(InterpPart::Expr(e)),
                                Some(sp) => {
                                    if let Err(m) = crate::stdlib::check_spec(&sp) {
                                        return self.err_at(Span { line, col }, format!("bad format '{}': {}", sp, m));
                                    }
                                    let fmt = Expr { kind: ExprKind::Ident("__fmt".to_string()), span: e.span };
                                    let sp_e = Expr { kind: ExprKind::Str(sp), span: e.span };
                                    let sp2 = e.span;
                                    out.push(InterpPart::Expr(Expr { kind: ExprKind::Call { callee: Box::new(fmt), args: vec![e, sp_e] }, span: sp2 }));
                                }
                            }
                        }
                    }
                }
                ExprKind::Interp(out)
            }
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::Ident(n) => {
                if *self.peek() == Tok::LBrace && upper(&n) {
                    self.bump();
                    let mut fields: Vec<(String, Expr)> = Vec::new();
                    while *self.peek() != Tok::RBrace {
                        let fsp = self.span();
                        let fname = self.ident("a field name")?;
                        let value = if *self.peek() == Tok::Colon {
                            self.bump();
                            self.expr(0)?
                        } else {
                            Expr { kind: ExprKind::Ident(fname.clone()), span: fsp }
                        };
                        fields.push((fname, value));
                        if *self.peek() == Tok::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.expect(Tok::RBrace, "'}'")?;
                    ExprKind::Record { name: n, fields }
                } else {
                    ExprKind::Ident(n)
                }
            }
            Tok::Sqrt => {
                let e = self.expr(NEG_BP)?;
                ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident("sqrt".to_string()), span }), args: vec![e] }
            }
            Tok::LBrace => {
                let mut args: Vec<Expr> = Vec::new();
                let mut is_set = false;
                let mut first = true;
                while *self.peek() != Tok::RBrace {
                    args.push(self.expr(0)?);
                    if first {
                        is_set = *self.peek() != Tok::Colon;
                        first = false;
                    }
                    if !is_set {
                        self.expect(Tok::Colon, "':' between a key and its value")?;
                        args.push(self.expr(0)?);
                    } else if *self.peek() == Tok::Colon {
                        return self.err_at(span, "a set has no values: write {1, 2} for a set or {1: 2} for a map");
                    }
                    if *self.peek() == Tok::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(Tok::RBrace, "'}'")?;
                let callee = if is_set { "__set" } else { "__map" };
                ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident(callee.to_string()), span }), args }
            }
            Tok::Fn => {
                self.expect(Tok::LParen, "'(' after fn")?;
                let mut params = Vec::new();
                while *self.peek() != Tok::RParen {
                    let psp = self.span();
                    let pname = self.ident("a parameter name")?;
                    let ty = if *self.peek() == Tok::Colon {
                        self.bump();
                        Some(self.type_expr()?)
                    } else {
                        None
                    };
                    params.push(Param { name: pname, ty, span: psp });
                    if *self.peek() == Tok::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(Tok::RParen, "')'")?;
                let body: Block = if *self.peek() == Tok::Newline && *self.peek_at(1) == Tok::Indent {
                    self.block()?
                } else {
                    vec![Stmt::Expr(self.expr(0)?)]
                };
                ExprKind::Lambda { params, body }
            }
            Tok::LParen => {
                let e = self.expr(0)?;
                if *self.peek() == Tok::Comma {
                    let mut elems = vec![e];
                    while *self.peek() == Tok::Comma {
                        self.bump();
                        if *self.peek() == Tok::RParen {
                            break;
                        }
                        elems.push(self.expr(0)?);
                    }
                    self.expect(Tok::RParen, "')'")?;
                    if elems.len() > 8 {
                        return self.err_at(span, "a tuple can have at most 8 elements");
                    }
                    let name = tuple_name(elems.len());
                    return Ok(Expr { kind: ExprKind::Call { callee: Box::new(Expr { kind: ExprKind::Ident(name), span }), args: elems }, span });
                }
                self.expect(Tok::RParen, "')'")?;
                return Ok(e);
            }
            Tok::LBracket => {
                let mut xs = Vec::new();
                while *self.peek() != Tok::RBracket {
                    xs.push(self.expr(0)?);
                    if *self.peek() == Tok::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(Tok::RBracket, "']'")?;
                ExprKind::List(xs)
            }
            Tok::Minus => {
                let e = self.expr(NEG_BP)?;
                ExprKind::Unary { op: UnOp::Neg, expr: Box::new(e) }
            }
            Tok::Not => {
                let e = self.expr(NOT_BP)?;
                ExprKind::Unary { op: UnOp::Not, expr: Box::new(e) }
            }
            Tok::If => return self.if_expr(span),
            Tok::Match => return self.match_expr(span),
            other => {
                return self.err_at(span, format!("expected an expression, found {}", describe(&other)));
            }
        };
        Ok(Expr { kind, span })
    }

    fn interp_expr(&self, src: &str, line: usize, col: usize) -> PResult<Expr> {
        let lead = src.chars().take_while(|c| c.is_whitespace()).count();
        let code = src.trim();
        let base_col = col + lead;
        let toks = lex(code).map_err(|e| ParseError {
            msg: e.msg,
            line,
            col: base_col + e.col - 1,
        })?;
        let toks: Vec<Token> = toks
            .into_iter()
            .map(|t| Token { tok: t.tok, line, col: base_col + t.col - 1 })
            .collect();
        let mut sub = Parser { toks, pos: 0, consts: Vec::new(), tmp: 0, traits: Vec::new(), impls: Vec::new(), imports: Vec::new(), bodyless_ok: false, contract_inner: None, depth: 0 };
        let e = sub.expr(0)?;
        match sub.peek() {
            Tok::Newline | Tok::Eof => Ok(e),
            other => {
                let sp = sub.span();
                sub.err_at(sp, format!("unexpected {} in string interpolation", describe(other)))
            }
        }
    }

    fn if_expr(&mut self, span: Span) -> PResult<Expr> {
        let cond = self.expr(0)?;
        let then = self.block()?;
        let otherwise = if *self.peek() == Tok::Else {
            self.bump();
            if *self.peek() == Tok::If {
                let sp = self.span();
                self.bump();
                let nested = self.if_expr(sp)?;
                Some(vec![Stmt::Expr(nested)])
            } else {
                Some(self.block()?)
            }
        } else {
            None
        };
        Ok(Expr { kind: ExprKind::If { cond: Box::new(cond), then, otherwise }, span })
    }

    fn match_expr(&mut self, span: Span) -> PResult<Expr> {
        let scrutinee = self.expr(0)?;
        self.expect(Tok::Newline, "a line break after the match value")?;
        self.expect(Tok::Indent, "an indented list of match arms")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if *self.peek() == Tok::Dedent || *self.peek() == Tok::Eof {
                break;
            }
            let pat = self.pattern()?;
            self.expect(Tok::FatArrow, "'=>'")?;
            let body = if *self.peek() == Tok::Newline {
                self.block()?
            } else {
                let e = self.expr(0)?;
                self.end_stmt()?;
                vec![Stmt::Expr(e)]
            };
            arms.push(Arm { pat, body });
        }
        if arms.is_empty() {
            return self.err_at(span, "a match needs at least one arm");
        }
        self.expect(Tok::Dedent, "end of match")?;
        Ok(Expr { kind: ExprKind::Match { scrutinee: Box::new(scrutinee), arms }, span })
    }

    fn pattern(&mut self) -> PResult<Pattern> {
        let span = self.span();
        let first = self.pattern_atom()?;
        if *self.peek() == Tok::Bar {
            let mut alts = vec![first];
            while *self.peek() == Tok::Bar {
                self.bump();
                alts.push(self.pattern_atom()?);
            }
            return Ok(Pattern { kind: PatKind::Or(alts), span });
        }
        Ok(first)
    }

    fn pattern_atom(&mut self) -> PResult<Pattern> {
        let t = self.bump();
        let span = Span { line: t.line, col: t.col };
        let kind = match t.tok {
            Tok::Ident(n) => {
                if n == "_" {
                    PatKind::Wild
                } else if upper(&n) {
                    let mut args = Vec::new();
                    if *self.peek() == Tok::LParen {
                        self.bump();
                        while *self.peek() != Tok::RParen {
                            args.push(self.pattern()?);
                            if *self.peek() == Tok::Comma {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                        self.expect(Tok::RParen, "')'")?;
                    }
                    PatKind::Ctor(n, args)
                } else {
                    PatKind::Bind(n)
                }
            }
            Tok::LParen => {
                let mut args = Vec::new();
                while *self.peek() != Tok::RParen {
                    args.push(self.pattern()?);
                    if *self.peek() == Tok::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(Tok::RParen, "')'")?;
                if args.len() == 1 {
                    return Ok(args.pop().unwrap());
                }
                if args.len() > 8 || args.is_empty() {
                    return self.err_at(span, "a tuple pattern needs 2 to 8 elements");
                }
                PatKind::Ctor(tuple_name(args.len()), args)
            }
            Tok::Int(v) => PatKind::Int(v),
            Tok::Float(v) => PatKind::Float(v),
            Tok::Str(s) => PatKind::Str(s),
            Tok::True => PatKind::Bool(true),
            Tok::False => PatKind::Bool(false),
            Tok::Minus => match self.bump().tok {
                Tok::Int(v) => PatKind::Int(-v),
                Tok::Float(v) => PatKind::Float(-v),
                _ => return self.err_at(span, "expected a number after '-' in a pattern"),
            },
            other => {
                return self.err_at(span, format!("expected a pattern, found {}", describe(&other)));
            }
        };
        Ok(Pattern { kind, span })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    fn dump(src: &str) -> String {
        let toks = lex(src).expect("lex");
        let p = parse_unlifted(toks).expect("parse");
        dump_program(&p)
    }

    fn fails(src: &str) -> ParseError {
        let toks = lex(src).expect("lex");
        parse(toks).expect_err("should fail")
    }

    #[test]
    fn precedence_arithmetic() {
        assert_eq!(dump("x = 1 + 2 * 3\n"), "x = (+ 1 (* 2 3))\n");
        assert_eq!(dump("x = (1 + 2) * 3\n"), "x = (* (+ 1 2) 3)\n");
        assert_eq!(dump("x = -a * b\n"), "x = (* (neg a) b)\n");
    }

    #[test]
    fn pipe_is_lowest() {
        assert_eq!(dump("t = p * 1.18 |> sum\n"), "t = (|> (* p 1.18) sum)\n");
    }

    #[test]
    fn pipe_is_left_associative() {
        assert_eq!(dump("r = a |> f |> g(1)\n"), "r = (|> (|> a f) (call g 1))\n");
    }

    #[test]
    fn leading_pipe_continuation() {
        let src = "r = xs\n    |> map(f)\n    |> sum\n";
        assert_eq!(dump(src), "r = (|> (|> xs (call map f)) sum)\n");
    }

    #[test]
    fn logic_and_comparison() {
        assert_eq!(
            dump("ok = not a == b and c or d\n"),
            "ok = (or (and (not (== a b)) c) d)\n"
        );
    }

    #[test]
    fn calls_index_field() {
        assert_eq!(dump("y = f(1, 2)[0].x\n"), "y = (. (index (call f 1 2) 0) x)\n");
    }

    #[test]
    fn list_literal_multiline() {
        assert_eq!(dump("xs = [1,\n  2,\n  3]\n"), "xs = (list 1 2 3)\n");
    }

    #[test]
    fn function_with_match() {
        let src = "type Shape = Circle(r) | Square(s)\n\nfn area(s) -> float\n    match s\n        Circle(r) => 3.14159 * r * r\n        Square(x) => x * x\n";
        let want = "type Shape = Circle(r) | Square(s)\nfn area(s) -> float\n  match s\n    Circle(r) => (* (* 3.14159 r) r)\n    Square(x) => (* x x)\n";
        assert_eq!(dump(src), want);
    }

    #[test]
    fn if_else_chain() {
        let src = "if a\n    x\nelse if b\n    y\nelse\n    z\n";
        let want = "if a\n  x\nelse\n  if b\n    y\n  else\n    z\n";
        assert_eq!(dump(src), want);
    }

    #[test]
    fn if_as_value() {
        let src = "m = if a > b\n    a\nelse\n    b\nprint(m)\n";
        assert_eq!(dump(src), "m = if (> a b)\n  a\nelse\n  b\n(call print m)\n");
    }

    #[test]
    fn loops_and_assignment() {
        let src = "i = 0\nwhile i < 3\n    print(i)\n    i = i + 1\nfor x in xs\n    print(x)\n";
        let want = "i = 0\nwhile (< i 3)\n  (call print i)\n  i = (+ i 1)\nfor x in xs\n  (call print x)\n";
        assert_eq!(dump(src), want);
    }

    #[test]
    fn typed_params_and_units() {
        let src = "fn speed(d: float<m>, t: float<s>) -> float<m/s>\n    d / t\n";
        let want = "fn speed(d: float<m>, t: float<s>) -> float<m/s>\n  (/ d t)\n";
        assert_eq!(dump(src), want);
    }

    #[test]
    fn match_patterns() {
        let src = "match v\n    Some(0) | None => 1\n    Some(n) => n\n    _ => 2\n";
        let want = "match v\n  Some(0) | None => 1\n  Some(n) => n\n  _ => 2\n";
        assert_eq!(dump(src), want);
    }

    #[test]
    fn scientific_notation() {
        assert_eq!(dump("x = 1e3 + 2.5E-1\n"), "x = (+ 1000.0 0.25)\n");
        assert_eq!(dump("x = 6.02e+23\n"), "x = 6.02e23\n");
        assert_eq!(dump("x = 1_0e1\n"), "x = 100.0\n");
        let toks = lex("x = 3e\n").unwrap();
        assert_eq!(toks[2].tok, Tok::Int(3));
        assert_eq!(toks[3].tok, Tok::Ident("e".to_string()));
    }

    #[test]
    fn string_interpolation() {
        assert_eq!(dump("s = \"a {x} b {y + 1}\"\n"), "s = (interp \"a \" x \" b \" (+ y 1))\n");
        assert_eq!(dump("s = \"{ n }\"\n"), "s = (interp n)\n");
        assert_eq!(dump("s = \"\\{x\\}\"\n"), "s = \"{x}\"\n");
    }

    #[test]
    fn interpolation_errors_point_inside_the_string() {
        let e = fails("s = \"ab {1 +} cd\"\n");
        assert!(e.msg.contains("expected an expression"), "{}", e.msg);
        assert_eq!(e.line, 1);
        assert!(e.col > 7, "col {}", e.col);
    }

    #[test]
    fn error_missing_block() {
        let e = fails("fn f()\nx = 1\n");
        assert!(e.msg.contains("indented block"), "{}", e.msg);
        assert_eq!(e.line, 2);
    }

    #[test]
    fn error_bad_expression() {
        let e = fails("x = 1 +\n");
        assert!(e.msg.contains("expected an expression"), "{}", e.msg);
    }

    #[test]
    fn error_unexpected_indent() {
        let e = fails("    x = 1\n");
        assert!(e.msg.contains("expected an expression"), "{}", e.msg);
    }
}
