#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Lit(String),
    Code { src: String, line: usize, col: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    FStr(Vec<StrPart>),
    Ident(String),
    Fn, Let, If, Else, Match, Return, For, In, While, Break, Continue, Type, True, False,
    And, Or, Not,
    Plus, Minus, Star, Slash, Percent,
    Eq, EqEq, NotEq, Lt, Le, Gt, Ge,
    Pipe,
    Bar,
    Arrow,
    FatArrow,
    LParen, RParen, LBracket, RBracket,
    Comma, Colon, Dot, DotDot, DotDotEq, LBrace, RBrace, Question, Sqrt, Sup(u8),
    Newline, Indent, Dedent, Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct LexError {
    pub msg: String,
    pub line: usize,
    pub col: usize,
}

struct Lx {
    c: Vec<char>,
    i: usize,
    line: usize,
    col: usize,
}

impl Lx {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn peek2(&self) -> Option<char> {
        self.c.get(self.i + 1).copied()
    }
    fn peek3(&self) -> Option<char> {
        self.c.get(self.i + 2).copied()
    }
    fn bump(&mut self) -> Option<char> {
        let ch = self.c.get(self.i).copied()?;
        self.i += 1;
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }
}

fn push(out: &mut Vec<Token>, tok: Tok, line: usize, col: usize) {
    out.push(Token { tok, line, col });
}

fn keyword(s: &str) -> Option<Tok> {
    Some(match s {
        "fn" => Tok::Fn,
        "let" => Tok::Let,
        "if" => Tok::If,
        "else" => Tok::Else,
        "match" => Tok::Match,
        "return" => Tok::Return,
        "for" => Tok::For,
        "in" => Tok::In,
        "while" => Tok::While,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "type" => Tok::Type,
        "true" => Tok::True,
        "false" => Tok::False,
        "and" => Tok::And,
        "or" => Tok::Or,
        "not" => Tok::Not,
        _ => return None,
    })
}

pub fn lex(src: &str) -> Result<Vec<Token>, LexError> {
    let mut lx = Lx { c: src.chars().collect(), i: 0, line: 1, col: 1 };
    let mut out: Vec<Token> = Vec::new();
    let mut indents: Vec<usize> = vec![0];
    let mut depth: i32 = 0;
    let mut line_start = true;

    loop {
        if line_start && depth == 0 {
            let mut w = 0usize;
            while lx.peek() == Some(' ') {
                lx.bump();
                w += 1;
            }
            match lx.peek() {
                None => break,
                Some('\n') | Some('\r') => {
                    lx.bump();
                    continue;
                }
                Some('#') => {
                    while let Some(ch) = lx.peek() {
                        if ch == '\n' {
                            break;
                        }
                        lx.bump();
                    }
                    continue;
                }
                Some('\t') => {
                    return Err(LexError {
                        msg: "tabs are not allowed for indentation; use spaces".into(),
                        line: lx.line,
                        col: lx.col,
                    });
                }
                _ => {}
            }
            if lx.peek() == Some('|')
                && lx.peek2() == Some('>')
                && matches!(out.last().map(|t| &t.tok), Some(Tok::Newline))
            {
                out.pop();
                line_start = false;
                continue;
            }
            if w > *indents.last().unwrap() {
                indents.push(w);
                push(&mut out, Tok::Indent, lx.line, 1);
            } else {
                while w < *indents.last().unwrap() {
                    indents.pop();
                    push(&mut out, Tok::Dedent, lx.line, 1);
                }
                if w != *indents.last().unwrap() {
                    return Err(LexError {
                        msg: "inconsistent indentation".into(),
                        line: lx.line,
                        col: 1,
                    });
                }
            }
            line_start = false;
        }

        let (line, col) = (lx.line, lx.col);
        let c = match lx.peek() {
            Some(c) => c,
            None => break,
        };

        match c {
            ' ' | '\r' => {
                lx.bump();
            }
            '#' => {
                while let Some(ch) = lx.peek() {
                    if ch == '\n' {
                        break;
                    }
                    lx.bump();
                }
            }
            '\n' => {
                lx.bump();
                if depth == 0 {
                    push(&mut out, Tok::Newline, line, col);
                    line_start = true;
                }
            }
            '0'..='9' => {
                let mut s = String::new();
                while let Some(d) = lx.peek() {
                    if d.is_ascii_digit() || d == '_' {
                        if d != '_' {
                            s.push(d);
                        }
                        lx.bump();
                    } else {
                        break;
                    }
                }
                let mut is_float = false;
                if lx.peek() == Some('.') && lx.peek2().map_or(false, |d| d.is_ascii_digit()) {
                    is_float = true;
                    s.push('.');
                    lx.bump();
                    while let Some(d) = lx.peek() {
                        if d.is_ascii_digit() {
                            s.push(d);
                            lx.bump();
                        } else {
                            break;
                        }
                    }
                }
                if matches!(lx.peek(), Some('e') | Some('E')) {
                    let (c2, c3) = (lx.peek2(), lx.peek3());
                    let digit = |c: Option<char>| c.map_or(false, |d| d.is_ascii_digit());
                    if digit(c2) || (matches!(c2, Some('+') | Some('-')) && digit(c3)) {
                        is_float = true;
                        s.push('e');
                        lx.bump();
                        if let Some(sign) = lx.peek() {
                            if sign == '+' || sign == '-' {
                                s.push(sign);
                                lx.bump();
                            }
                        }
                        while let Some(d) = lx.peek() {
                            if d.is_ascii_digit() {
                                s.push(d);
                                lx.bump();
                            } else {
                                break;
                            }
                        }
                    }
                }
                if is_float {
                    let v = s.parse::<f64>().map_err(|_| LexError {
                        msg: "bad float literal".into(),
                        line,
                        col,
                    })?;
                    push(&mut out, Tok::Float(v), line, col);
                } else {
                    let v = s.parse::<i64>().map_err(|_| LexError {
                        msg: "integer literal out of range".into(),
                        line,
                        col,
                    })?;
                    push(&mut out, Tok::Int(v), line, col);
                }
            }
            c if (c.is_alphabetic() || c == '_') && c != '\u{00B2}' && c != '\u{00B3}' => {
                let mut s = String::new();
                while let Some(d) = lx.peek() {
                    if (d.is_alphanumeric() || d == '_') && d != '\u{00B2}' && d != '\u{00B3}' {
                        s.push(d);
                        lx.bump();
                    } else {
                        break;
                    }
                }
                let s = match s.as_str() {
                    "\u{03C0}" => "PI".to_string(),
                    "\u{03C4}" => "TAU".to_string(),
                    _ => s,
                };
                let tok = keyword(&s).unwrap_or(Tok::Ident(s));
                push(&mut out, tok, line, col);
            }
            '"' => {
                lx.bump();
                let mut s = String::new();
                let mut parts: Vec<StrPart> = Vec::new();
                loop {
                    match lx.bump() {
                        None | Some('\n') => {
                            return Err(LexError {
                                msg: "unterminated string".into(),
                                line,
                                col,
                            });
                        }
                        Some('"') => break,
                        Some('{') => {
                            if !s.is_empty() {
                                parts.push(StrPart::Lit(std::mem::take(&mut s)));
                            }
                            let (iline, icol) = (lx.line, lx.col);
                            let mut inner = String::new();
                            let mut d = 1;
                            loop {
                                match lx.bump() {
                                    None | Some('\n') => {
                                        return Err(LexError {
                                            msg: "unterminated '{' in string".into(),
                                            line,
                                            col,
                                        });
                                    }
                                    Some('{') => {
                                        d += 1;
                                        inner.push('{');
                                    }
                                    Some('}') => {
                                        d -= 1;
                                        if d == 0 {
                                            break;
                                        }
                                        inner.push('}');
                                    }
                                    Some(ch) => inner.push(ch),
                                }
                            }
                            if inner.trim().is_empty() {
                                return Err(LexError {
                                    msg: "empty '{}' in string; write \\{ and \\} for literal braces".into(),
                                    line: iline,
                                    col: icol,
                                });
                            }
                            parts.push(StrPart::Code { src: inner, line: iline, col: icol });
                        }
                        Some('}') => {
                            return Err(LexError {
                                msg: "unmatched '}' in string; write \\} for a literal brace".into(),
                                line: lx.line,
                                col: lx.col - 1,
                            });
                        }
                        Some('\\') => match lx.bump() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('"') => s.push('"'),
                            Some('\\') => s.push('\\'),
                            Some('{') => s.push('{'),
                            Some('}') => s.push('}'),
                            _ => {
                                return Err(LexError {
                                    msg: "bad escape sequence".into(),
                                    line: lx.line,
                                    col: lx.col,
                                });
                            }
                        },
                        Some(ch) => s.push(ch),
                    }
                }
                if parts.is_empty() {
                    push(&mut out, Tok::Str(s), line, col);
                } else {
                    if !s.is_empty() {
                        parts.push(StrPart::Lit(s));
                    }
                    push(&mut out, Tok::FStr(parts), line, col);
                }
            }
            '+' => { lx.bump(); push(&mut out, Tok::Plus, line, col); }
            '*' => { lx.bump(); push(&mut out, Tok::Star, line, col); }
            '/' => { lx.bump(); push(&mut out, Tok::Slash, line, col); }
            '%' => { lx.bump(); push(&mut out, Tok::Percent, line, col); }
            ',' => { lx.bump(); push(&mut out, Tok::Comma, line, col); }
            ':' => { lx.bump(); push(&mut out, Tok::Colon, line, col); }
            '.' => {
                lx.bump();
                if lx.peek() == Some('.') {
                    lx.bump();
                    if lx.peek() == Some('=') {
                        lx.bump();
                        push(&mut out, Tok::DotDotEq, line, col);
                    } else {
                        push(&mut out, Tok::DotDot, line, col);
                    }
                } else {
                    push(&mut out, Tok::Dot, line, col);
                }
            }
            '{' => { lx.bump(); depth += 1; push(&mut out, Tok::LBrace, line, col); }
            '}' => { lx.bump(); depth -= 1; push(&mut out, Tok::RBrace, line, col); }
            '?' => { lx.bump(); push(&mut out, Tok::Question, line, col); }
            '\u{00D7}' => { lx.bump(); push(&mut out, Tok::Star, line, col); }
            '\u{00F7}' => { lx.bump(); push(&mut out, Tok::Slash, line, col); }
            '\u{2212}' => { lx.bump(); push(&mut out, Tok::Minus, line, col); }
            '\u{2264}' => { lx.bump(); push(&mut out, Tok::Le, line, col); }
            '\u{2265}' => { lx.bump(); push(&mut out, Tok::Ge, line, col); }
            '\u{2260}' => { lx.bump(); push(&mut out, Tok::NotEq, line, col); }
            '\u{2227}' => { lx.bump(); push(&mut out, Tok::And, line, col); }
            '\u{2228}' => { lx.bump(); push(&mut out, Tok::Or, line, col); }
            '\u{00AC}' => { lx.bump(); push(&mut out, Tok::Not, line, col); }
            '\u{2192}' => { lx.bump(); push(&mut out, Tok::Arrow, line, col); }
            '\u{21D2}' => { lx.bump(); push(&mut out, Tok::FatArrow, line, col); }
            '\u{221A}' => { lx.bump(); push(&mut out, Tok::Sqrt, line, col); }
            '\u{00B2}' => { lx.bump(); push(&mut out, Tok::Sup(2), line, col); }
            '\u{00B3}' => { lx.bump(); push(&mut out, Tok::Sup(3), line, col); }
            '\u{221E}' => { lx.bump(); push(&mut out, Tok::Ident("INF".to_string()), line, col); }
            '(' => { lx.bump(); depth += 1; push(&mut out, Tok::LParen, line, col); }
            ')' => { lx.bump(); depth -= 1; push(&mut out, Tok::RParen, line, col); }
            '[' => { lx.bump(); depth += 1; push(&mut out, Tok::LBracket, line, col); }
            ']' => { lx.bump(); depth -= 1; push(&mut out, Tok::RBracket, line, col); }
            '-' => {
                lx.bump();
                if lx.peek() == Some('>') {
                    lx.bump();
                    push(&mut out, Tok::Arrow, line, col);
                } else {
                    push(&mut out, Tok::Minus, line, col);
                }
            }
            '=' => {
                lx.bump();
                match lx.peek() {
                    Some('=') => { lx.bump(); push(&mut out, Tok::EqEq, line, col); }
                    Some('>') => { lx.bump(); push(&mut out, Tok::FatArrow, line, col); }
                    _ => push(&mut out, Tok::Eq, line, col),
                }
            }
            '!' => {
                lx.bump();
                if lx.peek() == Some('=') {
                    lx.bump();
                    push(&mut out, Tok::NotEq, line, col);
                } else {
                    return Err(LexError { msg: "unexpected '!'".into(), line, col });
                }
            }
            '<' => {
                lx.bump();
                if lx.peek() == Some('=') {
                    lx.bump();
                    push(&mut out, Tok::Le, line, col);
                } else {
                    push(&mut out, Tok::Lt, line, col);
                }
            }
            '>' => {
                lx.bump();
                if lx.peek() == Some('=') {
                    lx.bump();
                    push(&mut out, Tok::Ge, line, col);
                } else {
                    push(&mut out, Tok::Gt, line, col);
                }
            }
            '|' => {
                lx.bump();
                if lx.peek() == Some('>') {
                    lx.bump();
                    push(&mut out, Tok::Pipe, line, col);
                } else {
                    push(&mut out, Tok::Bar, line, col);
                }
            }
            other => {
                return Err(LexError {
                    msg: format!("unexpected character '{}'", other),
                    line,
                    col,
                });
            }
        }
    }

    if !matches!(out.last().map(|t| &t.tok), Some(Tok::Newline) | None) {
        push(&mut out, Tok::Newline, lx.line, lx.col);
    }
    while indents.len() > 1 {
        indents.pop();
        push(&mut out, Tok::Dedent, lx.line, lx.col);
    }
    push(&mut out, Tok::Eof, lx.line, lx.col);
    Ok(out)
}
