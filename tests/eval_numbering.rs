//! Perl numbers its string evals, and the number shows in what the code
//! sees (`__FILE__`, die and warn locations: "at (eval 12) line 1."). The
//! port's helper snippets (`Interp::eval_snippet`), which stand for code the
//! Perl runs inline, must take no number, so that the string evals after
//! them get perl's.

use exiftool_rs::interp::{Interp, Scope, Want};

fn eval(it: &mut Interp, code: &str) -> String {
    let scope = Scope::new(None);
    match it.eval_string(code.as_bytes(), "main", &scope, Want::Scalar) {
        Ok(v) => v.last().map(|v| v.to_text()).unwrap_or_default(),
        Err(e) => e.to_text(),
    }
}

fn snippet(it: &mut Interp, code: &str) -> String {
    let scope = Scope::new(None);
    match it.eval_snippet(code.as_bytes(), "main", &scope, Want::Scalar) {
        Ok(v) => v.last().map(|v| v.to_text()).unwrap_or_default(),
        Err(e) => e.to_text(),
    }
}

#[test]
fn file_names_the_eval() {
    let mut it = Interp::new();
    assert_eq!(eval(&mut it, "__FILE__"), "(eval 1)");
    assert_eq!(eval(&mut it, "eval { die 'x' }; $@"), "x at (eval 2) line 1.\n");
    // a nested string eval takes the next number, and its caller keeps its own
    assert_eq!(eval(&mut it, "my $f = eval '__FILE__'; \"$f \" . __FILE__"), "(eval 4) (eval 3)");
}

#[test]
fn snippets_take_no_number() {
    let mut it = Interp::new();
    assert_eq!(eval(&mut it, "__FILE__"), "(eval 1)");
    assert_eq!(snippet(&mut it, "chr(65)"), "A");
    assert_eq!(snippet(&mut it, "1 +"), snippet(&mut it, "1 +")); // a syntax error neither
    assert_eq!(eval(&mut it, "__FILE__"), "(eval 2)");
    // a string eval run from inside a snippet still counts
    assert_eq!(snippet(&mut it, "eval '__FILE__'"), "(eval 3)");
    assert_eq!(eval(&mut it, "__FILE__"), "(eval 4)");
}

#[test]
fn snippets_die_without_a_number() {
    let mut it = Interp::new();
    // a die in a snippet is located at its caller, with no eval number
    let e = snippet(&mut it, "die 'x'");
    assert!(!e.contains("(eval 1)"), "{e}");
    assert_eq!(eval(&mut it, "__FILE__"), "(eval 1)");
}
