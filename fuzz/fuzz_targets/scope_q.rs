//! A `scopeQ` expression (ETSI GS CIM 009 v1.9.1 clause 4.19).
//!
//! A narrowed expression is written back out and forwarded, so what Libra writes has to read back as
//! what it meant: the written text parses back to an expression that is written the same way.
//!
//! Nothing is regrouped on the way. The grammar has no nesting and no precedence to resolve, so the
//! written text holds the alternatives of the accepted text, each as it was accepted, and a broker
//! reads the same alternatives Libra judged. Only what means nothing changes: every `,` disjunction
//! is spelled `|`, one scope in parentheses loses them, and the conjunctions come last.
//!
//! An accepted expression holds no control character: no production of the grammar admits one.
//!
//! No scope of an accepted expression holds an operator (`,`, `|`, `;`, `(` or `)`): a broker splits
//! the expression on every one of them, so a scope holding one would be judged here as one scope and
//! applied there as several.
#![no_main]

use libfuzzer_sys::fuzz_target;
use libra_enforcement_scope::expression::ScopeExpression;

fuzz_target!(|source: &str| {
    let Ok(expression) = ScopeExpression::parse(source) else {
        return;
    };

    // No grammar admits a control character, so an accepted expression holds none.
    assert!(!source.chars().any(char::is_control), "{source:?}");

    let rendered = expression.to_string();
    // No disjunction stands inside parentheses, so every one separates two alternatives.
    let (conjunctions, scopes): (Vec<&str>, Vec<&str>) = source.split([',', '|']).partition(|alternative| alternative.contains(';'));
    let scopes = scopes.into_iter().map(|scope| scope.trim_start_matches('(').trim_end_matches(')'));
    assert_eq!(rendered, scopes.chain(conjunctions).collect::<Vec<_>>().join("|"), "{source:?}");
    assert_eq!(
        ScopeExpression::parse(&rendered).map(|read| read.to_string()).as_ref(),
        Ok(&rendered),
        "{source:?}"
    );

    for scope in expression.scopes() {
        assert!(!scope.as_str().contains([',', '|', ';', '(', ')']), "{source:?}: {scope}");
    }
});
