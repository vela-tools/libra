//! Turning the `options` and `format` query parameters into one typed selection.
//!
//! NGSI-LD names the response shape twice: with tokens inside `options`, and, since version
//! 1.8, with a `format` parameter of its own. A request may carry both, and nothing stops it
//! carrying two tokens that disagree. This module refuses every disagreement rather than resolving
//! it, because there is no reading that is right: brokers differ, and the one Libra picked would
//! be the shape Libra then reasoned about while the broker sent another.
//!
//! The same holds for a token this module does not know. `options` is a list the broker reads on
//! its own terms, and a token Libra cannot place might be one the broker reads as a
//! representation: a synonym, an extension, a later version's addition. So a token is either one
//! ETSI GS CIM 009 defines, or the selection is not decided at all. Reading a stranger as "no
//! representation" would be a claim that the answer is normalized, made about a request that may
//! have asked for something else.

use crate::{
    accept::MediaType,
    error::RepresentationError,
    representation::{Representation, SystemAttributes, TemporalRepresentation},
};

/// What the caller asked a response to look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RepresentationSelection {
    representation: Representation,
    system_attributes: SystemAttributes,
    temporal: TemporalRepresentation,
}

impl RepresentationSelection {
    /// Builds a selection directly, for callers that already know every part of it.
    #[must_use]
    pub const fn new(representation: Representation, system_attributes: SystemAttributes, temporal: TemporalRepresentation) -> Self {
        Self {
            representation,
            system_attributes,
            temporal,
        }
    }

    /// The shape entities are rendered in.
    #[must_use]
    pub const fn representation(self) -> Representation {
        self.representation
    }

    /// Whether `createdAt` and `modifiedAt` are included.
    #[must_use]
    pub const fn system_attributes(self) -> SystemAttributes {
        self.system_attributes
    }

    /// Which temporal representation a temporal read is answered in.
    #[must_use]
    pub const fn temporal(self) -> TemporalRepresentation {
        self.temporal
    }

    /// Reads the `options` and `format` query parameters.
    ///
    /// Both are taken already percent-decoded, as `libra-ngsi-ld-query` hands them over. The
    /// `options` tokens the specification defines for a write (`noOverwrite`, `update` and
    /// `replace`, which select what a write does rather than what an answer looks like) are passed
    /// over, so a batch upsert is not broken by a parameter it is entitled to send. Any other token
    /// must be one the specification defines for a representation.
    ///
    /// # Errors
    ///
    /// Returns [`RepresentationError::ContradictoryOptions`] when `options` names two different
    /// representations, [`RepresentationError::ContradictoryFormat`] when `options` and `format`
    /// disagree, [`RepresentationError::ContradictoryTemporalOptions`] when `options` names both
    /// temporal formats, [`RepresentationError::ContradictoryTemporalFormat`] when `options` and
    /// `format` name different temporal formats, [`RepresentationError::MisspelledOption`] when a
    /// token differs from a known one only in case, [`RepresentationError::UnrecognisedOption`]
    /// when a token is not one the specification defines, and
    /// [`RepresentationError::UnknownFormat`] when `format` is not a representation at all.
    pub fn parse(options: Option<&str>, format: Option<&str>) -> Result<Self, RepresentationError> {
        let mut from_options: Option<Representation> = None;
        let mut temporal_from_options: Option<TemporalRepresentation> = None;
        let mut system_attributes = SystemAttributes::Omitted;

        for token in options.unwrap_or_default().split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }

            match classify(token)? {
                // `options=keyValues,concise` is the case this refusal exists for. `keyValues` and
                // `simplified` together are one representation named twice, not a disagreement.
                OptionToken::Shape(shape) => match from_options {
                    Some(already) if already != shape => {
                        return Err(RepresentationError::ContradictoryOptions { first: already, second: shape });
                    }
                    Some(_) | None => from_options = Some(shape),
                },
                // Clause 6.3.12: "Only one of the two keywords can be present".
                OptionToken::Temporal(temporal) => match temporal_from_options {
                    Some(already) if already != temporal => {
                        return Err(RepresentationError::ContradictoryTemporalOptions {
                            first: already,
                            second: temporal,
                        });
                    }
                    Some(_) | None => temporal_from_options = Some(temporal),
                },
                OptionToken::SysAttrs => system_attributes = SystemAttributes::Included,
                OptionToken::WriteMode => {}
            }
        }

        // `format` takes exactly one value, and only a representation (clauses 6.3.7 and 6.3.12):
        // `format=sysAttrs` is no more a format than `format=pretty` is.
        let format = format.map(str::trim).filter(|value| !value.is_empty());
        let (from_format, temporal_from_format) = match format {
            None => (None, None),
            Some(value) => match defined_token(value) {
                Some(OptionToken::Shape(shape)) => (Some(shape), None),
                Some(OptionToken::Temporal(temporal)) => (None, Some(temporal)),
                Some(OptionToken::SysAttrs | OptionToken::WriteMode) | None => {
                    return Err(RepresentationError::UnknownFormat { format: value.to_owned() });
                }
            },
        };

        let representation = match (from_options, from_format) {
            (Some(from_options), Some(from_format)) => {
                if from_options != from_format {
                    return Err(RepresentationError::ContradictoryFormat {
                        options: from_options,
                        format: from_format,
                    });
                }

                from_options
            }
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => Representation::default(),
        };

        // Clause 6.3.12 says the value of `format` "shall take precedence" over `options`. Brokers
        // do not all apply that: `format=temporalValues&options=aggregatedValues` is answered with
        // instants by one and with aggregates by another. A precedence Libra applied would be a
        // reading the broker behind it might not share, so a disagreement is refused instead, as
        // it is for the entity shape.
        let temporal = match (temporal_from_options, temporal_from_format) {
            (Some(from_options), Some(from_format)) => {
                if from_options != from_format {
                    return Err(RepresentationError::ContradictoryTemporalFormat {
                        options: from_options,
                        format: from_format,
                    });
                }

                from_options
            }
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => TemporalRepresentation::default(),
        };

        Ok(Self {
            representation,
            system_attributes,
            temporal,
        })
    }
}

/// Everything about a response that is decided before the broker answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ResponseRepresentation {
    selection: RepresentationSelection,
    media_type: MediaType,
}

impl ResponseRepresentation {
    /// Builds one from an already decided selection and media type.
    #[must_use]
    pub const fn new(selection: RepresentationSelection, media_type: MediaType) -> Self {
        Self { selection, media_type }
    }

    /// Reads the whole decision out of a request.
    ///
    /// # Errors
    ///
    /// Returns whatever [`RepresentationSelection::parse`] and
    /// [`MediaType::negotiate`] return.
    pub fn parse(accept: Option<&str>, options: Option<&str>, format: Option<&str>) -> Result<Self, RepresentationError> {
        Ok(Self {
            selection: RepresentationSelection::parse(options, format)?,
            media_type: MediaType::negotiate(accept)?,
        })
    }

    /// The shape entities are rendered in.
    #[must_use]
    pub const fn representation(self) -> Representation {
        self.selection.representation()
    }

    /// Whether `createdAt` and `modifiedAt` are included.
    #[must_use]
    pub const fn system_attributes(self) -> SystemAttributes {
        self.selection.system_attributes()
    }

    /// Which temporal representation a temporal read is answered in.
    #[must_use]
    pub const fn temporal(self) -> TemporalRepresentation {
        self.selection.temporal()
    }

    /// The negotiated media type.
    #[must_use]
    pub const fn media_type(self) -> MediaType {
        self.media_type
    }

    /// The selection on its own.
    #[must_use]
    pub const fn selection(self) -> RepresentationSelection {
        self.selection
    }

    /// Whether the response body will carry its own `@context`.
    ///
    /// Read this before rewriting a body: with `application/json` the context is in a `Link`
    /// header, and adding an `@context` member to that body would produce something the broker
    /// never sent.
    #[must_use]
    pub const fn carries_inline_context(self) -> bool {
        self.media_type.carries_inline_context()
    }
}

/// What one `options` or `format` token means to this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionToken {
    /// An entity representation (clause 6.3.7).
    Shape(Representation),
    /// A temporal representation (clause 6.3.12).
    Temporal(TemporalRepresentation),
    /// `sysAttrs` (clause 6.3.11).
    SysAttrs,
    /// A token that selects what a write does, and never what an answer looks like.
    WriteMode,
}

/// Every `options` token ETSI GS CIM 009 v1.9.1 defines, and what each one selects.
///
/// The list is closed on purpose. A token missing from it is not taken to select nothing: it makes
/// the selection undecidable (see [`classify`]), so adding a representation the specification
/// defines is a matter of adding it here, and forgetting to cannot hand the broker a shape Libra
/// did not judge.
const DEFINED_TOKENS: [(&str, OptionToken); 10] = [
    // Clause 6.3.7: `simplified`, "or its synonym `keyValues`", in `format` and `options` alike.
    ("normalized", OptionToken::Shape(Representation::Normalized)),
    ("concise", OptionToken::Shape(Representation::Concise)),
    ("simplified", OptionToken::Shape(Representation::Simplified)),
    ("keyValues", OptionToken::Shape(Representation::Simplified)),
    // Clause 6.3.12.
    ("temporalValues", OptionToken::Temporal(TemporalRepresentation::Simplified)),
    ("aggregatedValues", OptionToken::Temporal(TemporalRepresentation::Aggregated)),
    // Clause 6.3.11.
    (SystemAttributes::TOKEN, OptionToken::SysAttrs),
    // Clauses 6.6.3.1 and 6.16.3.1 (`noOverwrite`) and 6.15.3.1 (`update`, `replace`).
    ("noOverwrite", OptionToken::WriteMode),
    ("update", OptionToken::WriteMode),
    ("replace", OptionToken::WriteMode),
];

/// What a token means, if the specification defines it exactly as written.
fn defined_token(token: &str) -> Option<OptionToken> {
    DEFINED_TOKENS.iter().find_map(|&(defined, meaning)| (defined == token).then_some(meaning))
}

/// Classifies one `options` token.
///
/// A token that matches a defined one only when case is ignored is refused rather than passed
/// over. Brokers compare these tokens exactly, so `keyvalues` selects nothing at the broker;
/// passing it over here would leave Libra and the broker agreeing, but a later correction of the
/// spelling would silently change the response shape. Refusing tells the caller which of the two
/// they meant.
///
/// Any other token the specification does not define is refused too. Clause 6.3.20 has a broker
/// answer such a token with an error, but nothing obliges one to, and a broker that accepts it may
/// read it as a representation. Passing it over would have Libra judge the request as normalized
/// while the broker renders whatever the token means to it, so the selection is left undecided and
/// everything that depends on it declines to act.
fn classify(token: &str) -> Result<OptionToken, RepresentationError> {
    if let Some(meaning) = defined_token(token) {
        return Ok(meaning);
    }

    if DEFINED_TOKENS.iter().any(|(defined, _)| defined.eq_ignore_ascii_case(token)) {
        return Err(RepresentationError::MisspelledOption { option: token.to_owned() });
    }

    Err(RepresentationError::UnrecognisedOption { option: token.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn parse(options: &str) -> RepresentationSelection {
        RepresentationSelection::parse(Some(options), None).expect("the options should parse")
    }

    #[test]
    fn a_request_with_no_options_is_normalized_without_system_attributes() {
        let selection = RepresentationSelection::parse(None, None).unwrap();

        assert_eq!(selection.representation(), Representation::Normalized);
        assert_eq!(selection.system_attributes(), SystemAttributes::Omitted);
        assert_eq!(selection, RepresentationSelection::default());
    }

    #[test]
    fn each_representation_token_selects_its_representation() {
        assert_eq!(parse("keyValues").representation(), Representation::Simplified);
        assert_eq!(parse("concise").representation(), Representation::Concise);
        assert_eq!(parse("normalized").representation(), Representation::Normalized);
    }

    #[test]
    fn sys_attrs_is_independent_of_the_representation() {
        let selection = parse("keyValues,sysAttrs");

        assert_eq!(selection.representation(), Representation::Simplified);
        assert!(selection.system_attributes().is_included());
        assert!(!parse("keyValues").system_attributes().is_included());
    }

    #[test]
    fn key_values_together_with_concise_is_refused_rather_than_resolved() {
        // Brokers disagree about which token wins, so a proxy that picked one would be describing a
        // response the broker did not send.
        assert_eq!(
            RepresentationSelection::parse(Some("keyValues,concise"), None),
            Err(RepresentationError::ContradictoryOptions {
                first: Representation::Simplified,
                second: Representation::Concise,
            })
        );
        assert_eq!(
            RepresentationSelection::parse(Some("concise,keyValues"), None),
            Err(RepresentationError::ContradictoryOptions {
                first: Representation::Concise,
                second: Representation::Simplified,
            })
        );
    }

    #[test]
    fn any_two_disagreeing_representation_tokens_are_refused() {
        assert!(matches!(
            RepresentationSelection::parse(Some("normalized,concise"), None),
            Err(RepresentationError::ContradictoryOptions { .. })
        ));
        assert!(matches!(
            RepresentationSelection::parse(Some("normalized,keyValues"), None),
            Err(RepresentationError::ContradictoryOptions { .. })
        ));
    }

    #[test]
    fn a_representation_token_repeated_is_not_a_contradiction() {
        assert_eq!(parse("concise,concise").representation(), Representation::Concise);
    }

    #[test]
    fn a_temporal_format_is_read_from_options_or_from_format() {
        // Clause 6.3.12 names both.
        assert_eq!(parse("temporalValues").temporal(), TemporalRepresentation::Simplified);
        assert_eq!(parse("aggregatedValues,sysAttrs").temporal(), TemporalRepresentation::Aggregated);
        assert_eq!(parse("sysAttrs").temporal(), TemporalRepresentation::Instances);
        assert_eq!(
            RepresentationSelection::parse(None, Some("temporalValues")).map(RepresentationSelection::temporal),
            Ok(TemporalRepresentation::Simplified)
        );
        assert_eq!(
            RepresentationSelection::parse(Some("aggregatedValues"), Some("aggregatedValues")).map(RepresentationSelection::temporal),
            Ok(TemporalRepresentation::Aggregated)
        );
    }

    #[test]
    fn a_temporal_format_disagreeing_with_options_is_refused_rather_than_resolved() {
        // Clause 6.3.12 gives `format` precedence, but brokers do not all apply it: the same request
        // is answered with instants by one broker and with aggregates by another.
        assert_eq!(
            RepresentationSelection::parse(Some("aggregatedValues"), Some("temporalValues")),
            Err(RepresentationError::ContradictoryTemporalFormat {
                options: TemporalRepresentation::Aggregated,
                format: TemporalRepresentation::Simplified,
            })
        );
        assert_eq!(
            RepresentationSelection::parse(Some("temporalValues"), Some("aggregatedValues")),
            Err(RepresentationError::ContradictoryTemporalFormat {
                options: TemporalRepresentation::Simplified,
                format: TemporalRepresentation::Aggregated,
            })
        );
    }

    #[test]
    fn a_temporal_format_leaves_the_entity_shape_to_options() {
        let selection = RepresentationSelection::parse(Some("concise"), Some("temporalValues")).unwrap();

        assert_eq!(selection.representation(), Representation::Concise);
        assert_eq!(selection.temporal(), TemporalRepresentation::Simplified);
    }

    #[test]
    fn both_temporal_formats_in_options_are_refused() {
        assert_eq!(
            RepresentationSelection::parse(Some("temporalValues,aggregatedValues"), None),
            Err(RepresentationError::ContradictoryTemporalOptions {
                first: TemporalRepresentation::Simplified,
                second: TemporalRepresentation::Aggregated,
            })
        );
    }

    #[test]
    fn options_belonging_to_other_operations_are_passed_over() {
        // `options=noOverwrite` is legal on a batch upsert. Refusing it here would break a call
        // that has nothing to do with representations.
        let selection = parse("noOverwrite,sysAttrs,update");

        assert_eq!(selection.representation(), Representation::Normalized);
        assert!(selection.system_attributes().is_included());
        assert_eq!(parse("replace"), RepresentationSelection::default());
    }

    #[test]
    fn simplified_and_its_synonym_key_values_select_the_simplified_representation() {
        // Clause 6.3.7: "simplified" (or its synonym "keyValues"), in `options` and in `format`.
        // Every spelling the broker renders as simplified is the representation Libra judges.
        for options in ["simplified", "keyValues", "simplified,keyValues", "keyValues,simplified", "simplified,sysAttrs"] {
            assert_eq!(parse(options).representation(), Representation::Simplified, "options={options}");
        }
        for format in ["simplified", "keyValues"] {
            assert_eq!(
                RepresentationSelection::parse(None, Some(format)).map(RepresentationSelection::representation),
                Ok(Representation::Simplified),
                "format={format}"
            );
        }
        assert_eq!(
            RepresentationSelection::parse(Some("keyValues"), Some("simplified")).map(RepresentationSelection::representation),
            Ok(Representation::Simplified),
            "the two spellings agree with each other"
        );
    }

    #[test]
    fn simplified_disagreeing_with_another_representation_is_refused() {
        assert_eq!(
            RepresentationSelection::parse(Some("simplified,normalized"), None),
            Err(RepresentationError::ContradictoryOptions {
                first: Representation::Simplified,
                second: Representation::Normalized,
            })
        );
        assert_eq!(
            RepresentationSelection::parse(Some("normalized"), Some("simplified")),
            Err(RepresentationError::ContradictoryFormat {
                options: Representation::Normalized,
                format: Representation::Simplified,
            })
        );
        assert_eq!(
            RepresentationSelection::parse(Some("simplified"), Some("concise")),
            Err(RepresentationError::ContradictoryFormat {
                options: Representation::Simplified,
                format: Representation::Concise,
            })
        );
    }

    #[test]
    fn an_option_the_specification_does_not_define_leaves_the_representation_undecided() {
        // A broker may read a token unknown here as a representation of its own. Taking it to
        // select nothing would judge a normalized answer the broker may not send.
        for (options, stranger) in [
            ("someExtension", "someExtension"),
            ("keyValue", "keyValue"),
            ("simplified,someExtension", "someExtension"),
            ("someExtension,normalized", "someExtension"),
            ("sysAttrs,count", "count"),
        ] {
            assert_eq!(
                RepresentationSelection::parse(Some(options), None),
                Err(RepresentationError::UnrecognisedOption { option: stranger.to_owned() }),
                "options={options}"
            );
        }
    }

    #[test]
    fn every_defined_token_is_read_as_itself_and_only_in_its_own_spelling() {
        for (token, meaning) in DEFINED_TOKENS {
            assert_eq!(classify(token), Ok(meaning), "{token}");
            assert_eq!(
                classify(&token.to_ascii_uppercase()),
                Err(RepresentationError::MisspelledOption {
                    option: token.to_ascii_uppercase()
                }),
                "{token}"
            );
        }
    }

    #[test]
    fn a_token_that_differs_only_in_case_is_refused() {
        // Brokers compare these exactly, so `keyvalues` asks the broker for nothing at all.
        assert_eq!(
            RepresentationSelection::parse(Some("keyvalues"), None),
            Err(RepresentationError::MisspelledOption {
                option: "keyvalues".to_owned()
            })
        );
        assert!(matches!(
            RepresentationSelection::parse(Some("SysAttrs"), None),
            Err(RepresentationError::MisspelledOption { .. })
        ));
        assert!(matches!(
            RepresentationSelection::parse(Some("Simplified"), None),
            Err(RepresentationError::MisspelledOption { .. })
        ));
    }

    #[test]
    fn whitespace_and_empty_tokens_do_not_change_the_selection() {
        assert_eq!(parse(" keyValues , sysAttrs ").representation(), Representation::Simplified);
        assert!(parse(" keyValues , sysAttrs ").system_attributes().is_included());
        assert_eq!(parse(",,").representation(), Representation::Normalized);
        assert_eq!(parse("").representation(), Representation::Normalized);
    }

    #[test]
    fn the_format_parameter_selects_a_representation_on_its_own() {
        let selection = RepresentationSelection::parse(None, Some("concise")).unwrap();

        assert_eq!(selection.representation(), Representation::Concise);
    }

    #[test]
    fn format_and_options_agreeing_is_not_a_contradiction() {
        let selection = RepresentationSelection::parse(Some("keyValues,sysAttrs"), Some("keyValues")).unwrap();

        assert_eq!(selection.representation(), Representation::Simplified);
        assert!(selection.system_attributes().is_included());
    }

    #[test]
    fn format_disagreeing_with_options_is_refused() {
        assert_eq!(
            RepresentationSelection::parse(Some("keyValues"), Some("concise")),
            Err(RepresentationError::ContradictoryFormat {
                options: Representation::Simplified,
                format: Representation::Concise,
            })
        );
    }

    #[test]
    fn a_format_that_is_not_a_representation_is_refused() {
        assert_eq!(
            RepresentationSelection::parse(None, Some("pretty")),
            Err(RepresentationError::UnknownFormat { format: "pretty".to_owned() })
        );
        // Case matters here for the same reason it matters in `options`.
        assert!(matches!(
            RepresentationSelection::parse(None, Some("KeyValues")),
            Err(RepresentationError::UnknownFormat { .. })
        ));
        assert!(matches!(
            RepresentationSelection::parse(None, Some("Simplified")),
            Err(RepresentationError::UnknownFormat { .. })
        ));
        // `format` takes one representation and nothing else `options` may carry.
        for format in ["sysAttrs", "noOverwrite", "keyValues,sysAttrs"] {
            assert_eq!(
                RepresentationSelection::parse(None, Some(format)),
                Err(RepresentationError::UnknownFormat { format: format.to_owned() }),
                "format={format}"
            );
        }
    }

    #[test]
    fn an_empty_format_parameter_is_no_preference() {
        assert_eq!(
            RepresentationSelection::parse(None, Some("")).unwrap().representation(),
            Representation::Normalized
        );
        assert_eq!(
            RepresentationSelection::parse(Some("concise"), Some("  ")).unwrap().representation(),
            Representation::Concise
        );
    }

    #[test]
    fn a_response_representation_carries_both_halves_of_the_decision() {
        let response = ResponseRepresentation::parse(Some("application/ld+json"), Some("concise,sysAttrs"), None).unwrap();

        assert_eq!(response.representation(), Representation::Concise);
        assert!(response.system_attributes().is_included());
        assert_eq!(response.media_type(), MediaType::JsonLd);
        assert!(response.carries_inline_context());
        assert_eq!(
            response.selection(),
            RepresentationSelection::new(Representation::Concise, SystemAttributes::Included, TemporalRepresentation::Instances)
        );
    }

    #[test]
    fn a_plain_json_response_carries_its_context_in_a_link_header() {
        let response = ResponseRepresentation::parse(None, None, None).unwrap();

        assert_eq!(response.media_type(), MediaType::Json);
        assert!(!response.carries_inline_context());
    }

    #[test]
    fn a_contradiction_is_reported_before_the_accept_header_is_looked_at() {
        // The options are the caller's mistake; reporting an unacceptable media type instead would
        // send them looking in the wrong place.
        assert!(matches!(
            ResponseRepresentation::parse(Some("text/csv"), Some("keyValues,concise"), None),
            Err(RepresentationError::ContradictoryOptions { .. })
        ));
    }
}
