//! The `scopeQ` grammar, parsed rather than split.
//!
//! `scopeQ` is a boolean expression over scope paths, not a list, and ETSI GS CIM 009 v1.9.1 clause
//! 4.19 gives it two levels and no more. The expression is a disjunction of alternatives, `|` and `,`
//! both spelling the disjunction (`orOp = %x7C / %x2C`). An alternative is one scope, or a
//! conjunction of scopes joined by `;` inside parentheses (`OrScopeQ = %x28 ScopeQ *(andOp ScopeQ)
//! %x29`). A conjunction stands only inside parentheses, and a group holds scopes and nothing else.
//!
//! Splitting the value on `[',', ';']` and re-joining the pieces with `,` would silently turn every
//! conjunction into a disjunction: a caller asking for entities in `/Madrid/Gardens` **and**
//! `/Madrid/Parks` would be answered with entities in either, a broader result set than the one they
//! asked for and than the one the proxy believed it had authorised. Parsing the expression is what
//! makes narrowing a leaf possible without changing the shape of the caller's filter around it.
//!
//! Because nothing nests, the expression is held as a list of alternatives, each one scope or a list
//! of them, rather than as a tree. Reading it, narrowing it, writing it back and dropping it all
//! iterate, so the stack an expression takes does not grow with its length or its brackets. The
//! shapes outside the grammar are refused rather than read: a group inside a group, which would need
//! a tree again, and a conjunction or disjunction where the grammar has none, whose grouping would be
//! left to whichever broker reads it.

use crate::{
    error::ScopeError,
    matching::{ScopeCoverage, evaluate_scope_request},
};
use libra_policy_model::scope::ScopePattern;
use std::{
    fmt::{Display, Formatter, Result as FmtResult},
    slice,
};

/// Characters that end a scope path.
///
/// Every operator of the grammar is one, `,` included: a broker splits the expression on each of
/// them, so a scope read here past one would be a scope the broker never applies, followed by one
/// nobody judged. Whitespace is included because a scope segment cannot contain any: stopping
/// there turns `/A /B` into a scope followed by input that is not a connective, which is a parse
/// failure rather than a scope nobody could ever have meant.
const SCOPE_TERMINATORS: [char; 9] = [';', '|', ',', '(', ')', ' ', '\t', '\r', '\n'];

/// The two spellings of the disjunction (clause 4.19 `orOp`).
const OR_OPERATORS: [char; 2] = ['|', ','];

/// How many scopes one expression may name.
///
/// A long expression no longer strains the stack, but every scope in it is judged against every
/// pattern the policy allows, and an expression arrives before anything has been authorised. The
/// bound is the one a `q` filter is held to.
const MAX_SCOPES: usize = 128;

/// How many conjunctions narrowing one conjunction may produce.
///
/// A scope of a conjunction that the restriction covers only in part becomes the disjunction of the
/// allowed patterns it covers, and a disjunction cannot stand inside a group, so the conjunction is
/// distributed over it: `(a|b);c` is written `(a;c)|(b;c)`. Each such scope multiplies the number of
/// conjunctions by the number of patterns it narrows to, so the count grows exponentially with the
/// caller's input. Past this bound the filter is refused rather than rewritten.
const MAX_DISTRIBUTED_CONJUNCTIONS: usize = 64;

/// A parsed `scopeQ` expression: the disjunction of its alternatives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeExpression {
    /// Never empty: a parse reads at least one, and narrowing refuses an expression left with none.
    alternatives: Vec<Alternative>,
}

/// One side of the disjunction (clause 4.19 `OrScopeQ`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Alternative {
    /// One scope, possibly with wildcards.
    Scope(ScopePattern),
    /// `(a;b)`: every scope must hold. Two scopes at least: one alone in parentheses is a
    /// [`Self::Scope`].
    ///
    /// A scope here may end in `#`, as the scope syntax allows everywhere, although clause 4.19
    /// reserves that suffix for a scope standing alone. It changes which scopes the operand covers,
    /// not the shape of the expression.
    Conjunction(Vec<ScopePattern>),
}

impl ScopeExpression {
    /// Parses a `scopeQ` expression.
    ///
    /// # Errors
    ///
    /// Returns [`ScopeError::MalformedExpression`] when the expression does not fit the grammar or
    /// names more than [`MAX_SCOPES`] scopes, and [`ScopeError::MalformedScope`] when a leaf is not a
    /// usable scope path. Both are refusals: an expression Libra cannot read is one whose scopes it
    /// cannot check, while the broker behind it would apply the expression whole.
    pub fn parse(source: &str) -> Result<Self, ScopeError> {
        let mut parser = Parser::new(source);
        let mut alternatives = vec![parser.parse_alternative()?];

        while parser.eat_disjunction() {
            alternatives.push(parser.parse_alternative()?);
        }
        parser.expect_end()?;

        Ok(Self { alternatives })
    }

    /// Builds the disjunction of every pattern a policy allows.
    ///
    /// `None` for an empty list, which is what stops the layer emitting `scopeQ=`, which a broker reads
    /// as no filter at all.
    #[must_use]
    pub fn any_of(patterns: &[ScopePattern]) -> Option<Self> {
        if patterns.is_empty() {
            return None;
        }

        // The expression owns its scopes, and the policy's patterns are only borrowed.
        let alternatives = patterns.iter().cloned().map(Alternative::Scope).collect();

        Some(Self { alternatives })
    }

    /// Every scope the expression names, in order of appearance.
    #[must_use]
    pub fn scopes(&self) -> Vec<&ScopePattern> {
        self.alternatives.iter().flat_map(Alternative::scopes).collect()
    }

    /// Rewrites every scope so the expression asks for no more than the policy allows.
    ///
    /// A scope already inside the restriction is kept as written; one that is broader is replaced by
    /// the disjunction of the allowed patterns it covers. A scope that overlaps nothing the policy
    /// allows is taken out: the disjunction keeps its other alternatives, and a conjunction is gone
    /// with it, since an entity in a forbidden scope is not readable for also being in an allowed
    /// one. A conjunction stays a conjunction, which is the whole reason this is parsed rather than
    /// split. One of its scopes that narrows to several patterns distributes it over them, so
    /// `(/Madrid/#;/X)` narrowed on its first scope becomes `(/Madrid/A;/X)|(/Madrid/B;/X)`.
    ///
    /// # Errors
    ///
    /// Returns [`ScopeError::ScopeDenied`], naming the first scope that overlaps nothing, when
    /// nothing of the expression remains, and [`ScopeError::ConjunctionTooBroad`] when distributing
    /// a conjunction would write more than [`MAX_DISTRIBUTED_CONJUNCTIONS`] of them.
    pub fn narrow(&self, allowed: &[ScopePattern]) -> Result<Self, ScopeError> {
        let mut first_denied = None;
        let mut alternatives = Vec::with_capacity(self.alternatives.len());

        for alternative in &self.alternatives {
            match alternative {
                Alternative::Scope(scope) => match evaluate_scope_request(allowed, scope) {
                    // The narrowed expression is a new value; the request's is only borrowed.
                    ScopeCoverage::Allowed => alternatives.push(Alternative::Scope(scope.clone())),
                    ScopeCoverage::Narrow(narrowed) => alternatives.extend(narrowed.into_iter().map(Alternative::Scope)),
                    ScopeCoverage::Denied => {
                        // Cloned because the error owns the refused scope and the request keeps its own.
                        first_denied.get_or_insert_with(|| scope.clone());
                    }
                },
                Alternative::Conjunction(scopes) => alternatives.extend(narrow_conjunction(scopes, allowed, &mut first_denied)?),
            }
        }

        match (alternatives.is_empty(), first_denied) {
            (false, _) => Ok(Self { alternatives }),
            (true, Some(scope)) => Err(ScopeError::ScopeDenied { scope }),
            // An expression loses every alternative only by having a scope denied, so this is never
            // reached; it is refused rather than answered with no filter at all.
            (true, None) => Err(ScopeError::EmptyAllowList),
        }
    }
}

impl Alternative {
    /// The alternative that every one of `scopes` must hold for.
    fn all_of(scopes: Vec<ScopePattern>) -> Self {
        match <[ScopePattern; 1]>::try_from(scopes) {
            Ok([only]) => Self::Scope(only),
            Err(scopes) => Self::Conjunction(scopes),
        }
    }

    /// The scopes this alternative names, in order of appearance.
    fn scopes(&self) -> &[ScopePattern] {
        match self {
            Self::Scope(scope) => slice::from_ref(scope),
            Self::Conjunction(scopes) => scopes,
        }
    }
}

/// What remains of one conjunction under the restriction, as the conjunctions that replace it.
///
/// None when a scope of it overlaps nothing the policy allows, which is then recorded as denied
/// unless an earlier scope of the expression was.
fn narrow_conjunction(scopes: &[ScopePattern], allowed: &[ScopePattern], first_denied: &mut Option<ScopePattern>) -> Result<Vec<Alternative>, ScopeError> {
    // For each scope of the conjunction, the patterns that may stand in its place.
    let mut choices = Vec::with_capacity(scopes.len());

    for scope in scopes {
        match evaluate_scope_request(allowed, scope) {
            ScopeCoverage::Allowed => choices.push(vec![scope.clone()]),
            ScopeCoverage::Narrow(narrowed) => choices.push(narrowed),
            ScopeCoverage::Denied => {
                first_denied.get_or_insert_with(|| scope.clone());
                return Ok(Vec::new());
            }
        }
    }

    // Counted before anything is built, so an expansion past the bound allocates nothing.
    let count = choices.iter().try_fold(1_usize, |count, choice| count.checked_mul(choice.len()));
    if count.is_none_or(|count| count > MAX_DISTRIBUTED_CONJUNCTIONS) {
        return Err(ScopeError::ConjunctionTooBroad {
            limit: MAX_DISTRIBUTED_CONJUNCTIONS,
        });
    }

    let mut conjunctions = vec![Vec::with_capacity(scopes.len())];
    for choice in &choices {
        conjunctions = conjunctions
            .iter()
            .flat_map(|conjunction: &Vec<ScopePattern>| {
                choice.iter().map(move |scope| {
                    let mut extended = conjunction.clone();
                    extended.push(scope.clone());
                    extended
                })
            })
            .collect();
    }

    Ok(conjunctions.into_iter().map(Alternative::Conjunction).collect())
}

impl Display for ScopeExpression {
    /// Renders the expression back to `scopeQ` syntax.
    ///
    /// Only in the shapes clause 4.19 defines: a conjunction always inside its parentheses, and a
    /// disjunction only between alternatives. A broker that holds to the grammar refuses anything
    /// else, so a conjunction written bare, or a narrowed scope written as a bracketed disjunction
    /// inside one, would fail a request the restriction allows. A disjunction is always written `|`,
    /// whichever of its two spellings the caller used, and a scope holds no operator, so every scope
    /// written out is one scope to the broker too.
    ///
    /// The conjunctions come after the single scopes. The order of a disjunction means nothing, but
    /// Scorpio 6.0.1 fails with a 500 on whatever follows a closing parenthesis. Written last, one
    /// conjunction has nothing after it. Two cannot both be last, so Scorpio still fails on those: it
    /// takes them only bare, which the grammar does not allow and other brokers refuse.
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        let is_scope = |alternative: &&Alternative| matches!(alternative, Alternative::Scope(_));
        let scopes = self.alternatives.iter().filter(is_scope);
        let conjunctions = self.alternatives.iter().filter(|alternative| !is_scope(alternative));

        for (position, alternative) in scopes.chain(conjunctions).enumerate() {
            if position > 0 {
                formatter.write_str("|")?;
            }
            write!(formatter, "{alternative}")?;
        }

        Ok(())
    }
}

impl Display for Alternative {
    /// Renders one alternative, a conjunction in its parentheses.
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        match self {
            Self::Scope(scope) => formatter.write_str(scope.as_str()),
            Self::Conjunction(scopes) => {
                formatter.write_str("(")?;
                for (position, scope) in scopes.iter().enumerate() {
                    if position > 0 {
                        formatter.write_str(";")?;
                    }
                    formatter.write_str(scope.as_str())?;
                }
                formatter.write_str(")")
            }
        }
    }
}

/// A cursor over a `scopeQ` expression.
struct Parser<'source> {
    source: &'source str,
    offset: usize,
    /// How many scopes have been read so far.
    scopes: usize,
}

impl<'source> Parser<'source> {
    /// Starts a parse.
    const fn new(source: &'source str) -> Self {
        Self { source, offset: 0, scopes: 0 }
    }

    /// `alternative := "(" scope *( ";" scope ) ")" / scope`
    fn parse_alternative(&mut self) -> Result<Alternative, ScopeError> {
        if !self.eat('(') {
            return self.parse_scope().map(Alternative::Scope);
        }

        let mut scopes = vec![self.parse_scope()?];
        while self.eat(';') {
            scopes.push(self.parse_scope()?);
        }

        if self.eat(')') {
            return Ok(Alternative::all_of(scopes));
        }

        if self.peek().is_some_and(|next| OR_OPERATORS.contains(&next)) {
            return Err(self.error("a group holds scopes joined by ';' and no disjunction"));
        }

        Err(self.error("expected ';' or ')'"))
    }

    /// `scope := "/" segment ( "/" segment )*`
    fn parse_scope(&mut self) -> Result<ScopePattern, ScopeError> {
        // Reached only inside a group: an alternative opens its own bracket before asking for one.
        if self.peek() == Some('(') {
            return Err(self.error("groups do not nest"));
        }

        self.scopes += 1;
        if self.scopes > MAX_SCOPES {
            return Err(self.error("too many scopes"));
        }

        let rest = &self.source[self.offset..];
        let raw = &rest[..rest.find(SCOPE_TERMINATORS).unwrap_or(rest.len())];
        self.offset += raw.len();

        if raw.is_empty() {
            return Err(self.error("expected a scope path"));
        }

        // Validated here rather than carried as text: the same check the policy's own patterns
        // passed at load, so both sides of every comparison are known to be well formed.
        ScopePattern::new(raw).map_err(|error| ScopeError::MalformedScope {
            value: raw.to_owned(),
            reason: error.to_string(),
        })
    }

    /// Consumes a disjunction operator, in either spelling, if one is next.
    fn eat_disjunction(&mut self) -> bool {
        OR_OPERATORS.into_iter().any(|operator| self.eat(operator))
    }

    /// Fails unless the whole expression has been consumed.
    fn expect_end(&self) -> Result<(), ScopeError> {
        match self.peek() {
            None => Ok(()),
            // A broker that holds to the grammar refuses a bare conjunction, and one that does not
            // decides on its own how it binds against a disjunction.
            Some(';') => Err(self.error("a conjunction of scopes must be in parentheses")),
            Some(_) => Err(self.error("unexpected trailing input")),
        }
    }

    /// The next character, without consuming it.
    fn peek(&self) -> Option<char> {
        self.source[self.offset..].chars().next()
    }

    /// Consumes `expected` if it is next.
    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.offset += expected.len_utf8();
            return true;
        }

        false
    }

    /// Builds a parse failure that points at the current offset.
    fn error(&self, reason: &str) -> ScopeError {
        ScopeError::MalformedExpression {
            offset: self.offset,
            reason: reason.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn pattern(value: &str) -> ScopePattern {
        ScopePattern::new(value).expect("the test pattern should be well formed")
    }

    fn patterns(values: &[&str]) -> Vec<ScopePattern> {
        values.iter().map(|value| pattern(value)).collect()
    }

    fn parse(source: &str) -> ScopeExpression {
        ScopeExpression::parse(source).unwrap_or_else(|error| panic!("{source} should parse: {error}"))
    }

    fn narrowed(source: &str, allowed: &[&str]) -> String {
        parse(source).narrow(&patterns(allowed)).expect("it should narrow").to_string()
    }

    fn scope(value: &str) -> Alternative {
        Alternative::Scope(pattern(value))
    }

    fn conjunction(values: &[&str]) -> Alternative {
        Alternative::Conjunction(patterns(values))
    }

    fn expression(alternatives: Vec<Alternative>) -> ScopeExpression {
        ScopeExpression { alternatives }
    }

    fn assert_malformed(source: &str) {
        assert!(
            matches!(ScopeExpression::parse(source), Err(ScopeError::MalformedExpression { .. })),
            "{source:?} must be refused as a malformed expression"
        );
    }

    #[test]
    fn a_single_scope_is_one_alternative() {
        assert_eq!(parse("/Madrid/Gardens"), expression(vec![scope("/Madrid/Gardens")]));
    }

    #[test]
    fn a_conjunction_is_a_group_of_scopes() {
        assert_eq!(parse("(/A;/B)"), expression(vec![conjunction(&["/A", "/B"])]));
    }

    #[test]
    fn one_scope_in_parentheses_is_that_scope() {
        assert_eq!(parse("(/A)"), expression(vec![scope("/A")]));
        assert_eq!(parse("(/A)|/B").to_string(), "/A|/B");
        assert_eq!(narrowed("(/Madrid/#)", &["/Madrid/A", "/Madrid/B"]), "/Madrid/A|/Madrid/B");
    }

    #[test]
    fn a_conjunction_is_written_after_every_single_scope() {
        for (source, rendered) in [
            ("(/A;/B)|/C", "/C|(/A;/B)"),
            ("/C|(/A;/B)|/D", "/C|/D|(/A;/B)"),
            ("(/A;/B)|(/C)", "/C|(/A;/B)"),
            ("(/A;/B)|/C|(/D;/E)|/F", "/C|/F|(/A;/B)|(/D;/E)"),
        ] {
            assert_eq!(parse(source).to_string(), rendered, "{source}");
        }
        assert_eq!(
            narrowed("(/Madrid/A;/Madrid/B)|/Madrid/#", &["/Madrid/A", "/Madrid/B"]),
            "/Madrid/A|/Madrid/B|(/Madrid/A;/Madrid/B)"
        );
    }

    #[test]
    fn a_disjunction_lists_its_alternatives() {
        assert_eq!(
            parse("(/A;/B)|/C|(/D;/E;/F)"),
            expression(vec![conjunction(&["/A", "/B"]), scope("/C"), conjunction(&["/D", "/E", "/F"])])
        );
    }

    #[test]
    fn a_conjunction_outside_parentheses_is_refused() {
        // Clause 4.19 has no bare conjunction. A broker that holds to the grammar refuses one, and
        // one that does not decides for itself whether `/A;/B|/C` groups to the left or the right.
        for source in ["/A;/B", "/A;/B|/C", "/A|/B;/C", "(/A;/B);/C", "/A;(/B;/C)"] {
            assert_malformed(source);
        }
    }

    #[test]
    fn a_disjunction_inside_a_group_is_refused() {
        for source in ["(/A|/B)", "(/A,/B)", "(/A|/B);/C", "(/A;/B|/C)", "(/A;/B,/C)"] {
            assert_malformed(source);
        }
    }

    #[test]
    fn a_group_inside_a_group_is_refused() {
        for source in ["((/A))", "((/A;/B))", "(/A;(/B;/C))", "/A|((/B))"] {
            assert_malformed(source);
        }
    }

    #[test]
    fn a_scope_ending_in_a_hash_may_stand_in_a_group() {
        assert_eq!(parse("(/Madrid/#;/Berlin/A)"), expression(vec![conjunction(&["/Madrid/#", "/Berlin/A"])]));
    }

    #[test]
    fn an_and_is_not_rewritten_as_an_or() {
        // Splitting on `[',', ';']` and re-joining with `,` would turn "in both of these scopes" into
        // "in either of them", broadening the caller's own filter and returning entities they had not
        // asked for.
        assert_eq!(narrowed("(/Madrid/Gardens;/Madrid/Parks)", &["/Madrid/#"]), "(/Madrid/Gardens;/Madrid/Parks)");
    }

    #[test]
    fn rendering_round_trips_through_parsing() {
        for source in [
            "/A",
            "(/A;/B)",
            "/A|/B",
            "/C|(/A;/B)",
            "/C|(/A;/B)|(/D;/E)",
            "/Madrid/+/Parterre1",
            "/Madrid/#",
            "/#",
            "(/Madrid/#;/Berlin/A)",
        ] {
            assert_eq!(parse(source).to_string(), source, "{source} should render as it was written");
        }
    }

    #[test]
    fn a_malformed_expression_is_refused_rather_than_half_read() {
        // An expression Libra half-reads is one the broker reads whole.
        for source in ["", "()", "(/A", "(/A;", "(/A;)", "(;/A)", "/A|", "/A /B", "/A)", "(/A))", "(/A)/B", "(/A)(/B)"] {
            assert_malformed(source);
        }
        for source in ["Madrid", "/A//B", "/A/#/B", "(/A;Madrid)"] {
            assert!(
                matches!(ScopeExpression::parse(source), Err(ScopeError::MalformedScope { .. })),
                "{source:?} must be refused as a malformed scope"
            );
        }
    }

    #[test]
    fn deep_brackets_are_refused_rather_than_overflowing_the_stack() {
        // Nothing nests, so the parser stops at the second bracket whatever follows it.
        let nested = format!("{}/Madrid/A{}", "(".repeat(100_000), ")".repeat(100_000));

        assert!(matches!(
            ScopeExpression::parse(&nested),
            Err(ScopeError::MalformedExpression { offset: 1, .. })
        ));
    }

    #[test]
    fn a_long_expression_is_refused_past_the_bound() {
        assert!(ScopeExpression::parse(&vec!["/A"; MAX_SCOPES].join("|")).is_ok(), "the bound itself is allowed");
        assert_malformed(&vec!["/A"; MAX_SCOPES + 1].join("|"));
        assert_malformed(&vec!["/A"; 100_000].join("|"));
        assert_malformed(&format!("({})", vec!["/A"; 100_000].join(";")));
        assert_malformed(&vec!["(/A;/B)"; MAX_SCOPES].join(","));
    }

    #[test]
    fn a_long_expression_is_narrowed_and_written_back_whole() {
        // As a tree, the same expression was a chain as deep as it was long. As a list, narrowing
        // it, writing it and dropping it take the same stack at any length.
        let source = vec!["/Madrid/A"; MAX_SCOPES].join("|");

        assert_eq!(narrowed(&source, &["/Madrid/#"]), source);
    }

    #[test]
    fn a_scope_inside_the_restriction_is_kept_as_written() {
        assert_eq!(narrowed("/Madrid/Gardens/ParqueNorte", &["/Madrid/#"]), "/Madrid/Gardens/ParqueNorte");
    }

    #[test]
    fn a_scope_broader_than_the_restriction_becomes_the_overlap() {
        assert_eq!(
            narrowed("/Madrid/#", &["/Madrid/Gardens/#", "/Madrid/Parks/#"]),
            "/Madrid/Gardens/#|/Madrid/Parks/#"
        );
    }

    #[test]
    fn narrowing_a_scope_of_a_conjunction_distributes_the_conjunction() {
        // Written as `(/Madrid/Gardens/#|/Madrid/Parks/#);/Madrid/Gardens/Retiro`, the narrowed
        // filter would hold a disjunction inside a group, which the grammar has no place for.
        let output = narrowed("(/Madrid/#;/Madrid/Gardens/Retiro)", &["/Madrid/Gardens/#", "/Madrid/Parks/#"]);

        assert_eq!(output, "(/Madrid/Gardens/#;/Madrid/Gardens/Retiro)|(/Madrid/Parks/#;/Madrid/Gardens/Retiro)");
        assert_eq!(parse(&output).to_string(), output, "the narrowed expression must parse back to itself");
    }

    #[test]
    fn two_narrowed_scopes_of_a_conjunction_multiply() {
        assert_eq!(
            narrowed("(/Madrid/#;/Berlin/#)", &["/Madrid/A", "/Madrid/B", "/Berlin/C", "/Berlin/D"]),
            "(/Madrid/A;/Berlin/C)|(/Madrid/A;/Berlin/D)|(/Madrid/B;/Berlin/C)|(/Madrid/B;/Berlin/D)"
        );
    }

    #[test]
    fn a_conjunction_that_distributes_past_the_bound_is_refused() {
        // Six scopes narrowing to two patterns each make 64 conjunctions; a seventh makes 128.
        let allowed = patterns(&["/X/A", "/X/B"]);
        let within = format!("({})", ["/X/#"; 6].join(";"));
        let past = format!("({})", ["/X/#"; 7].join(";"));

        assert_eq!(
            parse(&within).narrow(&allowed).map(|narrowed| narrowed.alternatives.len()),
            Ok(MAX_DISTRIBUTED_CONJUNCTIONS)
        );
        assert_eq!(
            parse(&past).narrow(&allowed),
            Err(ScopeError::ConjunctionTooBroad {
                limit: MAX_DISTRIBUTED_CONJUNCTIONS
            })
        );
    }

    #[test]
    fn a_scope_that_overlaps_nothing_is_refused() {
        let refused = parse("/Barcelona/Port").narrow(&patterns(&["/Madrid/#"]));

        assert_eq!(
            refused,
            Err(ScopeError::ScopeDenied {
                scope: pattern("/Barcelona/Port")
            })
        );
    }

    #[test]
    fn a_disjunction_keeps_the_alternatives_the_restriction_covers() {
        assert_eq!(narrowed("/Madrid/#|/Berlin/#", &["/Madrid/#"]), "/Madrid/#");
        assert_eq!(narrowed("/Berlin/B|/Madrid/A|/Paris", &["/Madrid/#"]), "/Madrid/A");
        assert_eq!(narrowed("(/Madrid/A;/Berlin/B)|/Madrid/C", &["/Madrid/#"]), "/Madrid/C");
    }

    #[test]
    fn a_conjunction_with_a_denied_scope_is_refused_naming_it() {
        assert_eq!(
            parse("(/Madrid/#;/Berlin/#)").narrow(&patterns(&["/Madrid/#"])),
            Err(ScopeError::ScopeDenied { scope: pattern("/Berlin/#") })
        );
        assert_eq!(
            parse("/Paris|(/Madrid/A;/Berlin)").narrow(&patterns(&["/Madrid/#"])),
            Err(ScopeError::ScopeDenied { scope: pattern("/Paris") }),
            "the first denied scope is named"
        );
    }

    #[test]
    fn the_disjunction_of_a_restriction_is_the_restriction_itself() {
        assert_eq!(
            ScopeExpression::any_of(&patterns(&["/Madrid/#", "/Barcelona/#"])).map(|expression| expression.to_string()),
            Some("/Madrid/#|/Barcelona/#".to_owned())
        );
    }

    #[test]
    fn an_empty_restriction_has_no_expression_rather_than_an_empty_one() {
        // `scopeQ=` is read by brokers as no filter at all, so there must be no way to produce it.
        assert_eq!(ScopeExpression::any_of(&[]), None);
    }

    #[test]
    fn every_scope_in_the_expression_is_reachable() {
        assert_eq!(parse("/A|(/B;/C)").scopes(), vec![&pattern("/A"), &pattern("/B"), &pattern("/C")]);
    }

    #[test]
    fn a_comma_is_a_disjunction_as_a_bar_is() {
        // Clause 4.19: `orOp = %x7C / %x2C`. Read as one scope, `/Madrid/A,/#` lies inside
        // `/Madrid/#`; the broker reads `/Madrid/A` or `/#`.
        assert_eq!(parse("/Madrid/A,/#"), parse("/Madrid/A|/#"));
        assert_eq!(parse("/Madrid/A,/#").scopes(), vec![&pattern("/Madrid/A"), &pattern("/#")]);
        assert_eq!(parse("/A,/B|/C"), parse("/A|/B|/C"));
        assert_eq!(parse("(/A;/B),/C"), parse("(/A;/B)|/C"));
    }

    #[test]
    fn a_comma_disjunction_is_written_back_with_a_bar() {
        // Both spellings mean the same, so the rendering keeps one; every scope in it is one scope
        // to the broker.
        for (source, rendered) in [
            ("/A,/B", "/A|/B"),
            ("/A,/B|/C", "/A|/B|/C"),
            ("/A|/B,/C", "/A|/B|/C"),
            ("/Madrid/+,/Berlin/#", "/Madrid/+|/Berlin/#"),
            ("(/A;/B),(/C;/D)", "(/A;/B)|(/C;/D)"),
        ] {
            assert_eq!(parse(source).to_string(), rendered, "{source}");
            assert_eq!(parse(rendered), parse(source), "{rendered} must read back as {source}");
        }
    }

    #[test]
    fn a_comma_disjunction_is_judged_side_by_side() {
        // The side the restriction covers is kept, a broader side is narrowed, and a side outside
        // it is dropped: never one scope that happens to start inside the restriction.
        assert_eq!(narrowed("/Madrid/A,/#", &["/Madrid/#"]), "/Madrid/A|/Madrid/#");
        assert_eq!(narrowed("/Madrid/A,/Secret/#", &["/Madrid/#"]), "/Madrid/A");
        assert_eq!(narrowed("/Secret/#,/Madrid/A", &["/Madrid/#"]), "/Madrid/A");
        assert_eq!(narrowed("/Madrid/A,/Madrid/B", &["/Madrid/#"]), "/Madrid/A|/Madrid/B");
        assert_eq!(
            parse("/Secret/#,/Berlin/#").narrow(&patterns(&["/Madrid/#"])),
            Err(ScopeError::ScopeDenied { scope: pattern("/Secret/#") })
        );
        assert_eq!(
            parse("(/Madrid/A;/Secret/B),/Berlin/C").narrow(&patterns(&["/Madrid/#"])),
            Err(ScopeError::ScopeDenied { scope: pattern("/Secret/B") })
        );
    }

    #[test]
    fn a_comma_out_of_place_is_refused() {
        for source in [",", "/A,", ",/A", "/A,,/B", "/A,;/B", "(/A,)", "/A, /B", "/A ,/B"] {
            assert!(ScopeExpression::parse(source).is_err(), "{source:?} must not parse");
        }
    }

    #[test]
    fn a_scope_outside_the_scope_grammar_is_refused_rather_than_read_as_text() {
        // A percent sign, a wildcard inside a level, and other characters outside the scope grammar:
        // each is refused as a malformed scope rather than read as text.
        for source in [
            "/Madrid/A%2C/%23",
            "/Madrid/A%7C/Secret",
            "/Madrid/A.B",
            "/Madrid/A#",
            "/Madrid/A+",
            "/Madrid/A:B",
            "/Madrid/A!B",
        ] {
            assert!(
                matches!(ScopeExpression::parse(source), Err(ScopeError::MalformedScope { .. })),
                "{source:?} must be refused as a malformed scope"
            );
        }
    }

    #[test]
    fn a_scope_q_holding_a_control_character_is_refused_without_repeating_it_raw() {
        for forged in ["/\u{0}/#", "/Madrid\u{1b}[2J", "/Madrid|/Ba\u{7f}rcelona", "(/Madrid;/\u{1b}[2J)"] {
            let refused = ScopeExpression::parse(forged).unwrap_err().to_string();

            assert!(!refused.chars().any(char::is_control), "{forged:?}: {refused:?}");
        }
    }
}
