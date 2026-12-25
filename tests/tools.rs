use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn file(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bn-it-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, text).unwrap();
    p
}

fn bn(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_bn")).args(args).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

fn same_on_all_engines(name: &str, src: &str, want: &str) {
    let p = file(name, src);
    let p = p.to_str().unwrap();
    for flags in [&["run"][..], &["run", "--interp"], &["run", "--no-native"]] {
        let mut a = flags.to_vec();
        a.push(p);
        let (ok, out) = bn(&a);
        assert!(ok, "{:?}: {}", flags, out);
        assert_eq!(out, want, "{:?}", flags);
    }
}

#[test]
fn standard_library() {
    same_on_all_engines(
        "std.bn",
        "seed(7)\na = randint(1, 100)\nseed(7)\nassert_eq(a, randint(1, 100))\nprint(gamma(5), format_time(86400))\nprint(json_stringify(json_parse(\"[1,null,true]\")))\nprint(regex_replace(\"a1b2\", \"[0-9]\", \"-\"), solve([[2, 0], [0, 4]], [2, 8]))\n",
        "24.0 1970-01-02T00:00:00Z\n[1,null,true]\na-b- [1.0, 2.0]\n",
    );
}

#[test]
fn a_line_starting_with_a_bracket_after_a_block_is_not_a_call() {
    same_on_all_engines("paren.bn", "fn f(x)\n    if x > 0\n        x = x + 1\n    (x, 2)\n\n(a, b) = f(1)\nprint(a, b)\n", "2 2\n");
}

#[test]
fn bad_input_is_an_error_not_a_crash() {
    for (i, src) in ["print(json_parse(\"[\"))", "print(inverse([[1, 1], [1, 1]]))", "print(regex_match(\"a\", \"(\"))", "sleep(-1)", "print(zeros(-1))"].iter().enumerate() {
        let p = file(&format!("bad{}.bn", i), src);
        let (ok, out) = bn(&["run", p.to_str().unwrap()]);
        assert!(!ok && out.contains("R0001"), "{}: {}", src, out);
    }
}

#[test]
fn sandbox_blocks_the_outside_world() {
    let p = file("box.bn", "print(try_read_file(\"x\"))\n");
    let (ok, out) = bn(&["run", "--sandbox", p.to_str().unwrap()]);
    assert!(ok && out.contains("sandbox"), "{}", out);
}

#[test]
fn formatter_keeps_comments_and_is_stable() {
    let p = file("fmt.bn", "fn  f( a )\n  a+1   #  keep  this\n");
    assert!(bn(&["fmt", p.to_str().unwrap()]).0);
    assert_eq!(fs::read_to_string(&p).unwrap(), "fn f(a)\n    a + 1   #  keep  this\n");
    assert!(bn(&["fmt", "--check", p.to_str().unwrap()]).0);
}

#[test]
fn test_runner_reports_failures() {
    let p = file("t_test.bn", "fn test_ok()\n    assert_eq(1, 1)\n\nfn test_bad()\n    assert_eq(1, 2)\n");
    let (ok, out) = bn(&["test", p.to_str().unwrap()]);
    assert!(!ok && out.contains("1 passed, 1 failed"), "{}", out);
}

#[test]
fn contracts_are_checked_at_run_time() {
    let src = "fn half(x)\n    requires x % 2 == 0\n    ensures result * 2 == x\n    idiv(x, 2)\n\nprint(half(10))\n";
    same_on_all_engines("contract.bn", src, "5\n");
    for (i, bad) in ["print(half(3))\n", "fn g(x)\n    ensures result > x\n    x\n\nprint(g(1))\n"].iter().enumerate() {
        let p = file(&format!("contract_bad{}.bn", i), &format!("{}{}", src, bad));
        let (ok, out) = bn(&["run", p.to_str().unwrap()]);
        assert!(!ok && out.contains("failed"), "{}", out);
    }
}

#[test]
fn effects_are_enforced_through_calls() {
    let p = file("fx.bn", "fn a()\n    read_file(\"x\")\n\nfn f() uses {Io}\n    g = fn(y) a()\n    g(1)\n");
    let (ok, out) = bn(&["check", p.to_str().unwrap()]);
    assert!(!ok && out.contains("E0113") && out.contains("Fs"), "{}", out);
    let p = file("fx_ok.bn", "fn f(x) uses {Io}\n    print(x)\n    dbg(x)\n\nf(1)\n");
    assert!(bn(&["check", p.to_str().unwrap()]).0);
}

#[test]
fn trait_bounds_are_checked() {
    let head = "trait Show\n    fn show(self)\n\nimpl Show for int\n    fn show(self)\n        \"n\"\n\nfn f<T: Show>(x: T)\n    x.show()\n\n";
    let p = file("bound_ok.bn", &format!("{}print(f(1))\n", head));
    assert!(bn(&["check", p.to_str().unwrap()]).0);
    let p = file("bound_bad.bn", &format!("{}print(f(\"s\"))\n", head));
    let (ok, out) = bn(&["check", p.to_str().unwrap()]);
    assert!(!ok && out.contains("E0114"), "{}", out);
}

#[test]
fn tuple_elements_are_typed() {
    let p = file("tup.bn", "t = (1, \"a\")\nprint(t.1 + 1)\n");
    let (ok, out) = bn(&["check", p.to_str().unwrap()]);
    assert!(!ok && out.contains("E0106"), "{}", out);
}

#[test]
fn deeply_nested_input_is_an_error_not_a_crash() {
    for (i, open) in ["(", "[", "-", "not "].iter().enumerate() {
        let p = file(&format!("deep{}.bn", i), &open.repeat(100_000));
        let (ok, out) = bn(&["check", p.to_str().unwrap()]);
        assert!(!ok && out.contains("E0002"), "{}: {}", open, &out[..out.len().min(300)]);
    }
}

#[test]
fn units_are_checked() {
    let p = file("unit.bn", "fn f(d: float<m>, t: float<s>) -> float<m/s>\n    d / t\n\nlet y: float<m> = 1.0\nprint(y + f(y, 2.0))\n");
    let (ok, out) = bn(&["check", p.to_str().unwrap()]);
    assert!(!ok && out.contains("E0115"), "{}", out);
}

#[test]
fn modules_can_define_the_same_type_name() {
    file("ns_a.bn", "type Point = { x: int }\n");
    file("ns_b.bn", "type Point = { y: int }\n");
    let p = file("ns_main.bn", "import ns_a as a\nimport ns_b as b\nprint(a.Point { x: 1 }, b.Point { y: 2 })\n");
    let (ok, out) = bn(&["run", p.to_str().unwrap()]);
    assert!(ok && out.contains("Point(1) ns_b.Point(2)"), "{}", out);
}

#[test]
fn generics_are_rigid_and_refinements_are_checked() {
    let p = file("rigid.bn", "fn f<T>(x: T)\n    x + 1\n");
    assert!(!bn(&["check", p.to_str().unwrap()]).0);
    let p = file("refine.bn", "fn f(x: int where x > 0)\n    x\n\nprint(f(0))\n");
    let (ok, out) = bn(&["run", p.to_str().unwrap()]);
    assert!(!ok && out.contains("requires"), "{}", out);
}

#[test]
fn many_arrays_in_one_native_loop_do_not_crash() {
    let names: Vec<String> = (0..40).map(|i| format!("a{}", i)).collect();
    let mut src: String = names.iter().enumerate().map(|(i, n)| format!("{} = [{}, {}]\n", n, i, i)).collect();
    let sum: Vec<String> = names.iter().map(|n| format!("{}[i % 2]", n)).collect();
    src.push_str(&format!("t = 0\nfor i in range(3000)\n    t = t + {}\nprint(t)\n", sum.join(" + ")));
    same_on_all_engines("views.bn", &src, "2340000\n");
}

#[test]
fn graph_lists_calls_effects_and_contracts() {
    let p = file("graph.bn", "fn a(x)\n    requires x > 0\n    print(x)\n    x\n\nfn b()\n    a(1)\n");
    let (ok, out) = bn(&["graph", p.to_str().unwrap()]);
    assert!(ok, "{}", out);
    assert!(out.contains("\"calls\":[\"a\"]") && out.contains("\"called_by\":[\"b\"]"), "{}", out);
    assert!(out.contains("\"effects\":[\"Io\"]") && out.contains("\"kind\":\"requires\""), "{}", out);
}

#[test]
fn lab_runs_cells_and_rejects_strangers() {
    use std::io::{BufRead, BufReader, Read, Write};
    let mut child = Command::new(env!("CARGO_BIN_EXE_bn")).args(["lab", "--port", "0"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let url = line.trim().split("http://").nth(1).unwrap().to_string();
    let (addr, key) = url.split_once("/?t=").unwrap();
    let post = |token: &str, host: &str, body: &str| {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(s, "POST /run HTTP/1.1\r\nHost: {}\r\nX-Token: {}\r\nContent-Length: {}\r\n\r\n{}", host, token, body.len(), body).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let first = post(key, addr, "x = 20");
    let second = post(key, addr, "x + 1");
    let bad_token = post("nope", addr, "x");
    let bad_host = post(key, "evil.example:80", "x");
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(first.starts_with("HTTP/1.1 200"), "{}", first);
    assert!(second.ends_with("21\n"), "{}", second);
    assert!(bad_token.starts_with("HTTP/1.1 403"), "{}", bad_token);
    assert!(bad_host.starts_with("HTTP/1.1 403"), "{}", bad_host);
}

#[test]
fn natively_built_arrays_keep_value_semantics() {
    same_on_all_engines(
        "arr_alias.bn",
        "fn build(n)\n    out = []\n    for i in range(n)\n        out = append(out, i)\n    out\n\nfn alias(n)\n    a = [1, 2]\n    b = a\n    a = append(a, n)\n    b = append(b, n + 1)\n    c = a\n    a = append(a, 7)\n    c = append(c, 8)\n    [sum(a), sum(b), sum(c)]\n\nfn keep(xs)\n    ys = append(xs, 9)\n    sum(ys) + sum(xs)\n\nx = [5]\nprint(build(4), alias(3), keep(x), x)\ng = []\nh = g\nfor i in range(3)\n    g = append(g, i)\n    if i == 1\n        h = g\ng = append(g, 10)\nprint(g, h)\n",
        "[0, 1, 2, 3] [13, 7, 14] 19 [5]\n[0, 1, 2, 10] [0, 1]\n",
    );
}

#[test]
fn running_out_of_native_array_memory_falls_back_to_the_vm() {
    same_on_all_engines(
        "arr_hog.bn",
        "fn hog(n)\n    t = 0\n    for i in range(n)\n        a = [i, i, i, i]\n        t = t + a[3]\n    t\n\nprint(hog(2500000))\n",
        "3124998750000\n",
    );
}

#[test]
fn an_abandoned_native_attempt_leaves_nothing_behind() {
    let p = file(
        "stale.bn",
        "fn id(xs)\n    xs\n\nfn f(n, xs)\n    a = [1, 2]\n    b = a\n    c = [n]\n    d = xs\n    a = id(c)\n    b = [9, len(a), sum(a)]\n    for v in d\n        if v > 5\n            break\n        d = append(d, v)\n    d = c\n    if len(d) > 5\n        c = d\n    else\n        c = append(d, n)\n    d = append(c, 9)\n    a = id(d)\n    for v in b\n        if v > 7\n            break\n        c = append(c, v)\n    [sum(a), len(a), sum(b), len(b), sum(c), len(c), sum(d), len(d)]\n\nys = [4, 5, 6]\nfor r in range(3)\n    print(f(r, ys), ys)\n",
    );
    let p = p.to_str().unwrap();
    let native = bn(&["run", p]);
    assert!(native.0, "{}", native.1);
    assert_eq!(native, bn(&["run", "--no-native", p]));
}

#[test]
fn native_element_writes_do_not_leak_into_other_names() {
    same_on_all_engines(
        "arr_write.bn",
        "fn poke(xs)\n    ys = xs\n    xs[0] = 100\n    ys[1] = 200\n    [xs[0], xs[1], ys[0], ys[1]]\n\nfn walk(xs)\n    seen = []\n    for v in xs\n        xs[2] = 50\n        seen = append(seen, v)\n    [sum(seen), sum(xs)]\n\nfn twice(xs)\n    xs[0] = xs[0] * 2\n    held = xs\n    xs[0] = xs[0] * 2\n    held[0] + xs[0] * 1000\n\na = [1, 2, 3]\nb = a\nfor i in range(3)\n    a[i] = a[i] * 10\nprint(poke([1, 2, 3]), walk([1, 2, 3]), twice([5]), a, b)\n",
        "[100, 2, 1, 200] [6, 53] 20010 [10, 20, 30] [1, 2, 3]\n",
    );
    let p = file("arr_oob.bn", "fn f(xs, i)\n    xs[i] = 1\n    xs\n\nprint(f([1, 2], 0))\nprint(f([1, 2], -1))\n");
    let p = p.to_str().unwrap();
    assert_eq!(bn(&["run", p]), bn(&["run", "--no-native", p]));
}

#[test]
fn native_map_and_filter_match_the_vm() {
    same_on_all_engines(
        "mapf.bn",
        "fn go(n)\n    xs = []\n    for i in range(n)\n        xs = append(xs, i)\n    a = map(xs, fn(x) x * x)\n    b = filter(a, fn(x) x % 2 == 0)\n    c = map(b, fn(x) x / 2)\n    d = filter(xs, fn(x) x > 100)\n    [sum(a), sum(b), len(b), len(d)]\n\nfn half(n) -> array[float]\n    map([n, n + 1], fn(x) x / 2)\n\nprint(go(10), half(3))\n",
        "[285, 120, 5, 0] [1.5, 2.0]\n",
    );
}
