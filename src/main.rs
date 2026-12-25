mod ast;
mod explain;
mod fix;
mod interp;
mod lexer;
mod lift;
mod modules;
mod native;
mod stdlib;
mod sys;
mod json;
mod arena;
mod lab;
mod units;
mod effects;
mod fmt;
mod lsp;
mod tools;
mod parser;
mod types;
mod vm;

use std::env;
use std::fs;
use std::process;

const VERSION: &str = "0.0.19";
const BUNDLE_MAGIC: &[u8; 8] = b"BNBUNDL1";

fn usage() {
    eprintln!("Banang {} (bn)", VERSION);
    eprintln!();
    eprintln!("usage:");
    eprintln!("  bn run <file.bn>               check, then run on the bytecode VM");
    eprintln!("  bn run --no-check <file.bn>    run without the type check");
    eprintln!("  bn run --no-native <file.bn>   run on the VM only, without the native tier");
    eprintln!("  bn run --interp <file.bn>      run on the tree-walking interpreter instead");
    eprintln!("  bn build <file.bn> [-o OUT]    write a single-file executable");
    eprintln!("  bn doctor                      self-test this machine (native code, engines, build)");
    eprintln!("  bn emit ir <file.bn>           print the bytecode");
    eprintln!("  bn emit clif <file.bn>         print the Cranelift IR of natively compilable functions");
    eprintln!("  bn emit asm <file.bn>          print the machine code of natively compilable functions");
    eprintln!("  bn bench <file.bn> [--runs N]  time the interpreter, the VM and the native tier");
    eprintln!("  bn check <file.bn>             type-check without running");
    eprintln!("  bn check --types <file.bn>     also print inferred types");
    eprintln!("  bn check --json <file.bn>      machine-readable diagnostics");
    eprintln!("  bn fix <file.bn>               show fixes for errors (dry run)");
    eprintln!("  bn fix --write <file.bn>       apply the safe fixes in place");
    eprintln!("  bn fix --all --write <file.bn> also apply suggestions (typos, `todo` arms)");
    eprintln!("  bn explain [CODE]              explain an error code, or list all codes");
    eprintln!("  bn lex <file.bn>               print the token stream");
    eprintln!("  bn parse <file.bn>             parse and print the syntax tree");
    eprintln!("  bn version                     print the version");
    eprintln!();
    eprintln!("  bn fmt [--check] [paths]       format source files");
    eprintln!("  bn test [path] [--filter S]    run test_* functions");
    eprintln!("  bn doc <paths> [-o OUT.md]     generate Markdown documentation");
    eprintln!("  bn repl                        interactive session ");
    eprintln!("  bn debug <file.bn>             step through a program");
    eprintln!("  bn notebook <file.md> [-o OUT]   run the bn cells of a Markdown file");
    eprintln!("  bn lab [--port N] [--sandbox]  interactive notebook in the browser");
    eprintln!("  bn graph <file.bn>             call graph, types, effects and contracts as JSON");
    eprintln!("  bn lsp                         language server on stdin/stdout");
    eprintln!("  bn new | add | remove | install   manage packages");
    eprintln!("  bn run --sandbox <file.bn>     block file, process, network and env access");
}

fn read(path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot read {}: {}", path, e);
            process::exit(2);
        }
    }
}

fn show_diag(path: &str, src: &str, code: &str, line: usize, col: usize, msg: &str, help: Option<&str>) {
    let (file_id, real_line) = modules::split_line(line);
    if file_id == 1 {
        let kind = if code.starts_with('W') { "warning" } else { "error" };
        eprintln!("{}[{}]: {}", kind, code, msg);
        eprintln!("  --> <standard prelude>:{}:{}", real_line, col);
        eprintln!("  = note: this happened inside a function from Banang's built-in prelude, called from your program");
        return;
    }
    if file_id >= 2 {
        if let Some((mpath, msrc)) = modules::file_info(file_id) {
            return show_diag(&mpath, &msrc, code, real_line, col, msg, help);
        }
    }
    let kind = if code.starts_with('W') { "warning" } else { "error" };
    eprintln!("{}[{}]: {}", kind, code, msg);
    eprintln!("  --> {}:{}:{}", path, line, col);
    if let Some(text) = src.lines().nth(line.saturating_sub(1)) {
        let num = line.to_string();
        eprintln!("{} |", " ".repeat(num.len()));
        eprintln!("{} | {}", num, text);
        eprintln!("{} | {}^", " ".repeat(num.len()), " ".repeat(col.saturating_sub(1)));
        if let Some(h) = help {
            eprintln!("{} = help: {}", " ".repeat(num.len()), h);
        }
    } else if let Some(h) = help {
        eprintln!("  = help: {}", h);
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_diag(file: &str, code: &str, line: usize, col: usize, msg: &str, help: Option<&str>) -> String {
    json_diag_full(file, code, line, col, msg, help, "error", "[]")
}

fn json_diag_full(
    file: &str,
    code: &str,
    line: usize,
    col: usize,
    msg: &str,
    help: Option<&str>,
    severity: &str,
    fixes: &str,
) -> String {
    let (fid, real) = modules::split_line(line);
    let line = real;
    let mod_path: String;
    let file = if fid >= 2 {
        mod_path = modules::file_info(fid).map(|x| x.0).unwrap_or_else(|| file.to_string());
        mod_path.as_str()
    } else if fid == 1 {
        "<standard prelude>"
    } else {
        file
    };
    let h = match help {
        Some(h) => json_str(h),
        None => "null".to_string(),
    };
    format!(
        "{{\"code\":{},\"severity\":{},\"message\":{},\"file\":{},\"line\":{},\"col\":{},\"help\":{},\"fixes\":{}}}",
        json_str(code),
        json_str(severity),
        json_str(msg),
        json_str(file),
        line,
        col,
        h,
        fixes
    )
}

fn json_fixes(src: &str, d: &types::Diag) -> String {
    let items: Vec<String> = d
        .fixes
        .iter()
        .map(|f| {
            let edits: Vec<String> = fix::edits_for(src, f)
                .iter()
                .map(|e| {
                    format!(
                        "{{\"line\":{},\"col\":{},\"end_line\":{},\"end_col\":{},\"text\":{}}}",
                        e.line,
                        e.col,
                        e.end_line,
                        e.end_col,
                        json_str(&e.text)
                    )
                })
                .collect();
            format!(
                "{{\"description\":{},\"machine_applicable\":{},\"edits\":[{}]}}",
                json_str(&f.description),
                f.machine_applicable,
                edits.join(",")
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn is_error(d: &types::Diag) -> bool {
    d.severity == types::Severity::Error
}

fn parse_source(path: &str, src: &str, json: bool) -> ast::Program {
    parse_with(path, src, json, &modules::DiskFs)
}

fn parse_with(path: &str, src: &str, json: bool, fs: &dyn modules::Fs) -> ast::Program {
    match load(path, src, fs) {
        Ok(p) => p,
        Err((code, line, col, msg)) => fail_syntax(path, src, code, line, col, &msg, json),
    }
}

fn load(path: &str, src: &str, fs: &dyn modules::Fs) -> Result<ast::Program, (&'static str, usize, usize, String)> {
    let tokens = lexer::lex(src).map_err(|e| ("E0001", e.line, e.col, e.msg))?;
    let prog = parser::parse_unlifted(tokens).map_err(|e| ("E0002", e.line, e.col, e.msg))?;
    let res = if prog.imports.is_empty() {
        lift::lift(prog)
    } else {
        let mut rec = Vec::new();
        let r = modules::resolve_and_lift(path, prog, fs, &mut rec);
        modules::record_all(rec);
        r
    };
    res.map_err(|e| ("E0002", e.line, e.col, e.msg))
}

fn fail_syntax(path: &str, src: &str, code: &str, line: usize, col: usize, msg: &str, json: bool) -> ! {
    if json {
        println!("{{\"ok\":false,\"errors\":[{}]}}", json_diag(path, code, line, col, msg, None));
    } else {
        show_diag(path, src, code, line, col, msg, None);
    }
    process::exit(1);
}

fn run_check(path: &str, src: &str, program: &ast::Program, json: bool, types_flag: bool) -> bool {
    let report = types::check(program);
    let errors = report.diags.iter().filter(|d| is_error(d)).count();
    let warnings = report.diags.len() - errors;
    let ok = errors == 0;
    if json {
        let items: Vec<String> = report
            .diags
            .iter()
            .map(|d| {
                let sev = if is_error(d) { "error" } else { "warning" };
                json_diag_full(path, d.code, d.line, d.col, &d.msg, d.help.as_deref(), sev, &json_fixes(src, d))
            })
            .collect();
        println!("{{\"ok\":{},\"errors\":[{}]}}", ok, items.join(","));
        return ok;
    }
    for d in &report.diags {
        show_diag(path, src, d.code, d.line, d.col, &d.msg, d.help.as_deref());
    }
    if types_flag {
        for (n, s) in &report.sigs {
            println!("fn {}: {}", n, s);
        }
        for (n, t) in &report.globals {
            println!("{}: {}", n, t);
        }
    }
    if ok && !types_flag && warnings == 0 {
        println!("ok: no errors found in {}", path);
    }
    if errors > 0 || warnings > 0 {
        let mut parts = Vec::new();
        if errors > 0 {
            parts.push(format!("{} error{}", errors, if errors == 1 { "" } else { "s" }));
        }
        if warnings > 0 {
            parts.push(format!("{} warning{}", warnings, if warnings == 1 { "" } else { "s" }));
        }
        eprintln!("{} found", parts.join(" and "));
    }
    ok
}

fn parse_str(src: &str) -> Result<ast::Program, (&'static str, usize, usize, String)> {
    let tokens = lexer::lex(src).map_err(|e| ("E0001", e.line, e.col, e.msg))?;
    parser::parse(tokens).map_err(|e| ("E0002", e.line, e.col, e.msg))
}

fn fix_command(args: &[String]) {
    let mut all = false;
    let mut write = false;
    let mut to_stdout = false;
    let mut path: Option<String> = None;
    for a in args {
        match a.as_str() {
            "--all" => all = true,
            "--write" => write = true,
            "--stdout" => to_stdout = true,
            other => path = Some(other.to_string()),
        }
    }
    let path = match path {
        Some(p) => p,
        None => {
            eprintln!("usage: bn fix [--all] [--write | --stdout] <file.bn>");
            process::exit(2);
        }
    };
    let original = read(&path);
    let mut src = original.clone();
    let mut applied = 0;
    for _ in 0..10 {
        let program = match parse_str(&src) {
            Ok(p) => p,
            Err((code, line, col, msg)) => {
                show_diag(&path, &src, code, line, col, &msg, None);
                eprintln!("cannot fix: syntax errors have to be fixed by hand");
                process::exit(1);
            }
        };
        let report = types::check(&program);
        let mut edits = Vec::new();
        for d in &report.diags {
            if let Some(f) = d.fixes.iter().find(|f| f.machine_applicable || all) {
                edits.extend(fix::edits_for(&src, f));
            }
        }
        if edits.is_empty() {
            break;
        }
        let next = fix::apply(&src, &edits);
        if next == src {
            break;
        }
        applied += edits.len();
        src = next;
    }
    let remaining = match parse_str(&src) {
        Ok(p) => {
            let r = types::check(&p);
            (r.diags.iter().filter(|d| is_error(d)).count(), r.diags.len() - r.diags.iter().filter(|d| is_error(d)).count())
        }
        Err(_) => (1, 0),
    };
    if to_stdout {
        print!("{}", src);
    } else if write {
        if src != original {
            if let Err(e) = fs::write(&path, &src) {
                eprintln!("cannot write {}: {}", path, e);
                process::exit(2);
            }
        }
    } else if src != original {
        print!("{}", fix::diff(&original, &src));
    }
    let verb = if write { "applied" } else { "would apply" };
    eprintln!(
        "{} {} fix{}; {} error{} and {} warning{} remain{}",
        verb,
        applied,
        if applied == 1 { "" } else { "es" },
        remaining.0,
        if remaining.0 == 1 { "" } else { "s" },
        remaining.1,
        if remaining.1 == 1 { "" } else { "s" },
        if !write && !to_stdout && applied > 0 { " (run with --write to apply)" } else { "" }
    );
    if !all && remaining.0 > 0 {
        eprintln!("note: `--all` also applies suggestions such as typo corrections and `todo` placeholder arms");
    }
    if remaining.0 > 0 {
        process::exit(1);
    }
}

fn build_bundle(path: &str, src: &str, out: &str) {
    let exe = match env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("cannot find the bn executable: {}", e);
            process::exit(1);
        }
    };
    let mut bytes = match fs::read(&exe) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("cannot read {}: {}", exe.display(), e);
            process::exit(1);
        }
    };
    if let Some((end, _)) = find_bundle(&bytes) {
        bytes.truncate(end);
    }
    let mut payload: Vec<u8> = b"BN2\n".to_vec();
    let mut files: Vec<(String, String)> = vec![(path.to_string(), src.to_string())];
    files.extend(modules::recorded());
    for (p, s) in &files {
        payload.extend_from_slice(format!("{}\n{}\n", p, s.len()).as_bytes());
        payload.extend_from_slice(s.as_bytes());
    }
    let start = bytes.len();
    bytes.extend_from_slice(&payload);
    bytes.extend_from_slice(&(start as u64).to_le_bytes());
    bytes.extend_from_slice(BUNDLE_MAGIC);
    if let Err(e) = fs::write(out, &bytes) {
        eprintln!("cannot write {}: {}", out, e);
        process::exit(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(out, fs::Permissions::from_mode(0o755));
    }
    println!("wrote {} ({:.1} MB)", out, bytes.len() as f64 / 1_048_576.0);
}

fn find_bundle(bytes: &[u8]) -> Option<(usize, &[u8])> {
    if bytes.len() < 16 || &bytes[bytes.len() - 8..] != BUNDLE_MAGIC {
        return None;
    }
    let mut n = [0u8; 8];
    n.copy_from_slice(&bytes[bytes.len() - 16..bytes.len() - 8]);
    let start = u64::from_le_bytes(n) as usize;
    if start > bytes.len() - 16 {
        return None;
    }
    Some((start, &bytes[start..bytes.len() - 16]))
}

fn read_bundle_payload() -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let exe = env::current_exe().ok()?;
    let mut f = fs::File::open(exe).ok()?;
    let len = f.metadata().ok()?.len();
    if len < 16 {
        return None;
    }
    f.seek(SeekFrom::Start(len - 16)).ok()?;
    let mut tail = [0u8; 16];
    f.read_exact(&mut tail).ok()?;
    if &tail[8..] != BUNDLE_MAGIC {
        return None;
    }
    let mut n = [0u8; 8];
    n.copy_from_slice(&tail[..8]);
    let start = u64::from_le_bytes(n);
    if start > len - 16 {
        return None;
    }
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut payload = vec![0u8; (len - 16 - start) as usize];
    f.read_exact(&mut payload).ok()?;
    Some(payload)
}

fn run_embedded_if_bundled() {
    let payload = match read_bundle_payload() {
        Some(p) => p,
        None => return,
    };
    let mut map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let (path, src) = if payload.starts_with(b"BN2\n") {
        let mut i = 4usize;
        let mut first: Option<(String, String)> = None;
        while i < payload.len() {
            let nl = match payload[i..].iter().position(|b| *b == b'\n') {
                Some(n) => i + n,
                None => return,
            };
            let p = String::from_utf8_lossy(&payload[i..nl]).to_string();
            let nl2 = match payload[nl + 1..].iter().position(|b| *b == b'\n') {
                Some(n) => nl + 1 + n,
                None => return,
            };
            let len: usize = match String::from_utf8_lossy(&payload[nl + 1..nl2]).parse() {
                Ok(l) => l,
                Err(_) => return,
            };
            let s = String::from_utf8_lossy(&payload[nl2 + 1..nl2 + 1 + len]).to_string();
            i = nl2 + 1 + len;
            if first.is_none() {
                first = Some((p.clone(), s.clone()));
            }
            map.insert(p, s);
        }
        match first {
            Some(f) => f,
            None => return,
        }
    } else {
        let text = String::from_utf8_lossy(&payload).to_string();
        match text.split_once('\n') {
            Some((p, s)) => (p.to_string(), s.to_string()),
            None => return,
        }
    };
    if let Ok(mut a) = sys::SCRIPT_ARGS.lock() {
        *a = env::args().skip(1).collect();
    }
    let program = parse_with(&path, &src, false, &modules::MapFs(map));
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || vm::run_program(&program, false).0.err())
        .expect("could not start the program thread");
    match handle.join() {
        Ok(None) => process::exit(0),
        Ok(Some(e)) => {
            show_diag(&path, &src, "R0001", e.line, e.col, &format!("runtime error: {}", e.msg), None);
            process::exit(1);
        }
        Err(_) => {
            eprintln!("error: the program crashed");
            process::exit(101);
        }
    }
}

fn emit_native(program: &ast::Program, asm: bool, opts: &[String]) {
    let mut only: Option<String> = None;
    let mut forced: Option<Vec<native::NTy>> = None;
    let mut it = opts.iter();
    while let Some(o) = it.next() {
        match o.as_str() {
            "--fn" => only = it.next().cloned(),
            "--args" => {
                let list = it.next().cloned().unwrap_or_default();
                let mut tys = Vec::new();
                for t in list.split(',').filter(|t| !t.is_empty()) {
                    match t.trim() {
                        "int" => tys.push(native::NTy::Int),
                        "float" => tys.push(native::NTy::Float),
                        "bool" => tys.push(native::NTy::Bool),
                        other => {
                            eprintln!("unknown type '{}' in --args; use int, float or bool", other);
                            process::exit(2);
                        }
                    }
                }
                forced = Some(tys);
            }
            other => {
                eprintln!("unknown option '{}' for emit; try --fn NAME and --args int,float", other);
                process::exit(2);
            }
        }
    }
    let program = program.clone();
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let mut nat = match vm::make_native(&program) {
                Some(n) => n,
                None => return String::from("native code is not available for this program (duplicate function names?)\n"),
            };
            nat.keep_dumps();
            let mut report = String::new();
            for item in &program.items {
                if let ast::Item::Fn(f) = item {
                    if let Some(name) = &only {
                        if *name != f.name {
                            continue;
                        }
                    }
                    let sets: Vec<Vec<native::NTy>> = match &forced {
                        Some(t) => vec![t.clone()],
                        None => {
                            let mut v = vec![vec![native::NTy::Int; f.params.len()]];
                            if !f.params.is_empty() {
                                v.push(vec![native::NTy::Float; f.params.len()]);
                            }
                            v
                        }
                    };
                    for tys in sets {
                        let label = format!("{}({})", f.name, tys.iter().map(|t| t.name()).collect::<Vec<_>>().join(", "));
                        if nat.entry(&f.name, &tys).is_none() {
                            report.push_str(&format!("; {}: not compiled natively (runs on the VM)\n", label));
                        }
                    }
                }
            }
            for d in &nat.dumps {
                report.push_str(&format!("; ==== {} ====\n", d.name));
                if asm {
                    match &d.asm {
                        Some(a) => report.push_str(a),
                        None => report.push_str("; no machine code listing available\n"),
                    }
                } else {
                    report.push_str(&d.clif);
                }
                report.push('\n');
            }
            report
        })
        .expect("could not start the emit thread");
    match handle.join() {
        Ok(text) => print!("{}", text),
        Err(_) => {
            eprintln!("error: the native compiler crashed");
            process::exit(101);
        }
    }
}

type Triple = (String, Option<String>);

fn three_way(src: &str) -> Result<(Triple, Triple, Triple, u64), String> {
    let src = src.to_string();
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || -> Result<(Triple, Triple, Triple, u64), String> {
            let toks = lexer::lex(&src).map_err(|e| format!("lex: {:?}", e))?;
            let prog = parser::parse(toks).map_err(|e| format!("parse: {:?}", e))?;
            let mut it = interp::Interp::new(true);
            let r = it.run(&prog);
            let a = (it.take_output_any(), r.err().map(|e| e.msg));
            let (r, out) = vm::run_program_with(&prog, true, false);
            let b = (out, r.err().map(|e| e.msg));
            let (r, out, calls) = vm::run_program_stats(&prog, true, true);
            let c = (out, r.err().map(|e| e.msg));
            Ok((a, b, c, calls))
        })
        .map_err(|e| format!("could not start a 256 MB stack thread: {}", e))?;
    match handle.join() {
        Ok(r) => r,
        Err(_) => Err("crashed (panic or fault) while running".to_string()),
    }
}

fn doctor() {
    println!("bn doctor (bn {})", VERSION);
    println!("platform: {} {}", env::consts::OS, env::consts::ARCH);
    let progs: Vec<(&str, &str, bool)> = vec![
        ("recursion (fib)", "fn fib(n)\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)\n\nprint(fib(20))\n", true),
        ("loops and state", "t = 0\ni = 0\nwhile i < 1000\n    if i % 3 == 0\n        t = t + i\n    i = i + 1\nfor k in range(5)\n    u = k * 2\nprint(t, i, k, u)\n", true),
        ("float math", "fn f(x)\n    sqrt(x) * 2.5 + floor(x / 3) - abs(-x) % 4\n\nprint(f(10.5), f(2), round(2.5), pow(2, 10), pow(2.0, 0.5))\n", true),
        ("arrays", "fn dot(a, b)\n    t = 0\n    for i in range(len(a))\n        t = t + a[i] * b[i]\n    t\n\nprint(dot([1, 2, 3], [4, 5, 6]), sum(range(1, 101)))\n", true),
        ("printing", "for i in range(3)\n    print(\"i =\", i, i * 1.5, i == 1)\nwrite(\"done\")\nprint()\n", true),
        ("integer overflow error", "fn f(x)\n    print(\"before\")\n    x * 4611686018427387904\n\nprint(f(3))\n", true),
        ("index error", "fn f(xs, i)\n    xs[i]\n\nprint(f([1, 2, 3], 7))\n", true),
        ("division errors", "fn f(a, b)\n    idiv(a, b)\n\nprint(f(-9223372036854775807 - 1, -1))\n", true),
        ("recursion depth 9999", "fn down(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1\n\nprint(down(9999))\n", true),
        ("recursion limit exceeded", "fn down(n)\n    if n == 0\n        return 0\n    down(n - 1) + 1\n\nprint(down(10000))\n", true),
        ("strings and trees (VM only)", "type Tree = Leaf | Node(Tree, int, Tree)\n\nfn size(t)\n    match t\n        Leaf => 0\n        Node(l, _, r) => size(l) + 1 + size(r)\n\nprint(size(Node(Node(Leaf, 1, Leaf), 2, Leaf)), \"ok\")\n", false),
    ];
    let mut failed = 0;
    let mut total = 0;
    for (name, src, native) in &progs {
        total += 1;
        match three_way(src) {
            Err(e) => {
                failed += 1;
                println!("  [FAIL] {}: {}", name, e);
            }
            Ok((a, b, c, calls)) => {
                if a != c || b != c {
                    failed += 1;
                    println!("  [FAIL] {}: engines disagree", name);
                    println!("         interpreter: {:?}", a);
                    println!("         vm:          {:?}", b);
                    println!("         native:      {:?}", c);
                } else if *native && calls == 0 {
                    failed += 1;
                    println!("  [FAIL] {}: engines agree, but native code was not used (the JIT did not engage on this machine)", name);
                } else {
                    println!("  [ok]   {}{}", name, if *native { " (native)" } else { "" });
                }
            }
        }
    }
    total += 1;
    let tmp = env::temp_dir().join(format!("bn_doctor_{}", std::process::id()));
    let _ = fs::create_dir_all(&tmp);
    let src_path = tmp.join("hello.bn");
    let exe_name = if cfg!(windows) { "hello_out.exe" } else { "hello_out" };
    let exe_path = tmp.join(exe_name);
    let ok = (|| -> Result<(), String> {
        fs::write(&src_path, "fn sq(x)\n    x * x\n\nprint(sq(12))\n").map_err(|e| format!("cannot write temp file: {}", e))?;
        let me = env::current_exe().map_err(|e| format!("current_exe: {}", e))?;
        let st = process::Command::new(&me)
            .arg("build")
            .arg(&src_path)
            .arg("-o")
            .arg(&exe_path)
            .output()
            .map_err(|e| format!("could not run bn build: {}", e))?;
        if !st.status.success() {
            return Err(format!("bn build failed: {}", String::from_utf8_lossy(&st.stderr)));
        }
        let out = process::Command::new(&exe_path).output().map_err(|e| format!("could not run the built executable: {}", e))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text != "144" {
            return Err(format!("built executable printed {:?}, expected \"144\"", text));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&tmp);
    match ok {
        Ok(()) => println!("  [ok]   bn build makes a working single-file executable"),
        Err(e) => {
            failed += 1;
            println!("  [FAIL] bn build: {}", e);
        }
    }
    println!();
    if failed == 0 {
        println!("{} checks, all passed", total);
    } else {
        println!("{} checks, {} FAILED. Please send this whole report.", total, failed);
        process::exit(1);
    }
}

fn main() {
    let run = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(cli);
    if run.map(|t| t.join().is_err()).unwrap_or(true) {
        process::exit(101);
    }
}

fn cli() {
    run_embedded_if_bundled();
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
        process::exit(2);
    }
    match args[1].as_str() {
        "version" | "--version" | "-V" => println!("bn {}", VERSION),
        "help" | "--help" | "-h" => usage(),
        "check" => {
            let mut json = false;
            let mut types = false;
            let mut path: Option<String> = None;
            for a in &args[2..] {
                match a.as_str() {
                    "--json" => json = true,
                    "--types" => types = true,
                    other => path = Some(other.to_string()),
                }
            }
            let path = match path {
                Some(p) => p,
                None => {
                    eprintln!("usage: bn check [--json] [--types] <file.bn>");
                    process::exit(2);
                }
            };
            let src = read(&path);
            let program = parse_source(&path, &src, json);
            if !run_check(&path, &src, &program, json, types) {
                process::exit(1);
            }
        }
        "fix" => fix_command(&args[2..]),
        "explain" => match args.get(2) {
            None => {
                print!("{}", explain::list());
                eprintln!("run `bn explain CODE` for details");
            }
            Some(code) => match explain::explain(code) {
                Some(t) => print!("{}", t),
                None => {
                    eprintln!("unknown code '{}'; run `bn explain` to list all codes", code);
                    process::exit(2);
                }
            },
        },
        "run" => {
            let mut no_check = false;
            let mut use_interp = false;
            let mut no_native = false;
            let mut path: Option<String> = None;
            let mut script_args: Vec<String> = Vec::new();
            for a in &args[2..] {
                match a.as_str() {
                    _ if path.is_some() => script_args.push(a.clone()),
                    "--no-check" => no_check = true,
                    "--interp" => use_interp = true,
                    "--no-native" => no_native = true,
                    "--sandbox" => sys::SANDBOX.store(true, std::sync::atomic::Ordering::Relaxed),
                    other => path = Some(other.to_string()),
                }
            }
            if let Ok(mut a) = sys::SCRIPT_ARGS.lock() {
                *a = script_args;
            }
            let path = match path {
                Some(p) => p,
                None => {
                    eprintln!("usage: bn run [--no-check] <file.bn>");
                    process::exit(2);
                }
            };
            let src = read(&path);
            let program = parse_source(&path, &src, false);
            if !no_check {
                let report = types::check(&program);
                for d in &report.diags {
                    show_diag(&path, &src, d.code, d.line, d.col, &d.msg, d.help.as_deref());
                }
                let n = report.diags.iter().filter(|d| is_error(d)).count();
                if n > 0 {
                    eprintln!("{} error{} found; not running (use --no-check to run anyway)", n, if n == 1 { "" } else { "s" });
                    process::exit(1);
                }
            }
            let handle = std::thread::Builder::new()
                .stack_size(256 * 1024 * 1024)
                .spawn(move || {
                    if use_interp {
                        let mut it = interp::Interp::new(false);
                        match it.run(&program) {
                            Ok(()) => None,
                            Err(e) => Some(e),
                        }
                    } else {
                        vm::run_program_with(&program, false, !no_native).0.err()
                    }
                })
                .expect("could not start the interpreter thread");
            match handle.join() {
                Ok(None) => {}
                Ok(Some(e)) => {
                    show_diag(&path, &src, "R0001", e.line, e.col, &format!("runtime error: {}", e.msg), None);
                    process::exit(1);
                }
                Err(_) => {
                    eprintln!("error: the interpreter crashed");
                    process::exit(101);
                }
            }
        }
        "emit" => {
            let (what, path) = match (args.get(2), args.get(3)) {
                (Some(w), Some(p)) => (w.clone(), p.clone()),
                _ => {
                    eprintln!("usage: bn emit ir <file.bn>");
                    process::exit(2);
                }
            };
            let src = read(&path);
            let program = parse_source(&path, &src, false);
            match what.as_str() {
                "ir" => match vm::compile(&program) {
                    Ok(p) => print!("{}", vm::disasm(&p)),
                    Err(e) => {
                        show_diag(&path, &src, "R0001", e.line, e.col, &e.msg, None);
                        process::exit(1);
                    }
                },
                "ast" => print!("{}", ast::dump_program(&program)),
                "clif" | "asm" => emit_native(&program, what == "asm", &args[4..]),
                other => {
                    eprintln!("unknown output '{}'; try `ir`, `ast`, `clif` or `asm`", other);
                    process::exit(2);
                }
            }
        }
        "doctor" => doctor(),
        "fmt" => tools::fmt_command(&args[2..]),
        "test" => tools::test_command(&args[2..]),
        "doc" => tools::doc_command(&args[2..]),
        "graph" => tools::graph_command(&args[2..]),
        "lab" => lab::serve(&args[2..]),
        "repl" => {
            let t = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(tools::repl);
            if t.map(|t| t.join().is_err()).unwrap_or(true) {
                eprintln!("error: the REPL crashed");
                process::exit(101);
            }
        }
        "debug" => tools::debug_command(&args[2..]),
        "notebook" => tools::notebook(&args[2..]),
        "lsp" => lsp::serve(),
        cmd @ ("new" | "add" | "remove" | "install") => tools::package_command(cmd, &args[2..]),
        "build" => {
            let mut path: Option<String> = None;
            let mut out: Option<String> = None;
            let mut it = args[2..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-o" => out = it.next().cloned(),
                    other => path = Some(other.to_string()),
                }
            }
            let path = match path {
                Some(p) => p,
                None => {
                    eprintln!("usage: bn build <file.bn> [-o OUT]");
                    process::exit(2);
                }
            };
            let src = read(&path);
            let program = parse_source(&path, &src, false);
            let report = types::check(&program);
            for d in &report.diags {
                show_diag(&path, &src, d.code, d.line, d.col, &d.msg, d.help.as_deref());
            }
            let n = report.diags.iter().filter(|d| is_error(d)).count();
            if n > 0 {
                eprintln!("{} error{} found; not building", n, if n == 1 { "" } else { "s" });
                process::exit(1);
            }
            let default_out = {
                let stem = std::path::Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("out").to_string();
                if cfg!(windows) { format!("{}.exe", stem) } else { stem }
            };
            let out = out.unwrap_or(default_out);
            build_bundle(&path, &src, &out);
        }
        "bench" => {
            let mut runs = 5usize;
            let mut path: Option<String> = None;
            let mut it = args[2..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--runs" => {
                        runs = it.next().and_then(|n| n.parse().ok()).unwrap_or(5).max(1);
                    }
                    other => path = Some(other.to_string()),
                }
            }
            let path = match path {
                Some(p) => p,
                None => {
                    eprintln!("usage: bn bench <file.bn> [--runs N]");
                    process::exit(2);
                }
            };
            let src = read(&path);
            let program = parse_source(&path, &src, false);
            let result = std::thread::Builder::new()
                .stack_size(256 * 1024 * 1024)
                .spawn(move || {
                    let mut interp_times = Vec::new();
                    let mut vm_times = Vec::new();
                    let mut nat_times = Vec::new();
                    let mut interp_out = (String::new(), None);
                    let mut vm_out = (String::new(), None);
                    let mut nat_out = (String::new(), None);
                    for _ in 0..runs {
                        let t = std::time::Instant::now();
                        let mut i = interp::Interp::new(true);
                        let r = i.run(&program);
                        interp_times.push(t.elapsed().as_secs_f64());
                        interp_out = (i.take_output_any(), r.err().map(|e| e.msg));
                        let t = std::time::Instant::now();
                        let (r, out) = vm::run_program_with(&program, true, false);
                        vm_times.push(t.elapsed().as_secs_f64());
                        vm_out = (out, r.err().map(|e| e.msg));
                        let t = std::time::Instant::now();
                        let (r, out) = vm::run_program_with(&program, true, true);
                        nat_times.push(t.elapsed().as_secs_f64());
                        nat_out = (out, r.err().map(|e| e.msg));
                    }
                    (interp_times, vm_times, nat_times, interp_out == vm_out && vm_out == nat_out)
                })
                .expect("could not start the benchmark thread");
            let (mut it_, mut vm_, mut nat_, same) = result.join().expect("benchmark crashed");
            it_.sort_by(|a, b| a.partial_cmp(b).unwrap());
            vm_.sort_by(|a, b| a.partial_cmp(b).unwrap());
            nat_.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let (ti, tv, tn) = (it_[0], vm_[0], nat_[0]);
            println!("{:<22}{:>12}", "engine", "best of N");
            println!("{:<22}{:>9.2} ms", "tree-walking", ti * 1000.0);
            println!("{:<22}{:>9.2} ms", "bytecode VM", tv * 1000.0);
            println!("{:<22}{:>9.2} ms", "VM + native (JIT)", tn * 1000.0);
            println!("speedup over VM: {:.1}x, over tree-walking: {:.1}x ({} run{} each)", tv / tn, ti / tn, runs, if runs == 1 { "" } else { "s" });
            if !same {
                eprintln!("warning: the two engines produced different output");
                process::exit(1);
            }
        }
        "lex" | "parse" => {
            if args.len() < 3 {
                eprintln!("usage: bn {} <file.bn>", args[1]);
                process::exit(2);
            }
            let path = &args[2];
            let src = read(path);
            let tokens = match lexer::lex(&src) {
                Ok(t) => t,
                Err(e) => fail_syntax(path, &src, "E0001", e.line, e.col, &e.msg, false),
            };
            if args[1] == "lex" {
                for t in tokens {
                    println!("{}:{}  {:?}", t.line, t.col, t.tok);
                }
            } else {
                match parser::parse(tokens) {
                    Ok(p) => print!("{}", ast::dump_program(&p)),
                    Err(e) => fail_syntax(path, &src, "E0002", e.line, e.col, &e.msg, false),
                }
            }
        }
        other => {
            eprintln!("unknown command '{}'", other);
            usage();
            process::exit(2);
        }
    }
}
