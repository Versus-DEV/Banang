use crate::interp::{Interp, Value};
use crate::{load, modules, types, vm};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn die(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {}", msg);
    process::exit(1);
}

pub fn bn_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        out.push(path.to_path_buf());
        return;
    }
    let mut entries: Vec<PathBuf> = match fs::read_dir(path) {
        Ok(r) => r.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(e) => die(format!("cannot read {}: {}", path.display(), e)),
    };
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !name.starts_with('.') && name != "target" && name != "bn_modules" && !p.is_symlink() {
                bn_files(&p, out);
            }
        } else if name.ends_with(".bn") {
            out.push(p);
        }
    }
}

pub fn fmt_command(args: &[String]) {
    let check = args.iter().any(|a| a == "--check");
    let mut files = Vec::new();
    let paths: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    if paths.is_empty() {
        bn_files(Path::new("."), &mut files);
    }
    for p in paths {
        bn_files(Path::new(p), &mut files);
    }
    let (mut changed, mut failed) = (0, 0);
    for f in files {
        let src = match fs::read_to_string(&f) {
            Ok(s) => s,
            Err(e) => die(format!("cannot read {}: {}", f.display(), e)),
        };
        match crate::fmt::format(&src) {
            Ok(out) if out != src => {
                changed += 1;
                println!("{} {}", if check { "needs formatting:" } else { "formatted:" }, f.display());
                if !check {
                    if let Err(e) = fs::write(&f, out) {
                        die(format!("cannot write {}: {}", f.display(), e));
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                failed += 1;
                eprintln!("{}: {}", f.display(), e);
            }
        }
    }
    if failed > 0 || (check && changed > 0) {
        process::exit(1);
    }
}

fn test_names(src: &str) -> Vec<String> {
    src.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("fn ")?;
            let (name, tail) = rest.split_once('(')?;
            (name.starts_with("test_") && tail.trim_start().starts_with(')')).then(|| name.to_string())
        })
        .collect()
}

fn run_one(path: &str, src: &str, name: &str) -> Result<(), String> {
    let full = format!("{}\n{}()\n", src, name);
    let program = load(path, &full, &modules::DiskFs).map_err(|(c, l, col, m)| format!("{} at {}:{}: {}", c, l, col, m))?;
    let errors: Vec<String> = types::check(&program)
        .diags
        .iter()
        .filter(|d| !d.code.starts_with('W'))
        .map(|d| format!("{} at {}:{}: {}", d.code, d.line, d.col, d.msg))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let (r, out) = vm::run_program(&program, true);
            r.map_err(|e| format!("line {}: {}\n{}", modules::split_line(e.line).1, e.msg, out))
        })
        .map_err(|e| e.to_string())?;
    handle.join().unwrap_or_else(|_| Err("the test crashed".into()))
}

pub fn test_command(args: &[String]) {
    let mut filter = String::new();
    let mut root = ".".to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--filter" => filter = it.next().cloned().unwrap_or_default(),
            p => root = p.to_string(),
        }
    }
    let mut files = Vec::new();
    bn_files(Path::new(&root), &mut files);
    let (mut pass, mut fail) = (0, 0);
    let start = std::time::Instant::now();
    for f in files {
        let src = match fs::read_to_string(&f) {
            Ok(s) => s,
            Err(e) => die(format!("cannot read {}: {}", f.display(), e)),
        };
        let path = f.to_string_lossy().into_owned();
        for name in test_names(&src).into_iter().filter(|n| n.contains(&filter)) {
            match run_one(&path, &src, &name) {
                Ok(()) => {
                    pass += 1;
                    println!("ok    {}::{}", path, name);
                }
                Err(m) => {
                    fail += 1;
                    println!("FAIL  {}::{}", path, name);
                    for l in m.lines() {
                        println!("      {}", l);
                    }
                }
            }
        }
    }
    println!("\n{} passed, {} failed in {:.2}s", pass, fail, start.elapsed().as_secs_f64());
    if fail > 0 {
        process::exit(1);
    }
}

pub fn doc_text(path: &str, src: &str) -> String {
    let sigs: HashMap<String, String> = load(path, src, &modules::DiskFs)
        .map(|p| types::check(&p).sigs.into_iter().collect())
        .unwrap_or_default();
    let title = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("module");
    let mut out = format!("# {}\n", title);
    let mut comments: Vec<&str> = Vec::new();
    for line in src.lines() {
        if let Some(c) = line.strip_prefix('#') {
            comments.push(c.strip_prefix(' ').unwrap_or(c));
            continue;
        }
        let mut words = line.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        let kind = words.next().unwrap_or("");
        let name = words.next().unwrap_or("");
        if matches!(kind, "fn" | "type" | "const" | "trait") && line.starts_with(&format!("{} ", kind)) && !name.starts_with('_') && !name.starts_with("test_") {
            out.push_str(&format!("\n## {} `{}`\n\n```\n{}\n```\n", kind, name, line.trim_end()));
            if let Some(s) = sigs.get(name).filter(|_| kind == "fn") {
                out.push_str(&format!("\nInferred type: `{}`\n", s));
            }
            if !comments.is_empty() {
                out.push_str(&format!("\n{}\n", comments.join("\n")));
            }
        }
        comments.clear();
    }
    out
}

pub fn doc_command(args: &[String]) {
    let mut out: Option<String> = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out = it.next().cloned(),
            p => paths.push(p.to_string()),
        }
    }
    if paths.is_empty() {
        die("usage: bn doc <file.bn|dir>... [-o OUT.md]");
    }
    let mut files = Vec::new();
    for p in paths {
        bn_files(Path::new(&p), &mut files);
    }
    let text: Vec<String> = files
        .iter()
        .map(|f| match fs::read_to_string(f) {
            Ok(s) => doc_text(&f.to_string_lossy(), &s),
            Err(e) => die(format!("cannot read {}: {}", f.display(), e)),
        })
        .collect();
    let text = text.join("\n");
    match out {
        Some(o) => fs::write(&o, text).unwrap_or_else(|e| die(format!("cannot write {}: {}", o, e))),
        None => print!("{}", text),
    }
}

fn opens_block(line: &str) -> bool {
    let t = line.trim_end();
    let first = t.split_whitespace().next().unwrap_or("");
    matches!(first, "fn" | "if" | "while" | "for" | "match" | "trait" | "impl") || t.ends_with('=') || t.ends_with('(') || t.ends_with('[')
}

pub fn repl() {
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut it = Interp::new(false);
    let mut history = String::new();
    println!("Banang {} REPL. :quit to leave, :reset to start over. End a block with an empty line.", crate::VERSION);
    loop {
        print!("bn> ");
        let _ = io::stdout().flush();
        let first = match lines.next() {
            Some(Ok(l)) => l,
            _ => return,
        };
        match first.trim() {
            "" => continue,
            ":quit" | ":q" => return,
            ":reset" => {
                it = Interp::new(false);
                history.clear();
                continue;
            }
            _ => {}
        }
        let mut entry = first.clone() + "\n";
        if opens_block(&first) {
            loop {
                print!("... ");
                let _ = io::stdout().flush();
                match lines.next() {
                    Some(Ok(l)) if !l.trim().is_empty() => entry.push_str(&(l + "\n")),
                    _ => break,
                }
            }
        }
        let candidate = format!("{}{}", history, entry);
        let program = match load("repl.bn", &candidate, &modules::DiskFs) {
            Ok(p) => p,
            Err((c, _, col, m)) => {
                println!("error[{}] col {}: {}", c, col, m);
                continue;
            }
        };
        let errors: Vec<_> = types::check(&program).diags.into_iter().filter(|d| !d.code.starts_with('W')).collect();
        if !errors.is_empty() {
            for d in errors {
                println!("error[{}]: {}", d.code, d.msg);
            }
            continue;
        }
        match it.run_more(&program) {
            Ok(v) => {
                history = candidate;
                if !matches!(v, Value::Unit) {
                    println!("{}", v.display());
                }
            }
            Err(e) => println!("runtime error: {}", e.msg),
        }
    }
}

pub fn graph_json(path: &str, src: &str) -> Result<String, String> {
    let program = load(path, src, &modules::DiskFs).map_err(|(c, l, col, m)| format!("{} at {}:{}: {}", c, l, col, m))?;
    let report = types::check(&program);
    let sigs: HashMap<&str, &str> = report.sigs.iter().map(|s| (s.0.as_str(), s.1.as_str())).collect();
    let q = |s: &str| {
        let mut o = String::new();
        crate::json::quote(s, &mut o);
        o
    };
    let array = |v: Vec<String>| format!("[{}]", v.join(","));
    let all = crate::effects::summarize(&program);
    let functions = all
        .iter()
        .filter(|f| modules::split_line(f.span.line).0 != 1)
        .map(|f| {
            let (file, line) = modules::split_line(f.span.line);
            let called_by = all.iter().filter(|g| g.calls.contains(&f.name)).map(|g| q(&g.name)).collect();
            let contracts = f.contracts.iter().map(|c| format!("{{\"kind\":{},\"line\":{}}}", q(&c.0), modules::split_line(c.1).1)).collect();
            format!(
                "{{\"name\":{},\"line\":{},\"main_file\":{},\"type\":{},\"calls\":{},\"called_by\":{},\"effects\":{},\"declared_uses\":{},\"contracts\":{}}}",
                q(&f.name),
                line,
                file == 0,
                sigs.get(f.name.as_str()).map_or("null".to_string(), |s| q(s)),
                array(f.calls.iter().map(|c| q(c)).collect()),
                array(called_by),
                array(f.effects.iter().map(|e| q(e)).collect()),
                f.declared.as_ref().map_or("null".to_string(), |d| array(d.iter().map(|e| q(e)).collect())),
                array(contracts)
            )
        })
        .collect();
    let diagnostics = report
        .diags
        .iter()
        .map(|d| format!("{{\"code\":{},\"line\":{},\"message\":{}}}", q(d.code), modules::split_line(d.line).1, q(&d.msg)))
        .collect();
    Ok(format!("{{\"file\":{},\"functions\":{},\"diagnostics\":{}}}", q(path), array(functions), array(diagnostics)))
}

pub fn graph_command(args: &[String]) {
    let path = args.first().cloned().unwrap_or_else(|| die("usage: bn graph <file.bn>"));
    let src = fs::read_to_string(&path).unwrap_or_else(|e| die(format!("cannot read {}: {}", path, e)));
    println!("{}", graph_json(&path, &src).unwrap_or_else(|e| die(e)));
}

pub fn notebook(args: &[String]) {
    let mut out_path: Option<String> = None;
    let mut input: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out_path = it.next().cloned(),
            p => input = Some(p.to_string()),
        }
    }
    let input = input.unwrap_or_else(|| die("usage: bn notebook <file.md> [-o OUT.md]"));
    let text = fs::read_to_string(&input).unwrap_or_else(|e| die(format!("cannot read {}: {}", input, e)));
    let mut interp = Interp::new(true);
    let mut history = String::new();
    let mut out = String::new();
    let mut lines = text.lines();
    let mut cell = 0;
    let mut failed = false;
    while let Some(line) = lines.next() {
        out.push_str(line);
        out.push('\n');
        if line.trim() != "```bn" {
            continue;
        }
        cell += 1;
        let mut code = String::new();
        for l in lines.by_ref() {
            out.push_str(l);
            out.push('\n');
            if l.trim() == "```" {
                break;
            }
            code.push_str(l);
            code.push('\n');
        }
        let candidate = format!("{}{}", history, code);
        let result = load(&input, &candidate, &modules::DiskFs)
            .map_err(|(c, _, _, m)| format!("error[{}]: {}", c, m))
            .and_then(|p| {
                let errors: Vec<String> = types::check(&p).diags.iter().filter(|d| !d.code.starts_with('W')).map(|d| format!("error[{}]: {}", d.code, d.msg)).collect();
                if !errors.is_empty() {
                    return Err(errors.join("\n"));
                }
                interp.run_more(&p).map(|_| ()).map_err(|e| format!("runtime error: {}", e.msg))
            });
        let mut shown = interp.take_output_any();
        match result {
            Ok(()) => history = candidate,
            Err(m) => {
                failed = true;
                eprintln!("cell {}: {}", cell, m);
                shown.push_str(&m);
                shown.push('\n');
            }
        }
        if !shown.is_empty() {
            out.push_str(&format!("\nOutput:\n\n```text\n{}```\n", shown));
        }
    }
    match out_path {
        Some(o) => fs::write(&o, out).unwrap_or_else(|e| die(format!("cannot write {}: {}", o, e))),
        None => print!("{}", out),
    }
    if failed {
        process::exit(1);
    }
}

pub fn debug_command(args: &[String]) {
    let path = args.first().cloned().unwrap_or_else(|| die("usage: bn debug <file.bn>"));
    let src = fs::read_to_string(&path).unwrap_or_else(|e| die(format!("cannot read {}: {}", path, e)));
    let program = load(&path, &src, &modules::DiskFs).unwrap_or_else(|(c, l, col, m)| die(format!("{} at {}:{}: {}", c, l, col, m)));
    let text: Vec<String> = src.lines().map(str::to_string).collect();
    println!("commands: s(tep) n(ext) o(ut) c(ontinue) b LINE, d LINE, p NAME, locals, bt, q");
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let mut breaks: std::collections::HashSet<usize> = Default::default();
            let mut until: Option<usize> = Some(usize::MAX);
            let mut last = String::new();
            let mut it = Interp::new(false);
            it.set_hook(Box::new(move |span, locals, globals, stack| {
                let (file, line) = modules::split_line(span.line);
                if file != 0 || !(breaks.contains(&line) || until.map_or(false, |d| stack.len() <= d)) {
                    return;
                }
                println!("{:>4} | {}", line, text.get(line.wrapping_sub(1)).map(String::as_str).unwrap_or(""));
                loop {
                    print!("(bn) ");
                    let _ = io::stdout().flush();
                    let mut input = String::new();
                    if io::stdin().read_line(&mut input).unwrap_or(0) == 0 {
                        process::exit(0);
                    }
                    if input.trim().is_empty() {
                        input = last.clone();
                    }
                    last = input.clone();
                    let mut w = input.split_whitespace();
                    let (cmd, arg) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
                    match cmd {
                        "s" | "step" => until = Some(usize::MAX),
                        "n" | "next" => until = Some(stack.len()),
                        "o" | "out" => until = Some(stack.len().saturating_sub(1)),
                        "c" | "continue" => until = None,
                        "q" | "quit" => process::exit(0),
                        "b" | "d" => {
                            match arg.parse::<usize>() {
                                Ok(n) if cmd == "b" => {
                                    breaks.insert(n);
                                }
                                Ok(n) => {
                                    breaks.remove(&n);
                                }
                                Err(_) => println!("give a line number"),
                            }
                            continue;
                        }
                        "p" => {
                            match locals.get(arg).or_else(|| globals.get(arg)) {
                                Some(v) => println!("{} = {}", arg, v.display()),
                                None => println!("no variable '{}'", arg),
                            }
                            continue;
                        }
                        "locals" => {
                            let mut names: Vec<_> = locals.keys().collect();
                            names.sort();
                            for n in names {
                                println!("{} = {}", n, locals[n].display());
                            }
                            continue;
                        }
                        "bt" => {
                            for f in stack.iter().rev() {
                                println!("  in {}", f);
                            }
                            println!("  in <top level>");
                            continue;
                        }
                        _ => {
                            println!("unknown command");
                            continue;
                        }
                    }
                    return;
                }
            }));
            it.run(&program).err()
        })
        .unwrap_or_else(|e| die(e));
    match handle.join() {
        Ok(None) => println!("program finished"),
        Ok(Some(e)) => die(format!("line {}: {}", e.line, e.msg)),
        Err(_) => die("the debugger crashed"),
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Dep {
    pub name: String,
    pub path: Option<String>,
    pub git: Option<String>,
    pub rev: Option<String>,
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && !n.starts_with(|c: char| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn parse_manifest(text: &str) -> Result<Vec<Dep>, String> {
    let mut deps = Vec::new();
    let mut inside = false;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[dependencies]";
            continue;
        }
        if !inside || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || format!("bn.toml line {}: expected name = {{ path = \"..\" }} or {{ git = \"..\", rev = \"..\" }}", i + 1);
        let (name, rest) = line.split_once('=').ok_or_else(bad)?;
        let name = name.trim().to_string();
        let inner = rest.trim().strip_prefix('{').and_then(|r| r.strip_suffix('}')).ok_or_else(bad)?;
        if !valid_name(&name) {
            return Err(format!("bn.toml line {}: bad package name '{}'", i + 1, name));
        }
        let mut d = Dep { name, path: None, git: None, rev: None };
        for part in inner.split(',') {
            let (k, v) = part.split_once('=').ok_or_else(bad)?;
            let v = v.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(bad)?.to_string();
            match k.trim() {
                "path" => d.path = Some(v),
                "git" => d.git = Some(v),
                "rev" => d.rev = Some(v),
                _ => return Err(bad()),
            }
        }
        if d.path.is_some() == d.git.is_some() {
            return Err(bad());
        }
        deps.push(d);
    }
    Ok(deps)
}

fn git(args: &[&str]) -> Result<String, String> {
    let o = Command::new("git").args(args).output().map_err(|e| format!("cannot run git: {}", e))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn copy_sources(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in fs::read_dir(from).map_err(|e| format!("cannot read {}: {}", from.display(), e))? {
        let p = e.map_err(|e| e.to_string())?.path();
        let name = match p.file_name() {
            Some(n) => n.to_owned(),
            None => continue,
        };
        let text = name.to_string_lossy();
        if p.is_symlink() || text.starts_with('.') || text == "bn_modules" || text == "target" {
            continue;
        }
        if p.is_dir() {
            copy_sources(&p, &to.join(&name))?;
        } else if text.ends_with(".bn") || text == "bn.toml" {
            fs::copy(&p, to.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn install() -> Result<(), String> {
    let text = fs::read_to_string("bn.toml").map_err(|_| "no bn.toml here; run `bn new NAME` first".to_string())?;
    let mut lock: HashMap<String, String> = fs::read_to_string("bn.lock")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())))
        .collect();
    let mut queue: Vec<(Dep, PathBuf)> = parse_manifest(&text)?.into_iter().map(|d| (d, PathBuf::from("."))).collect();
    let mut seen: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    let mut new_lock = Vec::new();
    let _ = fs::remove_dir_all("bn_modules");
    fs::create_dir_all("bn_modules").map_err(|e| e.to_string())?;
    let mut i = 0;
    while i < queue.len() {
        let (d, base) = queue[i].clone();
        i += 1;
        let local = d.path.as_ref().map(|p| base.join(p));
        let key = (local.as_ref().and_then(|p| p.canonicalize().ok()).map(|p| p.display().to_string()), d.git.clone());
        if let Some(old) = seen.get(&d.name) {
            if *old != key {
                return Err(format!("two different sources for package '{}'", d.name));
            }
            continue;
        }
        seen.insert(d.name.clone(), key);
        let dest = Path::new("bn_modules").join(&d.name);
        let source_dir;
        if let Some(p) = local {
            copy_sources(&p, &dest)?;
            source_dir = p;
            new_lock.push(format!("{} path", d.name));
        } else {
            let url = d.git.clone().unwrap_or_default();
            if url.starts_with('-') || url.starts_with("ext::") {
                return Err(format!("unsafe git URL for '{}'", d.name));
            }
            let tmp = std::env::temp_dir().join(format!("bn-{}-{}", d.name, process::id()));
            let _ = fs::remove_dir_all(&tmp);
            let tmp_s = tmp.display().to_string();
            git(&["clone", "--quiet", "--", &url, &tmp_s])?;
            let want = d.rev.clone().or_else(|| lock.remove(&d.name).and_then(|v| v.split_once(' ').filter(|x| x.0 == url).map(|x| x.1.to_string())));
            if let Some(r) = &want {
                if r.starts_with('-') {
                    return Err(format!("bad rev for '{}'", d.name));
                }
                git(&["-C", &tmp_s, "checkout", "--quiet", r])?;
            }
            let commit = git(&["-C", &tmp_s, "rev-parse", "HEAD"])?;
            copy_sources(&tmp, &dest)?;
            let _ = fs::remove_dir_all(&tmp);
            new_lock.push(format!("{} {} {}", d.name, url, commit));
            source_dir = dest.clone();
        }
        if !dest.join(format!("{}.bn", d.name)).is_file() {
            return Err(format!("package '{}' has no {}.bn", d.name, d.name));
        }
        if let Ok(t) = fs::read_to_string(source_dir.join("bn.toml")) {
            queue.extend(parse_manifest(&t)?.into_iter().map(|x| (x, source_dir.clone())));
        }
        println!("installed {}", d.name);
    }
    new_lock.sort();
    fs::write("bn.lock", new_lock.join("\n") + "\n").map_err(|e| e.to_string())
}

fn registry_lookup(name: &str) -> Result<String, String> {
    let at = std::env::var("BN_REGISTRY").map_err(|_| "no registry set; use --path DIR or --git URL, or set BN_REGISTRY to an index file or URL".to_string())?;
    let text = if at.starts_with("https://") {
        let o = Command::new("curl").args(["-sS", "-L", "--fail", "--max-time", "30", "--proto", "=https", "--", &at]).output().map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        String::from_utf8_lossy(&o.stdout).into_owned()
    } else {
        fs::read_to_string(&at).map_err(|e| format!("cannot read registry {}: {}", at, e))?
    };
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == name)
        .map(|(_, v)| v.trim().to_string())
        .ok_or_else(|| format!("'{}' is not in the registry", name))
}

pub fn package_command(cmd: &str, args: &[String]) {
    let result = (|| -> Result<(), String> {
        let io = |e: io::Error| e.to_string();
        match cmd {
            "new" => {
                let name = args.first().filter(|n| valid_name(n)).ok_or("usage: bn new NAME (letters, digits, _)")?;
                if Path::new(name).exists() {
                    return Err(format!("{} already exists", name));
                }
                fs::create_dir_all(name).map_err(io)?;
                let d = Path::new(name);
                fs::write(d.join("bn.toml"), format!("[package]\nname = \"{}\"\nversion = \"0.1.0\"\n\n[dependencies]\n", name)).map_err(io)?;
                fs::write(d.join(format!("{}.bn", name)), "fn greet(who)\n    \"hello {who}\"\n").map_err(io)?;
                fs::write(d.join("main.bn"), format!("import {}\n\nprint({}.greet(\"world\"))\n", name, name)).map_err(io)?;
                fs::write(d.join(format!("{}_test.bn", name)), format!("import {}\n\nfn test_greet()\n    assert_eq({}.greet(\"a\"), \"hello a\")\n", name, name)).map_err(io)?;
                println!("created {}", name);
                Ok(())
            }
            "add" | "remove" => {
                let name = args.first().filter(|n| valid_name(n)).ok_or("usage: bn add NAME [--path DIR | --git URL [--rev REV]] | bn remove NAME")?;
                let old = fs::read_to_string("bn.toml").map_err(|_| "no bn.toml here".to_string())?;
                let mut lines: Vec<String> = old.lines().filter(|l| l.split_once('=').map_or(true, |(k, v)| k.trim() != name || !v.trim().starts_with('{'))).map(str::to_string).collect();
                if cmd == "add" {
                    let flag = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
                    if args.iter().skip(1).any(|a| a.contains(['"', ',', '\n'])) {
                        return Err("paths and URLs cannot contain quotes or commas".into());
                    }
                    let spec = if let Some(p) = flag("--path") {
                        format!("path = \"{}\"", p.replace('\\', "/"))
                    } else {
                        let url = match flag("--git") {
                            Some(u) => u,
                            None => registry_lookup(name)?,
                        };
                        match flag("--rev") {
                            Some(r) => format!("git = \"{}\", rev = \"{}\"", url, r),
                            None => format!("git = \"{}\"", url),
                        }
                    };
                    let at = match lines.iter().position(|l| l.trim() == "[dependencies]") {
                        Some(i) => i + 1,
                        None => {
                            lines.push("[dependencies]".into());
                            lines.len()
                        }
                    };
                    lines.insert(at, format!("{} = {{ {} }}", name, spec));
                }
                fs::write("bn.toml", lines.join("\n") + "\n").map_err(io)?;
                if let Err(e) = install() {
                    fs::write("bn.toml", old).map_err(io)?;
                    return Err(e);
                }
                Ok(())
            }
            _ => install(),
        }
    })();
    if let Err(e) = result {
        die(e);
    }
}
