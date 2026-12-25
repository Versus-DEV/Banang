pub struct Entry {
    pub code: &'static str,
    pub title: &'static str,
    pub text: &'static str,
    pub bad: &'static str,
    pub good: &'static str,
}

pub const ENTRIES: &[Entry] = &[
    Entry {
        code: "E0001",
        title: "lexer error",
        text: "The text could not be split into words and symbols: an unterminated string, a stray character, a tab used for indentation, or inconsistent indentation. Indent with spaces only, and keep each string on one line.",
        bad: "x = \"unterminated\n",
        good: "x = \"terminated\"\n",
    },
    Entry {
        code: "E0002",
        title: "syntax error",
        text: "The program is not valid Banang: for example a dangling operator, a missing indented block, or two statements on one line. The message says what was expected and what was found.",
        bad: "x = (1 +\n",
        good: "x = (1 + 2)\n",
    },
    Entry {
        code: "E0101",
        title: "type mismatch",
        text: "A value has a different type from the one that is required: an argument that does not fit the parameter, a returned value that does not match the declared return type, an assignment that changes a variable's type, or a pattern that cannot match the value. An int may be used where a float is expected, but not the reverse.",
        bad: "fn f(x: int) -> int\n    x\n\nprint(f(\"a\"))\n",
        good: "fn f(x: int) -> int\n    x\n\nprint(f(1))\n",
    },
    Entry {
        code: "E0102",
        title: "undefined name",
        text: "The name is not a variable, function, constructor or builtin that is visible here. Check the spelling (a \"did you mean\" hint is given when a close name exists), and remember that pattern variables exist only inside their own match arm.",
        bad: "print(count)\n",
        good: "count = 3\nprint(count)\n",
    },
    Entry {
        code: "E0103",
        title: "wrong number of arguments",
        text: "A function or constructor was called with more or fewer arguments than it takes.",
        bad: "fn add(a, b)\n    a + b\n\nprint(add(1))\n",
        good: "fn add(a, b)\n    a + b\n\nprint(add(1, 2))\n",
    },
    Entry {
        code: "E0104",
        title: "branches have different types",
        text: "When an `if` or `match` is used as a value, every branch must produce the same type. Used as a statement, branches may differ.",
        bad: "x = if true\n    1\nelse\n    \"one\"\n",
        good: "x = if true\n    1\nelse\n    2\n",
    },
    Entry {
        code: "E0105",
        title: "unknown type name",
        text: "A type annotation names a type that does not exist. The built-in types are int, float, str, bool, unit, any and array[T]; other names must be declared with `type`.",
        bad: "fn f(x: integer)\n    x\n",
        good: "fn f(x: int)\n    x\n",
    },
    Entry {
        code: "E0106",
        title: "bad operand",
        text: "An operator, condition or comparison was given a value it cannot use: a condition that is not bool (there are no truthy values), arithmetic on text and numbers, or ordering comparisons on arrays.",
        bad: "if 1\n    print(\"x\")\n",
        good: "if 1 > 0\n    print(\"x\")\n",
    },
    Entry {
        code: "E0107",
        title: "return outside a function",
        text: "`return` only makes sense inside a function body.",
        bad: "return 1\n",
        good: "fn f()\n    return 1\n\nprint(f())\n",
    },
    Entry {
        code: "E0108",
        title: "unknown field",
        text: "Field access `value.name` needs a value whose type has a field of that name in every variant. For types with several variants, use `match`.",
        bad: "type P = P(x)\n\np = P(1)\nprint(p.y)\n",
        good: "type P = P(x)\n\np = P(1)\nprint(p.x)\n",
    },
    Entry {
        code: "E0109",
        title: "cannot call, index or loop over that type",
        text: "Only functions can be called, only arrays can be indexed, and only arrays and strings can be looped over.",
        bad: "n = 5\nprint(n[0])\n",
        good: "xs = [5]\nprint(xs[0])\n",
    },
    Entry {
        code: "E0110",
        title: "name used before it is assigned",
        text: "At the top level, statements run in order, so a variable must be assigned above the line that reads it. (Inside functions, top-level variables may be read freely.)",
        bad: "print(x)\nx = 1\n",
        good: "x = 1\nprint(x)\n",
    },
    Entry {
        code: "E0113",
        title: "undeclared effect",
        text: "A function that declares `uses { ... }` may only do what it lists, directly or through anything it names. The effects are Io, Fs, Net, Proc, Env, Time and Random. A function without `uses` is not restricted.",
        bad: "fn f(x) uses {}\n    print(x)\n    x\n\nprint(f(1))\n",
        good: "fn f(x) uses {Io}\n    print(x)\n    x\n\nprint(f(1))\n",
    },
    Entry {
        code: "E0114",
        title: "trait bound not satisfied",
        text: "A generic function with a bound such as `<T: Show>` was called with a type that has no `impl` of that trait.",
        bad: "trait Show\n    fn show(self)\n\nfn f<T: Show>(x: T)\n    x.show()\n\nprint(f(1))\n",
        good: "trait Show\n    fn show(self)\n\nimpl Show for int\n    fn show(self)\n        \"n\"\n\nfn f<T: Show>(x: T)\n    x.show()\n\nprint(f(1))\n",
    },
    Entry {
        code: "E0115",
        title: "unit mismatch",
        text: "Two quantities with different units were added, compared, assigned or passed where another unit is declared. Units come from annotations such as float<m/s>; plain numbers adopt the unit they meet.",
        bad: "fn f(d: float<m>, t: float<s>)\n    d + t\n\nprint(f(1.0, 2.0))\n",
        good: "fn f(d: float<m>, t: float<s>) -> float<m/s>\n    d / t\n\nprint(f(1.0, 2.0))\n",
    },
    Entry {
        code: "E0112",
        title: "assigning to a constant",
        text: "A name declared with `const` is set once, where it is declared, and never changed. Assigning to it again, anywhere (including inside a function, where an assignment would otherwise make a new local variable), is an error. If you need a value that changes, use an ordinary variable with a different name.",
        bad: "const LIMIT = 10\nLIMIT = 20\nprint(LIMIT)\n",
        good: "const LIMIT = 10\ncount = 0\ncount = count + LIMIT\nprint(count)\n",
    },
    Entry {
        code: "E0111",
        title: "break or continue outside a loop",
        text: "`break` leaves the nearest enclosing `while` or `for` loop, and `continue` skips to its next iteration. Both only make sense inside a loop body, and a loop in the calling function does not count: a function body starts outside every loop.",
        bad: "fn f(x)\n    if x > 0\n        break\n    x\n\nprint(f(1))\n",
        good: "i = 0\nwhile true\n    i = i + 1\n    if i > 3\n        break\nprint(i)\n",
    },
    Entry {
        code: "E0201",
        title: "non-exhaustive match",
        text: "Some possible value is matched by no arm, which would be a runtime failure. The message shows one uncovered case. Add an arm for it, or a catch-all `_` arm. `bn fix --all` can insert a `todo` placeholder arm for you; fill it in before shipping.",
        bad: "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n",
        good: "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n        B => 2\n",
    },
    Entry {
        code: "E0202",
        title: "unknown constructor in a pattern",
        text: "A capitalized name in a pattern must be a constructor declared by a `type`. Check the spelling.",
        bad: "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n        C => 2\n",
        good: "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n        B => 2\n",
    },
    Entry {
        code: "E0203",
        title: "constructor pattern has the wrong number of fields",
        text: "A constructor pattern must list exactly as many sub-patterns as the constructor has fields. Use `_` for a field you do not need.",
        bad: "type T = A(x) | B\n\nfn f(t)\n    match t\n        A(x, y) => 1\n        B => 2\n",
        good: "type T = A(x) | B\n\nfn f(t)\n    match t\n        A(x) => 1\n        B => 2\n",
    },
    Entry {
        code: "E0204",
        title: "or-pattern alternatives bind different names",
        text: "In a pattern like `A(a) | B(b)`, every alternative must bind the same set of names, because the arm body can only use names that are always available.",
        bad: "type T = A(x) | B(y)\n\nfn f(t)\n    match t\n        A(a) | B(b) => 1\n",
        good: "type T = A(x) | B(y)\n\nfn f(t)\n    match t\n        A(a) | B(a) => a\n",
    },
    Entry {
        code: "E0301",
        title: "duplicate definition",
        text: "A type, constructor or function name is defined more than once. Rename one of them.",
        bad: "fn f()\n    1\n\nfn f()\n    2\n",
        good: "fn f()\n    1\n\nfn g()\n    2\n",
    },
    Entry {
        code: "W0201",
        title: "unreachable match arm (warning)",
        text: "An earlier arm already matches every value this arm would match, so it can never run. Remove it, or move it above the arm that shadows it. `bn fix` removes it automatically.",
        bad: "fn f(n)\n    match n\n        _ => 1\n        0 => 2\n",
        good: "fn f(n)\n    match n\n        0 => 2\n        _ => 1\n",
    },
    Entry {
        code: "R0001",
        title: "runtime error",
        text: "The checker accepted the program, but something failed while it ran: an index out of range, a division or modulo by zero, integer overflow, a `todo`, a failed `assert`, or similar. The message and location say which.",
        bad: "xs = [1]\nprint(xs[3])\n",
        good: "xs = [1]\nprint(xs[0])\n",
    },
];

pub fn explain(code: &str) -> Option<String> {
    let c = code.to_uppercase();
    ENTRIES.iter().find(|e| e.code == c).map(|e| {
        let indent = |s: &str| s.lines().map(|l| format!("    {}", l)).collect::<Vec<_>>().join("\n");
        format!(
            "{}: {}\n\n{}\n\nExample that is rejected:\n\n{}\n\nFixed:\n\n{}\n",
            e.code,
            e.title,
            e.text,
            indent(e.bad),
            indent(e.good)
        )
    })
}

pub fn list() -> String {
    ENTRIES.iter().map(|e| format!("{}  {}\n", e.code, e.title)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::Interp;
    use crate::lexer::lex;
    use crate::parser::parse;
    use crate::types::check;

    #[test]
    fn every_example_matches_its_code() {
        for e in ENTRIES {
            match e.code {
                "E0001" => {
                    assert!(lex(e.bad).is_err(), "{}", e.code);
                    assert!(lex(e.good).is_ok());
                }
                "E0002" => {
                    assert!(parse(lex(e.bad).unwrap()).is_err(), "{}", e.code);
                    assert!(parse(lex(e.good).unwrap()).is_ok());
                }
                "R0001" => {
                    let bad = parse(lex(e.bad).unwrap()).unwrap();
                    assert!(check(&bad).diags.is_empty());
                    assert!(Interp::new(true).run(&bad).is_err());
                    let good = parse(lex(e.good).unwrap()).unwrap();
                    assert!(Interp::new(true).run(&good).is_ok());
                }
                code => {
                    let bad = check(&parse(lex(e.bad).unwrap()).unwrap());
                    assert!(bad.diags.iter().any(|d| d.code == code), "bad example for {} gave {:?}", code, bad.diags);
                    let good = check(&parse(lex(e.good).unwrap()).unwrap());
                    assert!(good.diags.is_empty(), "good example for {} gave {:?}", code, good.diags);
                }
            }
        }
    }

    #[test]
    fn lookup_is_case_insensitive_and_unknown_is_none() {
        assert!(explain("e0201").unwrap().starts_with("E0201: non-exhaustive match"));
        assert!(explain("E9999").is_none());
        assert!(list().contains("E0102  undefined name"));
    }
}
