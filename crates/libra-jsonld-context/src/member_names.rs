//! Which name each member of a request body must be written under.
//!
//! Libra reads a request body by its member names. A scope restriction reads `scope` and `scopeQ`,
//! an entity type restriction reads `entities`, an attribute restriction reads `q`, and every other
//! check below the context layer reads the members it judges the same way. A broker reads the same
//! body as JSON-LD, by what each name means under the request's context (NGSI-LD clause 6.3.5). The
//! two readings agree only while every member NGSI-LD defines is written under its own term.
//!
//! JSON-LD gives a body other names for one member: the compact IRI `ngsi-ld:scope`, the full IRI,
//! and any term the caller's context maps onto that IRI. Expansion reads each of them as the one
//! member and gathers the values of all of them, so `"scope": "/Madrid/A"` beside
//! `"ngsi-ld:scope": "/Secret/X"` is one `scope` holding both values to the broker, and the half
//! Libra judged is all it judged. Keywords move members too: `@nest` folds an object's members into
//! the object around it, `@reverse` and a reverse term make a member say something about another
//! node, and `@graph` and `@included` carry nodes of their own.
//!
//! Values have other spellings as well. A value object `{"@value": "secret==1"}`, a list object and
//! a set object each expand to the values they wrap, so `"q": {"@value": "secret==1"}` is the filter
//! `secret==1` to a broker. Libra reads a `q`, a `scopeQ` or a `scope` as the string or the array
//! NGSI-LD writes it as. Scorpio 6.0.1 stores the value object's filter on a subscription.
//!
//! So a body is refused before any layer reads it when a member of any of its objects:
//! - means a member the core context defines, under any name but that member's term;
//! - means the same as another member of the same object;
//! - is a keyword NGSI-LD gives a request body no use for, or a reverse term;
//! - wraps a value in a value, list or set object anywhere but inside an attribute's value, where
//!   NGSI-LD writes a typed value such as `{"@type": "DateTime", "@value": "..."}`;
//! - reads as one IRI under JSON-LD 1.1 and another under JSON-LD 1.0.
//!
//! `@id` and `@type` are accepted in place of `id` and `type`, as NGSI-LD clause 4.4 allows, and so
//! is a caller's alias of either. They name the node and its types rather than a member NGSI-LD
//! defines, and which of them carries a type is for the reader of types to settle. `@language`, `@direction`, `@index` and `@none` move no member and are
//! accepted too. A value read as a JSON literal is JSON rather than JSON-LD, and nothing in it is
//! read.

use jsonld::syntax::Keyword;
use jstrict::{Object, Value};
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::{Meaning, ResolvedContext},
};
use std::collections::{HashMap, hash_map::Entry};
use thiserror::Error;

/// The keywords a member of a request body may be: the ones that say what a node or a value is, and
/// move no member anywhere else. Three of them only inside an attribute's value
/// ([`DATA_KEYWORDS`]).
const ACCEPTED_KEYWORDS: [Keyword; 9] = [
    Keyword::Id,
    Keyword::Type,
    Keyword::Value,
    Keyword::Language,
    Keyword::Direction,
    Keyword::Index,
    Keyword::List,
    Keyword::Set,
    Keyword::None,
];

/// The keywords that wrap a value, which a request body may write only inside an attribute's value.
const DATA_KEYWORDS: [Keyword; 3] = [Keyword::Value, Keyword::List, Keyword::Set];

/// The members of an attribute that hold its value as data: whatever is below them is the caller's
/// data rather than NGSI-LD structure (NGSI-LD clauses 4.5.2 and 4.5.21).
const DATA_MEMBERS: [&str; 2] = ["value", "valueList"];

/// A member of a request body that a broker could read as another member than Libra does.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemberError {
    /// The member means a member the core context defines, under another name.
    #[error("the member '{member}' means the NGSI-LD member '{term}', so it must be written as '{term}'")]
    Aliased {
        /// The member's name, as the body writes it.
        member: Term,
        /// The core context's term for what it means.
        term: Term,
    },

    /// Two members of one object mean the same member.
    #[error("the members '{first}' and '{second}' mean the same member, which a broker reads as one")]
    Repeated {
        /// The first of the two, as the body writes it.
        first: Term,
        /// The second.
        second: Term,
    },

    /// The member is a keyword NGSI-LD gives a request body no use for.
    #[error("the member '{member}' is the JSON-LD keyword {keyword}, which a request body may not use")]
    Keyword {
        /// The member's name, as the body writes it.
        member: Term,
        /// The keyword it means.
        keyword: &'static str,
    },

    /// The member wraps a value outside an attribute's value.
    #[error("the member '{member}' is the JSON-LD keyword {keyword}, which a request body may use only inside an attribute's value")]
    Wrapped {
        /// The member's name, as the body writes it.
        member: Term,
        /// The keyword it means.
        keyword: &'static str,
    },

    /// The member is a reverse property, which says something about other nodes than its own.
    #[error("the member '{member}' is a reverse property, which a request body may not use")]
    Reverse {
        /// The member's name, as the body writes it.
        member: Term,
    },

    /// The member's name reads as different IRIs under JSON-LD 1.0 and 1.1.
    #[error("the member '{member}' reads as one IRI under JSON-LD 1.1 and another under JSON-LD 1.0")]
    Ambiguous {
        /// The member's name, as the body writes it.
        member: Term,
    },
}

/// The terms the core context defines, by the IRI each one means.
///
/// No two core terms mean one IRI, so each IRI has exactly one name a body may write it under.
#[derive(Debug, Clone)]
pub struct CoreMembers(HashMap<ExpandedIri, Term>);

impl CoreMembers {
    /// The members `core`, the core context on its own, defines.
    #[must_use]
    pub fn of(core: &ResolvedContext) -> Self {
        Self(core.defined_terms().filter_map(|term| Some((core.expand(&term)?, term))).collect())
    }

    /// The core term that means `iri`, if one does.
    fn term_for(&self, iri: &ExpandedIri) -> Option<&Term> {
        self.0.get(iri)
    }
}

/// Where in the body a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The body itself, or an element of a batch: the request's `@context` may be here.
    Top,
    /// NGSI-LD structure below the top.
    Inside,
    /// Inside an attribute's value, which is the caller's data.
    Data,
}

impl Place {
    /// Where the values of an object's members are, for an object here.
    const fn below(self) -> Self {
        match self {
            Self::Top | Self::Inside => Self::Inside,
            Self::Data => Self::Data,
        }
    }
}

/// Refuses a body that writes a member under a name a broker could read as another member than
/// Libra does.
///
/// Every object of the body is read, at every depth, except what JSON-LD keeps as a literal. An
/// `@context` is accepted only where the request's context is read from, the body itself and each
/// element of a batch; the context layer refuses one anywhere else before this runs.
///
/// # Errors
///
/// Returns the [`MemberError`] naming the first such member.
pub fn refuse_misread_members(document: &Value, context: &ResolvedContext, core: &CoreMembers) -> Result<(), MemberError> {
    let mut pending: Vec<(&Value, Place)> = match document {
        Value::Array(elements) => elements.iter().map(|element| (element, Place::Top)).collect(),
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => vec![(document, Place::Top)],
    };

    while let Some((value, place)) = pending.pop() {
        match value {
            Value::Object(object) => pending.extend(read_members(object, place, context, core)?),
            Value::Array(items) => pending.extend(items.iter().map(|item| (item, place.below()))),
            Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    Ok(())
}

/// Judges the names of one object's members, and returns the values a JSON-LD processor reads on
/// into, with where each one is.
fn read_members<'object>(
    object: &'object Object,
    place: Place,
    context: &ResolvedContext,
    core: &CoreMembers,
) -> Result<Vec<(&'object Value, Place)>, MemberError> {
    let mut meanings: HashMap<Meaning, Term> = HashMap::with_capacity(object.len());
    let mut values = Vec::with_capacity(object.len());

    for entry in object {
        let member = Term::new(entry.key.as_str());
        let meaning = context.meaning(&member);
        let mut below = place.below();

        match &meaning {
            Meaning::Ambiguous => return Err(MemberError::Ambiguous { member }),
            // No member NGSI-LD defines, and nothing a processor reads a value of.
            Meaning::Nothing => continue,
            // The request's context, which the layer has already resolved.
            Meaning::Keyword(Keyword::Context) if place == Place::Top => continue,
            Meaning::Keyword(keyword) if !ACCEPTED_KEYWORDS.contains(keyword) => {
                return Err(MemberError::Keyword {
                    member,
                    keyword: keyword.into_str(),
                });
            }
            Meaning::Keyword(keyword) if DATA_KEYWORDS.contains(keyword) && place != Place::Data => {
                return Err(MemberError::Wrapped {
                    member,
                    keyword: keyword.into_str(),
                });
            }
            Meaning::Keyword(_) => {}
            Meaning::Iri(iri) => {
                let term = core.term_for(iri);
                if let Some(term) = term.filter(|term| **term != member) {
                    // Cloned because the error owns the term and the index keeps its own.
                    return Err(MemberError::Aliased { member, term: term.clone() });
                }
                if context.reverses(&member) {
                    return Err(MemberError::Reverse { member });
                }
                if term.is_some_and(|term| DATA_MEMBERS.contains(&term.as_str())) {
                    below = Place::Data;
                }
            }
        }

        // A JSON literal is kept as written, and so is the literal of a value object.
        let literal = meaning == Meaning::Keyword(Keyword::Value) || context.takes_json_literal(&member);

        match meanings.entry(meaning) {
            Entry::Occupied(first) => {
                return Err(MemberError::Repeated {
                    // Cloned because the error owns both names and the map keeps the first.
                    first: first.get().clone(),
                    second: member,
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(member);
            }
        }

        if !literal {
            values.push((&entry.value, below));
        }
    }

    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::{ContextResolver, RequestContext};
    use futures::executor::block_on;
    use jstrict::{Parse, json};
    use libra_config::jsonld::JsonLd;
    use pretty_assertions::assert_eq;

    fn resolver() -> ContextResolver {
        ContextResolver::new(&JsonLd::default()).expect("the resolver builds")
    }

    /// The core context alone, which a request carrying no context is read under.
    fn core() -> ResolvedContext {
        resolver().core().clone()
    }

    /// The context of a request whose body carries `definitions`, as the resolver composes it: the
    /// caller's definitions first and the core context last, so the core definitions win.
    fn with_core(definitions: &str) -> ResolvedContext {
        let (caller, _) = Value::parse_str(definitions).expect("the test context parses");
        let request = RequestContext {
            content_type: Some("application/ld+json"),
            body_context: Some(&caller),
            link_headers: &[],
        };

        // An inline context loads nothing, so every future is already complete.
        block_on(resolver().resolve(&request)).expect("the request context resolves")
    }

    fn refusal(document: &Value, context: &ResolvedContext) -> Result<(), MemberError> {
        refuse_misread_members(document, context, &CoreMembers::of(&core()))
    }

    fn term(name: &str) -> Term {
        Term::new(name)
    }

    #[test]
    fn no_two_core_terms_mean_one_iri() {
        let core = core();
        let terms = core.defined_terms().filter(|term| core.expand(term).is_some()).count();

        assert_eq!(CoreMembers::of(&core).0.len(), terms);
    }

    #[test]
    fn a_body_written_in_core_terms_is_accepted() {
        let entity = json!({
            "@context": "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld",
            "id": "urn:ngsi-ld:Garden:g1",
            "type": "Garden",
            "scope": "/Madrid/A",
            "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] } },
            "speed": { "type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z", "unitCode": "KMH" },
            "name": { "type": "LanguageProperty", "languageMap": { "en": "a", "@none": "b" } }
        });

        assert_eq!(refusal(&entity, &core()), Ok(()));
    }

    #[test]
    fn a_core_member_under_another_name_is_refused_with_or_without_its_term_beside_it() {
        let caller = with_core(r#"{ "ents": "https://uri.etsi.org/ngsi-ld/entities", "where": "https://uri.etsi.org/ngsi-ld/scope" }"#);
        let cases = [
            (
                json!({ "type": "Garden", "scope": "/Madrid/A", "ngsi-ld:scope": "/Secret/X" }),
                "ngsi-ld:scope",
                "scope",
            ),
            (
                json!({ "type": "Garden", "https://uri.etsi.org/ngsi-ld/scope": "/Secret/X" }),
                "https://uri.etsi.org/ngsi-ld/scope",
                "scope",
            ),
            (json!({ "type": "Garden", "where": "/Secret/X" }), "where", "scope"),
            (
                json!({ "type": "Subscription", "entities": [{ "type": "Garden" }], "ents": [{ "type": "Vault" }] }),
                "ents",
                "entities",
            ),
            (json!({ "type": "Subscription", "ngsi-ld:q": "secret==1" }), "ngsi-ld:q", "q"),
        ];

        for (document, member, core_term) in cases {
            assert_eq!(
                refusal(&document, &caller),
                Err(MemberError::Aliased {
                    member: term(member),
                    term: term(core_term)
                }),
                "{member}"
            );
        }
    }

    #[test]
    fn an_alias_is_refused_at_any_depth_and_in_every_element_of_a_batch() {
        let deep = [
            json!({ "type": "Subscription", "notification": { "endpoint": { "uri": "http://sink.test" }, "ngsi-ld:format": "normalized" } }),
            json!({ "information": [{ "entities": [{ "type": "Garden" }], "ngsi-ld:propertyNames": ["secret"] }] }),
            json!({ "type": "Garden", "speed": { "type": "Property", "value": 1, "ngsi-ld:observedAt": "2026-01-01T00:00:00Z" } }),
            json!([{ "id": "urn:a", "type": "Garden" }, { "id": "urn:b", "type": "Garden", "ngsi-ld:scope": "/Secret/X" }]),
        ];

        for document in deep {
            assert!(matches!(refusal(&document, &core()), Err(MemberError::Aliased { .. })), "{document:?}");
        }
    }

    #[test]
    fn the_core_namespace_over_http_names_the_core_member_too() {
        let document = json!({ "type": "Garden", "http://uri.etsi.org/ngsi-ld/scope": "/Secret/X" });

        assert_eq!(
            refusal(&document, &core()),
            Err(MemberError::Aliased {
                member: term("http://uri.etsi.org/ngsi-ld/scope"),
                term: term("scope")
            })
        );
    }

    #[test]
    fn two_names_for_one_member_of_the_callers_are_refused() {
        let caller = with_core(r#"{ "speed": "https://example.test/speed", "ex": "https://example.test/" }"#);
        let document = json!({ "type": "Garden", "speed": { "type": "Property", "value": 1 }, "ex:speed": { "type": "Property", "value": 2 } });

        assert_eq!(
            refusal(&document, &caller),
            Err(MemberError::Repeated {
                first: term("speed"),
                second: term("ex:speed")
            })
        );
    }

    #[test]
    fn the_type_keyword_beside_its_alias_is_one_member_named_twice() {
        for document in [
            json!({ "id": "urn:a", "type": "Garden", "@type": "Vault" }),
            json!({ "id": "urn:a", "@id": "urn:b", "type": "Garden" }),
        ] {
            assert!(matches!(refusal(&document, &core()), Err(MemberError::Repeated { .. })), "{document:?}");
        }
    }

    #[test]
    fn the_keywords_of_a_node_and_of_a_value_are_accepted_alone() {
        let caller = with_core(r#"{ "kind": "@type" }"#);
        let documents = [
            json!({ "@id": "urn:a", "@type": "Garden" }),
            json!({ "id": "urn:a", "kind": "Garden" }),
            json!({ "id": "urn:a", "type": "Garden", "seen": { "type": "Property", "value": { "@type": "DateTime", "@value": "2026-01-01T00:00:00Z" } } }),
            json!({ "id": "urn:a", "type": "Garden", "tags": { "type": "Property", "value": { "@list": ["a", "b"] } } }),
            json!({ "id": "urn:a", "type": "Garden", "label": { "type": "Property", "value": { "@value": "a", "@language": "en", "@direction": "ltr" } } }),
        ];

        for document in documents {
            assert_eq!(refusal(&document, &caller), Ok(()), "{document:?}");
        }
    }

    #[test]
    fn a_wrapped_value_outside_an_attributes_value_is_refused() {
        let caller = with_core(r#"{ "v": "@value" }"#);
        let cases = [
            (json!({ "type": "Subscription", "q": { "@value": "secret==1" } }), "@value", "@value"),
            (json!({ "type": "Subscription", "q": { "v": "secret==1" } }), "v", "@value"),
            (
                json!({ "type": "Garden", "scope": ["/Madrid/A", { "@value": "/Secret/X" }] }),
                "@value",
                "@value",
            ),
            (
                json!({ "type": "Subscription", "watchedAttributes": { "@list": ["secret"] } }),
                "@list",
                "@list",
            ),
            (json!({ "type": "Subscription", "entities": { "@set": [{ "type": "Vault" }] } }), "@set", "@set"),
            (
                json!({ "type": "Garden", "speed": { "type": "Property", "value": 1, "observedAt": { "@value": "2026-01-01T00:00:00Z" } } }),
                "@value",
                "@value",
            ),
        ];

        for (document, member, keyword) in cases {
            assert_eq!(
                refusal(&document, &caller),
                Err(MemberError::Wrapped { member: term(member), keyword }),
                "{document:?}"
            );
        }
    }

    #[test]
    fn a_wrapped_value_at_any_depth_of_an_attributes_value_is_data() {
        let document = json!({
            "id": "urn:a",
            "type": "Garden",
            "readings": { "type": "Property", "value": { "last": { "@type": "DateTime", "@value": "2026-01-01T00:00:00Z" }, "all": { "@set": [1, 2] } } },
            "steps": { "type": "ListProperty", "valueList": [{ "@value": 1 }, { "@list": [2, 3] }] }
        });

        assert_eq!(refusal(&document, &core()), Ok(()));
    }

    #[test]
    fn a_keyword_that_moves_members_is_refused_however_it_is_spelled() {
        let caller = with_core(r#"{ "inside": "@nest", "nodes": "@graph" }"#);
        let cases = [
            (
                json!({ "type": "Garden", "scope": "/Madrid/A", "@nest": { "scope": "/Secret/X" } }),
                "@nest",
                "@nest",
            ),
            (json!({ "type": "Garden", "inside": { "scope": "/Secret/X" } }), "inside", "@nest"),
            (json!({ "@graph": [{ "id": "urn:a", "type": "Vault" }] }), "@graph", "@graph"),
            (json!({ "type": "Garden", "nodes": [] }), "nodes", "@graph"),
            (
                json!({ "id": "urn:a", "type": "Garden", "@included": [{ "id": "urn:b", "type": "Vault" }] }),
                "@included",
                "@included",
            ),
            (
                json!({ "id": "urn:a", "type": "Garden", "@reverse": { "https://example.test/owns": { "id": "urn:b" } } }),
                "@reverse",
                "@reverse",
            ),
        ];

        for (document, member, keyword) in cases {
            assert_eq!(
                refusal(&document, &caller),
                Err(MemberError::Keyword { member: term(member), keyword }),
                "{member}"
            );
        }
    }

    #[test]
    fn an_at_context_below_the_top_is_refused() {
        let document = json!({ "type": "Garden", "speed": { "@context": { "value": "https://example.test/v" }, "type": "Property", "value": 1 } });

        assert_eq!(
            refusal(&document, &core()),
            Err(MemberError::Keyword {
                member: term("@context"),
                keyword: "@context"
            })
        );
    }

    #[test]
    fn a_reverse_term_is_refused() {
        let caller = with_core(r#"{ "ownedBy": { "@reverse": "https://example.test/owns" } }"#);
        let document = json!({ "id": "urn:a", "type": "Garden", "ownedBy": { "id": "urn:b" } });

        assert_eq!(refusal(&document, &caller), Err(MemberError::Reverse { member: term("ownedBy") }));
    }

    #[test]
    fn a_name_the_two_json_ld_versions_read_apart_is_refused() {
        // JSON-LD 1.0 reads `sc:ope` as the core `scope`, JSON-LD 1.1 as an IRI of its own.
        let caller = with_core(r#"{ "sc": "https://uri.etsi.org/ngsi-ld/sc" }"#);
        let document = json!({ "type": "Garden", "sc:ope": "/Secret/X" });

        assert_eq!(refusal(&document, &caller), Err(MemberError::Ambiguous { member: term("sc:ope") }));
    }

    #[test]
    fn nothing_in_a_json_literal_is_read() {
        let document = json!({
            "id": "urn:a",
            "type": "Garden",
            "raw": { "type": "JsonProperty", "json": { "@nest": 1, "scope": "a", "ngsi-ld:scope": "b", "id": 1, "@id": 2 } },
            "typed": { "type": "Property", "value": { "@type": "@json", "@value": { "@graph": [] } } }
        });

        assert_eq!(refusal(&document, &core()), Ok(()));
    }

    #[test]
    fn a_name_no_processor_reads_as_a_member_is_left_alone() {
        let caller = with_core(r#"{ "gone": null }"#);
        let document = json!({ "type": "Garden", "gone": { "@nest": 1 }, "@unknown": { "@graph": [] } });

        assert_eq!(refusal(&document, &caller), Ok(()));
    }

    #[test]
    fn the_same_member_in_two_objects_is_not_a_repetition() {
        let document = json!([{ "id": "urn:a", "type": "Garden", "scope": "/Madrid/A" }, { "id": "urn:b", "type": "Garden", "scope": "/Madrid/B" }]);

        assert_eq!(refusal(&document, &core()), Ok(()));
    }
}
