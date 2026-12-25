use crate::types::{Fix, FixKind};

#[derive(Debug, Clone, PartialEq)]
pub struct TextEdit {
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub text: String,
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn arm_end(lines: &[&str], start: usize, indent: usize) -> usize {
    let mut end = start;
    let mut i = start;
    while i < lines.len() {
        let l = lines[i];
        if l.trim().is_empty() {
            i += 1;
            continue;
        }
        if indent_of(l) > indent {
            end = i + 1;
            i += 1;
        } else {
            break;
        }
    }
    end
}

pub fn edits_for(src: &str, fix: &Fix) -> Vec<TextEdit> {
    let lines: Vec<&str> = src.split('\n').collect();
    match &fix.kind {
        FixKind::Replace { line, col, len, text } => vec![TextEdit {
            line: *line,
            col: *col,
            end_line: *line,
            end_col: col + len,
            text: text.clone(),
        }],
        FixKind::AddArm { arm_line, arm_col, text } => {
            let indent = arm_col - 1;
            let end = arm_end(&lines, *arm_line, indent);
            let pad = " ".repeat(indent);
            if end < lines.len() {
                vec![TextEdit {
                    line: end + 1,
                    col: 1,
                    end_line: end + 1,
                    end_col: 1,
                    text: format!("{}{}\n", pad, text),
                }]
            } else {
                let c = lines[end - 1].chars().count() + 1;
                vec![TextEdit { line: end, col: c, end_line: end, end_col: c, text: format!("\n{}{}", pad, text) }]
            }
        }
        FixKind::DeleteArm { arm_line, arm_col } => {
            let indent = arm_col - 1;
            let end = arm_end(&lines, *arm_line, indent);
            if end < lines.len() {
                vec![TextEdit { line: *arm_line, col: 1, end_line: end + 1, end_col: 1, text: String::new() }]
            } else {
                let c = lines[end - 1].chars().count() + 1;
                vec![TextEdit { line: *arm_line, col: 1, end_line: end, end_col: c, text: String::new() }]
            }
        }
    }
}

pub fn apply(src: &str, edits: &[TextEdit]) -> String {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut starts = vec![0usize];
    for l in &lines {
        let next = starts.last().unwrap() + l.len() + 1;
        starts.push(next);
    }
    let off = |line: usize, col: usize| -> usize {
        let li = line.clamp(1, lines.len()) - 1;
        let l = lines[li];
        let byte = l.char_indices().nth(col.saturating_sub(1)).map(|(b, _)| b).unwrap_or(l.len());
        starts[li] + byte
    };
    let mut spans: Vec<(usize, usize, &str)> =
        edits.iter().map(|e| (off(e.line, e.col), off(e.end_line, e.end_col), e.text.as_str())).collect();
    spans.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = src.to_string();
    let mut limit = usize::MAX;
    for (s, e, t) in spans {
        if e > limit {
            continue;
        }
        out.replace_range(s..e, t);
        limit = s;
    }
    out
}

pub fn diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let mut out = String::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if i < n && (j == m || lcs[i + 1][j] >= lcs[i][j + 1]) {
            out.push_str(&format!("- {:>3} | {}\n", i + 1, a[i]));
            i += 1;
        } else {
            out.push_str(&format!("+ {:>3} | {}\n", j + 1, b[j]));
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;
    use crate::parser::parse;
    use crate::types::{check, Severity};

    fn fix_all(src: &str, include_unsure: bool) -> (String, usize) {
        let mut src = src.to_string();
        let mut total = 0;
        for _ in 0..10 {
            let report = check(&parse(lex(&src).unwrap()).unwrap());
            let mut edits = Vec::new();
            for d in &report.diags {
                for f in &d.fixes {
                    if f.machine_applicable || include_unsure {
                        edits.extend(edits_for(&src, f));
                        break;
                    }
                }
            }
            if edits.is_empty() {
                break;
            }
            let next = apply(&src, &edits);
            if next == src {
                break;
            }
            total += edits.len();
            src = next;
        }
        (src, total)
    }

    fn errors_left(src: &str) -> usize {
        let report = check(&parse(lex(src).unwrap()).unwrap());
        report.diags.iter().filter(|d| d.severity == Severity::Error).count()
    }

    #[test]
    fn typo_in_name_is_replaced() {
        let src = "fn fib(n)\n    n\n\nprint(fibb(3))\n";
        let (fixed, n) = fix_all(src, true);
        assert_eq!(n, 1);
        assert_eq!(fixed, "fn fib(n)\n    n\n\nprint(fib(3))\n");
        assert_eq!(errors_left(&fixed), 0);
    }

    #[test]
    fn typo_fix_needs_the_all_flag() {
        let src = "fn fib(n)\n    n\n\nprint(fibb(3))\n";
        let (fixed, n) = fix_all(src, false);
        assert_eq!(n, 0);
        assert_eq!(fixed, src);
    }

    #[test]
    fn missing_arm_is_added_with_a_todo() {
        let src = "type T = A | B | C\n\nfn f(t)\n    match t\n        A => 1\n        B => 2\n\nprint(f(A))\n";
        let (fixed, _) = fix_all(src, true);
        assert!(fixed.contains("        C => todo(\"C\")\n"), "{}", fixed);
        assert_eq!(errors_left(&fixed), 0);
    }

    #[test]
    fn several_missing_arms_are_added_over_passes() {
        let src = "type T = A | B | C\n\nfn f(t)\n    match t\n        A => 1\n";
        let (fixed, n) = fix_all(src, true);
        assert_eq!(n, 2);
        assert!(fixed.contains("B => todo(\"B\")") && fixed.contains("C => todo(\"C\")"));
        assert_eq!(errors_left(&fixed), 0);
    }

    #[test]
    fn missing_arm_after_a_block_arm() {
        let src = "type T = A | B\n\nfn f(t)\n    match t\n        A =>\n            x = 1\n            x + 1\n\nprint(1)\n";
        let (fixed, _) = fix_all(src, true);
        assert_eq!(
            fixed,
            "type T = A | B\n\nfn f(t)\n    match t\n        A =>\n            x = 1\n            x + 1\n        B => todo(\"B\")\n\nprint(1)\n"
        );
    }

    #[test]
    fn missing_arm_at_end_of_file_without_newline() {
        let src = "type T = A | B\n\nfn f(t)\n    match t\n        A => 1";
        let (fixed, _) = fix_all(src, true);
        assert_eq!(fixed, "type T = A | B\n\nfn f(t)\n    match t\n        A => 1\n        B => todo(\"B\")");
    }

    #[test]
    fn unreachable_arm_is_removed_automatically() {
        let src = "fn f(n)\n    match n\n        _ => 1\n        0 =>\n            print(\"zero\")\n            2\n\nprint(f(0))\n";
        let (fixed, n) = fix_all(src, false);
        assert_eq!(n, 1);
        assert_eq!(fixed, "fn f(n)\n    match n\n        _ => 1\n\nprint(f(0))\n");
    }

    #[test]
    fn diff_marks_changes() {
        let d = diff("a\nb\nc\n", "a\nx\nc\n");
        assert_eq!(d, "-   2 | b\n+   2 | x\n");
    }

    #[test]
    fn apply_handles_non_ascii_text() {
        let src = "name = \"héllo\"\nprint(nmae)\n";
        let (fixed, _) = fix_all(src, true);
        assert_eq!(fixed, "name = \"héllo\"\nprint(name)\n");
    }
}
