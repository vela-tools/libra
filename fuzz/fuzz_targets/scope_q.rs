//! A `scopeQ` expression (ETSI GS CIM 009 v1.9.1 clause 4.19).
//!
//! A narrowed expression is written back out and forwarded, so what Libra writes has to read back as
//! what it meant: the written text parses back to the same expression.
//!
//! Nothing is regrouped on the way. The grammar has no nesting and no precedence to resolve, so the
//! written text is the accepted text with every `,` disjunction spelled `|`, and a broker reads the
//! same alternatives Libra judged.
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
    assert_eq!(rendered, source.replace(',', "|"), "{source:?}");
    assert_eq!(ScopeExpression::parse(&rendered).as_ref(), Ok(&expression), "{source:?}");

    for scope in expression.scopes() {
        assert!(!scope.as_str().contains([',', '|', ';', '(', ')']), "{source:?}: {scope}");
    }
});
