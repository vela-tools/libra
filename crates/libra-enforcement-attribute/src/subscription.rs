//! Applying an attribute restriction to a Subscription body.
//!
//! A subscription is the one request that makes the broker emit entity data on a channel Libra
//! never sees: the broker delivers notifications straight to the callback endpoint, not back
//! through the proxy. A restriction enforced only on the query path is therefore bypassed by
//! subscribing, which is the disclosure this module closes.
//!
//! NGSI-LD (ETSI GS CIM 009 v1.9.1) gives the enforcement everything it needs in the subscription
//! itself. The `NotificationParams` object (clause 5.2.14.1) carries a `pick` member ("every Entity
//! within the payload body is reduced down to only contain the specified Entity members") and an
//! `omit` member ("the specified Entity members are removed from each Entity"). Those are exactly
//! the two projections an attribute restriction expresses, so the notification is narrowed rather
//! than the subscription refused: a pick restriction becomes `notification.pick`, an omit restriction is merged
//! into `notification.omit`. The deprecated `attributes` member is a synonym for `pick` and is
//! treated as one.
//!
//! Nothing filters a notification after the broker, so every name written into `notification.omit`
//! has to hold there. Brokers read it in two ways. Scorpio 6.0.1 and Andromeda 1.1.1 expand each name
//! and compare IRIs. Stellio 2.40.0 compares the text with the names of the notification it has just
//! compacted, so `https://uri.etsi.org/ngsi-ld/default-context/brand` removes nothing from an entity
//! that carries `brand`. Which name it compacts an attribute to is not Libra's to choose: it follows
//! the term's definition, and the core context only where Stellio applies it. A hidden attribute is
//! therefore omitted under every name the request's context has for it. One of them has to be an
//! `AttrName`, the only thing clause 4.21 lets a projection name; an attribute without one cannot be
//! left out of a notification by a broker that keeps to the grammar, and the subscription is refused.
//!
//! Those names are the request context's. A subscription can name another context for its
//! notifications in `jsonldContext` (clause 5.2.12), which Stellio and Scorpio fetch from any
//! address. Stellio compacts under it, and Scorpio reads the projection under it, where an omitted
//! name can mean another attribute. A caller could so have a hidden attribute delivered under a name
//! nobody omitted, or under the name of an allowed one. A subscription that names one is refused,
//! under a pick restriction as well.
//!
//! The projection reaches only the entity's own attributes: clause 4.21 can name an attribute or a
//! linked entity's attribute, never a sub-attribute. In the normalized and concise representations a
//! notification therefore still carries every sub-attribute of an attribute it keeps, such as a
//! `location` inside `speed` under an omit of `location`. The simplified representation (clause
//! 4.5.4) carries only the entity's own attributes, each as its bare value, so a subscription is
//! accepted only when its `notification.format` asks for it. It is forwarded spelled `keyValues`,
//! the synonym every broker reads: Scorpio 6.0.1 stores `simplified`, and any other value it does
//! not know, and notifies in the normalized representation.
//!
//! The selectors that decide *which* entities trigger a notification are `q` (clause 4.9),
//! `watchedAttributes`, and `geoQ` (clause 5.2.13). They are refused when they name a forbidden
//! attribute, exactly as the query path refuses a `q` or `geoQ` that reads a hidden attribute:
//! filtering on an attribute you cannot see still discloses it through which notifications arrive.
//!
//! All of this reads members by their names, and a broker that expands the body as JSON-LD reads
//! them by what the names mean: Scorpio 6.0.1 stores `"format": "keyValues"` beside
//! `"fmt": "normalized"` as both formats and notifies normalized. The context layer refuses a body
//! that writes a member under another name than its NGSI-LD term before this module reads it.

use crate::{
    error::FilterError,
    filters::{DEFAULT_GEOPROPERTY, check_filter_names},
    member::{member, member_mut, object_member, remove_member, string_member},
    request::{allows, restricted_names, terms_in},
};
use jstrict::{Value, object::Object};
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};
use libra_ngsi_ld_query::projection::is_attribute_name;
use libra_ngsi_ld_representation::representation::Representation;
use libra_policy_model::attribute::{AttributeAction, CompiledAttributeRestriction};
use std::{collections::BTreeSet, iter};

/// The most names one hidden attribute is omitted under.
///
/// A published context has a handful for one IRI. Each prefix a caller's context defines makes one
/// more for every hidden attribute, so without a limit a small request could grow into a very large
/// one on its way to the broker.
const MAX_OMITTED_NAMES: usize = 64;

/// Narrows a subscription body to what the caller's attribute restriction allows.
///
/// The notification projection is rewritten so the broker can only emit allowed attributes, and
/// the subscription is refused if it triggers on an attribute the restriction hides, or if its
/// notifications are not asked for in the simplified representation.
///
/// # Errors
///
/// Returns [`FilterError::AttributeDenied`] if a trigger names a forbidden attribute,
/// [`FilterError::MalformedFilter`] if the `q` trigger does not parse,
/// [`FilterError::NotificationFormatRefused`] if the notifications are not asked for in the
/// simplified representation, [`FilterError::NotificationContextRefused`] if the subscription names
/// a context for them, [`FilterError::UnnamedInNotification`] or [`FilterError::TooManyNames`] if a
/// hidden attribute has no name to omit it by or more than are written, [`FilterError::NothingAllowed`] if the notification would be left
/// projecting nothing the restriction allows,
/// [`FilterError::Unresolvable`] if a name has no meaning under the request's context, and
/// [`FilterError::MalformedBody`] if the subscription is not one JSON object or names a member read
/// here more than once.
pub fn enforce(document: &mut Value, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let Some(subscription) = document.as_object_mut() else {
        // A subscription is one object (clause 5.2.12). Anything else is nothing this layer can
        // narrow, and a JSON-LD broker may still read a subscription out of it, such as the one
        // node of an array.
        return Err(FilterError::MalformedBody);
    };

    refuse_notification_context(subscription)?;
    refuse_forbidden_triggers(subscription, restriction, context)?;
    narrow_notification(subscription, restriction, context)
}

/// Refuses a subscription that names the context its notifications are written under.
///
/// `null` is absent to JSON-LD, and no broker reads a context out of it.
fn refuse_notification_context(subscription: &Object) -> Result<(), FilterError> {
    match member(subscription, "jsonldContext")? {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Boolean(_) | Value::Number(_) | Value::String(_) | Value::Array(_) | Value::Object(_)) => Err(FilterError::NotificationContextRefused),
    }
}

/// Refuses a subscription that triggers on an attribute the restriction hides.
fn refuse_forbidden_triggers(subscription: &Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    if let Some(watched) = member(subscription, "watchedAttributes")? {
        for term in terms_in(watched)? {
            if !allows(restriction, &term, context)? {
                return Err(FilterError::AttributeDenied { attribute: term });
            }
        }
    }

    if let Some(expression) = string_member(subscription, "q")? {
        check_filter_names(expression, restriction, context)?;
    }

    if let Some(geo) = object_member(subscription, "geoQ")? {
        // A geoQ always filters, so its geoproperty is always read, named or the default when it
        // names none, matching how the broker resolves it.
        let named = string_member(geo, "geoproperty")?.map_or_else(|| Term::new(DEFAULT_GEOPROPERTY), Term::new);

        if !allows(restriction, &named, context)? {
            return Err(FilterError::AttributeDenied { attribute: named });
        }
    }

    Ok(())
}

/// Rewrites the notification projection so the broker emits only allowed attributes.
fn narrow_notification(subscription: &mut Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let notification = match member_mut(subscription, "notification")? {
        Some(Value::Object(notification)) => notification,
        // A subscription with no notification object is invalid and the broker will refuse it;
        // there is no projection to narrow.
        None | Some(Value::Null) => return Ok(()),
        // A broker reading the body as JSON-LD reads the one object of an array as the
        // notification, and Libra would have narrowed none of it.
        Some(Value::Boolean(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) => return Err(FilterError::MalformedBody),
    };

    require_simplified(notification)?;

    match restriction.action() {
        AttributeAction::Omit => narrow_by_omission(notification, restriction, context),
        AttributeAction::Pick => narrow_by_selection(notification, restriction, context),
    }
}

/// Refuses a notification that is not asked for in the simplified representation, and writes the
/// one that is as `keyValues`.
///
/// Clause 5.2.14.1 takes `simplified` or its synonym `keyValues`. Anything else, an absent format
/// included, is the normalized representation or a value a broker may read as it, and either carries
/// sub-attributes the projection cannot reach.
fn require_simplified(notification: &mut Object) -> Result<(), FilterError> {
    match member(notification, "format")?.and_then(Value::as_str) {
        Some("simplified" | "keyValues") => {
            notification.insert("format".into(), Value::from(Representation::Simplified.as_token()));
            Ok(())
        }
        _ => Err(FilterError::NotificationFormatRefused),
    }
}

/// Under an omit restriction, adds the hidden attributes to `notification.omit` and drops any that a
/// caller-supplied allowlist named.
fn narrow_by_omission(notification: &mut Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let mut omitted: BTreeSet<String> = match member(notification, "omit")? {
        Some(omit) => terms_in(omit)?.iter().map(|term| term.as_str().to_owned()).collect(),
        None => BTreeSet::new(),
    };

    for attribute in restriction.attributes() {
        omitted.extend(omitted_names(attribute, restriction.other_iris(attribute), context)?);
    }
    set_names(notification, "omit", omitted);

    // An allowlist the caller supplied must not name a hidden attribute. Reducing it to the
    // allowed names is the same narrowing the query path applies to `attrs`/`pick`; a list that
    // named only hidden attributes is refused rather than silently widened to everything.
    for key in ["pick", "attributes"] {
        let kept = match member(notification, key)? {
            Some(list) => Some(retain_allowed(list, restriction, context)?),
            None => None,
        };

        if let Some(kept) = kept {
            if kept.is_empty() {
                return Err(FilterError::NothingAllowed);
            }
            set_names(notification, key, kept);
        }
    }

    Ok(())
}

/// Every name a notification has to omit for `attribute` to stay out of it.
///
/// `other_iris` are what other releases of the core context call it. Stellio stores `description`
/// under release 1.0's IRI when an entity is written with a context that restates the term that way,
/// as the Smart Data Models context does. One name the projection grammar can write, for any of the
/// IRIs, is enough: they are one attribute.
fn omitted_names(attribute: &ExpandedIri, other_iris: &[ExpandedIri], context: &ResolvedContext) -> Result<BTreeSet<String>, FilterError> {
    let mut names = BTreeSet::new();
    for iri in iter::once(attribute).chain(other_iris) {
        names.extend(names_of(iri, context)?);
    }

    if !names.iter().any(|name| is_attribute_name(name)) {
        return Err(FilterError::UnnamedInNotification);
    }

    Ok(names)
}

/// The names the request's context has for an IRI, up to [`MAX_OMITTED_NAMES`] of them.
fn names_of(iri: &ExpandedIri, context: &ResolvedContext) -> Result<BTreeSet<String>, FilterError> {
    let mut names = BTreeSet::new();

    for name in context.names(iri) {
        names.insert(name.as_str().to_owned());
        if names.len() > MAX_OMITTED_NAMES {
            return Err(FilterError::TooManyNames);
        }
    }

    Ok(names)
}

/// Under a pick restriction, sets `notification.pick` to the allowed set (intersected with whatever the
/// caller asked for) and removes the projections that cannot be bounded to it.
fn narrow_by_selection(notification: &mut Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let allowed = restricted_names(restriction, context)?;
    if allowed.is_empty() {
        // A pick that allows nothing cannot be expressed as a non-empty projection, and an empty
        // one reads to the broker as "all attributes".
        return Err(FilterError::NothingAllowed);
    }

    let names = {
        // The deprecated `attributes` member is a synonym for `pick`; either narrows to the restriction.
        let requested = match member(notification, "pick")? {
            Some(pick) => Some(pick),
            None => member(notification, "attributes")?,
        };
        match requested {
            Some(list) => {
                let kept = retain_allowed(list, restriction, context)?;
                if kept.is_empty() {
                    return Err(FilterError::NothingAllowed);
                }
                kept
            }
            None => allowed,
        }
    };

    // A caller-supplied `omit` is a denylist and cannot bound the payload to the allowed set, so
    // the pick replaces it outright.
    remove_member(notification, "attributes")?;
    remove_member(notification, "omit")?;
    set_names(notification, "pick", names);

    Ok(())
}

/// The allowed subset of the attribute names a projection member holds.
fn retain_allowed(list: &Value, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<Vec<String>, FilterError> {
    let mut kept = Vec::new();

    for term in terms_in(list)? {
        if allows(restriction, &term, context)? {
            kept.push(term.as_str().to_owned());
        }
    }

    Ok(kept)
}

/// Writes a projection member as a JSON array of names.
///
/// Inserting replaces every member already called `key`, so the projection written is the only one
/// the broker can read.
fn set_names(notification: &mut Object, key: &str, names: impl IntoIterator<Item = String>) {
    notification.insert(key.into(), Value::Array(names.into_iter().map(Value::from).collect()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixtures::with_core, pointer::at};
    use jstrict::json;
    use libra_policy_model::{attribute::AttributeRestriction, policy::PolicyId};
    use pretty_assertions::assert_eq;

    /// The caller's definitions, then the core context, as every request's context is composed.
    fn context() -> ResolvedContext {
        with_core(
            r#"{
                "speed": "https://uri.fiware.org/ns/data-models#speed",
                "brand": "https://uri.fiware.org/ns/data-models#brand",
                "location": "https://uri.etsi.org/ngsi-ld/location"
            }"#,
        )
    }

    fn iri(term: &str) -> ExpandedIri {
        context().expand(&Term::new(term)).expect("the term should expand")
    }

    fn omitting(terms: &[&str]) -> CompiledAttributeRestriction {
        CompiledAttributeRestriction::new(AttributeAction::Omit, terms.iter().map(|term| iri(term)).collect())
    }

    fn picking(terms: &[&str]) -> CompiledAttributeRestriction {
        CompiledAttributeRestriction::new(AttributeAction::Pick, terms.iter().map(|term| iri(term)).collect())
    }

    /// An omit restriction as a policy that declares no context compiles to.
    fn authored(names: &[&str]) -> CompiledAttributeRestriction {
        let core = with_core("{}");

        AttributeRestriction {
            action: AttributeAction::Omit,
            attributes: names.iter().map(|name| Term::new(*name)).collect(),
        }
        .compile(&PolicyId::new("p").expect("the policy id is legal"), &core, &core)
        .expect("the restriction should compile")
    }

    /// Every name of the core term `location`.
    const LOCATION: [&str; 4] = [
        "http://uri.etsi.org/ngsi-ld/location",
        "https://uri.etsi.org/ngsi-ld/location",
        "location",
        "ngsi-ld:location",
    ];

    /// A subscription this module accepts and narrows.
    fn simplified() -> Value {
        json!({
            "type": "Subscription",
            "entities": [{ "type": "Vehicle" }],
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        })
    }

    /// The `notification.omit` forwarded for a subscription that asks for everything.
    fn narrowed_omit(restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Vec<String> {
        let mut document = simplified();
        enforce(&mut document, restriction, context).expect("it should narrow");

        names(&document, "/notification/omit")
    }

    fn names(document: &Value, pointer: &str) -> Vec<String> {
        at(document, pointer)
            .and_then(Value::as_array)
            .map_or_default(|values| values.iter().filter_map(Value::as_str).map(str::to_owned).collect())
    }

    #[test]
    fn an_omit_restriction_adds_the_hidden_attribute_to_the_notification_omit() {
        let mut document = json!({
            "type": "Subscription",
            "entities": [{ "type": "Vehicle" }],
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &omitting(&["location"]), &context()).expect("it should narrow");

        assert_eq!(names(&document, "/notification/omit"), LOCATION);
    }

    #[test]
    fn a_hidden_attribute_under_the_default_vocabulary_is_omitted_by_its_short_name() {
        // Stellio compares the text with the names of the notification it compacted, where the IRI
        // of `colour` never appears.
        let omit = narrowed_omit(&omitting(&["colour"]), &context());

        assert_eq!(
            omit,
            [
                "colour",
                "http://uri.etsi.org/ngsi-ld/default-context/colour",
                "https://uri.etsi.org/ngsi-ld/default-context/colour",
                "ngsi-ld:default-context/colour"
            ]
        );
    }

    #[test]
    fn a_hidden_attribute_is_omitted_under_every_term_of_it() {
        // For an attribute, a node object, JSON-LD compaction prefers the term typed `@id`.
        let caller = with_core(
            r#"{
                "tint": "https://uri.etsi.org/ngsi-ld/default-context/colour",
                "zzz": { "@id": "https://uri.etsi.org/ngsi-ld/default-context/colour", "@type": "@id" }
            }"#,
        );

        let omit = narrowed_omit(&omitting(&["colour"]), &caller);

        for name in ["colour", "tint", "zzz"] {
            assert!(omit.contains(&name.to_owned()), "{name}: {omit:?}");
        }
    }

    #[test]
    fn a_hidden_core_term_is_omitted_under_the_iris_other_core_releases_give_it_as_well() {
        let omit = narrowed_omit(&authored(&["description"]), &with_core("{}"));

        assert_eq!(
            omit,
            [
                "description",
                "http://purl.org/dc/terms/description",
                "http://uri.etsi.org/ngsi-ld/default-context/description",
                "http://uri.etsi.org/ngsi-ld/description",
                "https://uri.etsi.org/ngsi-ld/default-context/description",
                "https://uri.etsi.org/ngsi-ld/description",
                "ngsi-ld:default-context/description",
                "ngsi-ld:description"
            ]
        );
    }

    #[test]
    fn a_core_name_is_nameable_whichever_of_its_iris_the_policy_or_the_context_uses() {
        // Under the first context `name` is the default vocabulary's, under the second release 1.0's.
        // The bare IRIs have no short name of their own under either.
        let policies: [&[&str]; 4] = [
            &["name"],
            &["https://uri.etsi.org/ngsi-ld/name"],
            &["title", "https://uri.etsi.org/ngsi-ld/title", "http://purl.org/dc/terms/title"],
            &["https://uri.etsi.org/ngsi-ld/title"],
        ];

        for policy in policies {
            for caller in ["{}", r#"{"name": "https://uri.etsi.org/ngsi-ld/name"}"#] {
                let omit = narrowed_omit(&authored(policy), &with_core(caller));
                let short = if policy[0].ends_with("name") { "name" } else { "title" };

                assert!(omit.contains(&short.to_owned()), "{policy:?} under {caller}: {omit:?}");
            }
        }
    }

    #[test]
    fn a_hidden_attribute_only_an_iri_can_name_is_refused() {
        // The projection grammar has no way to write it, and a broker may ignore what it cannot
        // read. A prefix does not help: a compact IRI is no `AttrName` either.
        let secret = CompiledAttributeRestriction::new(AttributeAction::Omit, vec![ExpandedIri::new("https://example.test/secret")]);

        for caller in ["{}", r#"{"ex": "https://example.test/"}"#, r#"{"se-cret": "https://example.test/secret"}"#] {
            assert_eq!(
                enforce(&mut simplified(), &secret, &with_core(caller)),
                Err(FilterError::UnnamedInNotification),
                "{caller}"
            );
        }

        let named = narrowed_omit(&secret, &with_core(r#"{"secret": "https://example.test/secret"}"#));
        assert_eq!(named, ["https://example.test/secret", "secret"]);
    }

    #[test]
    fn a_context_with_more_names_for_a_hidden_attribute_than_are_written_is_refused() {
        let aliases = |count: usize| {
            let terms: Vec<String> = (0..count).map(|index| format!(r#""alias{index}": "https://example.test/secret""#)).collect();
            with_core(&format!("{{{}}}", terms.join(",")))
        };
        let secret = CompiledAttributeRestriction::new(AttributeAction::Omit, vec![ExpandedIri::new("https://example.test/secret")]);

        // The IRI itself is the last of the names.
        assert_eq!(narrowed_omit(&secret, &aliases(MAX_OMITTED_NAMES - 1)).len(), MAX_OMITTED_NAMES);
        assert_eq!(enforce(&mut simplified(), &secret, &aliases(MAX_OMITTED_NAMES)), Err(FilterError::TooManyNames));
    }

    #[test]
    fn a_subscription_naming_a_context_for_its_notifications_is_refused() {
        for named in [
            json!("https://example.test/context.jsonld"),
            json!(["https://example.test/context.jsonld"]),
            json!({}),
        ] {
            for restriction in [omitting(&["location"]), picking(&["speed"])] {
                let mut document = simplified();
                document
                    .as_object_mut()
                    .expect("the subscription is an object")
                    .insert("jsonldContext".into(), named.clone());

                assert_eq!(
                    enforce(&mut document, &restriction, &context()),
                    Err(FilterError::NotificationContextRefused),
                    "{named}"
                );
            }
        }
    }

    #[test]
    fn a_null_notification_context_names_none() {
        let mut document = simplified();
        document
            .as_object_mut()
            .expect("the subscription is an object")
            .insert("jsonldContext".into(), Value::Null);

        assert_eq!(enforce(&mut document, &omitting(&["location"]), &context()), Ok(()));
    }

    #[test]
    fn an_omit_whose_attribute_has_no_name_under_the_callers_context_is_refused_rather_than_left_out() {
        // JSON-LD 1.0 reads `urn:example:secret` as the term `urn` followed by `example:secret`, so
        // writing it into `omit` would hide a different attribute at a 1.0 broker.
        let restriction = CompiledAttributeRestriction::new(AttributeAction::Omit, vec![ExpandedIri::new("urn:example:secret")]);
        let caller = with_core(r#"{"urn": "https://elsewhere.test/x"}"#);
        let mut document = json!({
            "type": "Subscription",
            "entities": [{ "type": "Vehicle" }],
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        assert_eq!(enforce(&mut document, &restriction, &caller), Err(FilterError::UnnamedInNotification));
    }

    #[test]
    fn an_omit_restriction_merges_with_a_caller_supplied_omit() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "omit": ["speed"], "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &omitting(&["location"]), &context()).expect("it should narrow");

        let omit = names(&document, "/notification/omit");
        assert!(omit.contains(&"speed".to_owned()), "{omit:?}");
        assert!(omit.contains(&"location".to_owned()), "{omit:?}");
    }

    #[test]
    fn an_omit_restriction_drops_a_hidden_attribute_from_a_caller_supplied_pick() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "pick": ["speed", "location"], "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &omitting(&["location"]), &context()).expect("it should narrow");

        assert_eq!(names(&document, "/notification/pick"), vec!["speed".to_owned()]);
    }

    #[test]
    fn an_omit_restriction_refuses_a_pick_of_only_hidden_attributes() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "pick": ["location"], "endpoint": { "uri": "http://sink.test" } }
        });

        assert_eq!(enforce(&mut document, &omitting(&["location"]), &context()), Err(FilterError::NothingAllowed));
    }

    #[test]
    fn a_pick_restriction_sets_the_notification_pick_when_the_caller_asked_for_everything() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &picking(&["speed", "brand"]), &context()).expect("it should narrow");

        let pick = names(&document, "/notification/pick");
        assert_eq!(pick.len(), 2);
        assert!(pick.contains(&"speed".to_owned()), "{pick:?}");
        assert!(pick.contains(&"brand".to_owned()), "{pick:?}");
    }

    #[test]
    fn a_pick_restriction_reduces_a_caller_supplied_pick_to_the_allowed_set() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "pick": ["speed", "location"], "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &picking(&["speed"]), &context()).expect("it should narrow");

        assert_eq!(names(&document, "/notification/pick"), vec!["speed".to_owned()]);
    }

    #[test]
    fn a_pick_restriction_narrows_the_deprecated_attributes_member_into_pick() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "attributes": ["speed", "location"], "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &picking(&["speed"]), &context()).expect("it should narrow");

        assert_eq!(names(&document, "/notification/pick"), vec!["speed".to_owned()]);
        assert!(
            at(&document, "/notification/attributes").is_none(),
            "the deprecated member is consolidated into pick"
        );
    }

    #[test]
    fn a_pick_restriction_removes_a_caller_supplied_omit_that_cannot_bound_the_payload() {
        let mut document = json!({
            "type": "Subscription",
            "notification": { "format": "keyValues", "omit": ["speed"], "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &picking(&["speed", "brand"]), &context()).expect("it should narrow");

        assert!(at(&document, "/notification/omit").is_none(), "a denylist cannot bound a pick restriction");
        assert_eq!(names(&document, "/notification/pick").len(), 2);
    }

    #[test]
    fn watching_a_hidden_attribute_is_refused() {
        let mut document = json!({
            "type": "Subscription",
            "watchedAttributes": ["location"],
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        assert_eq!(
            enforce(&mut document, &omitting(&["location"]), &context()),
            Err(FilterError::AttributeDenied {
                attribute: Term::new("location")
            })
        );
    }

    #[test]
    fn a_q_trigger_on_a_hidden_attribute_is_refused() {
        let mut document = json!({
            "type": "Subscription",
            "q": "location==%22here%22",
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        assert!(matches!(
            enforce(&mut document, &omitting(&["location"]), &context()),
            Err(FilterError::AttributeDenied { .. })
        ));
    }

    #[test]
    fn a_geoq_on_a_hidden_attribute_is_refused() {
        let mut document = json!({
            "type": "Subscription",
            "geoQ": { "georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": [0, 0], "geoproperty": "location" },
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        assert!(matches!(
            enforce(&mut document, &omitting(&["location"]), &context()),
            Err(FilterError::AttributeDenied { .. })
        ));
    }

    #[test]
    fn a_geoq_naming_no_geoproperty_is_checked_against_the_default() {
        let mut document = json!({
            "type": "Subscription",
            "geoQ": { "georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": [0, 0] },
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        assert!(matches!(
            enforce(&mut document, &omitting(&["location"]), &context()),
            Err(FilterError::AttributeDenied { .. })
        ));
    }

    #[test]
    fn a_subscription_that_is_not_an_object_is_refused() {
        // A JSON-LD broker may read a subscription out of an array's one node, which nothing here
        // would have narrowed.
        for mut document in [
            json!([{ "type": "Subscription", "notification": { "format": "normalized" } }]),
            json!("a subscription"),
        ] {
            assert_eq!(enforce(&mut document, &omitting(&["location"]), &context()), Err(FilterError::MalformedBody));
        }
    }

    #[test]
    fn a_subscription_allowed_in_full_is_untouched_apart_from_the_projection() {
        let mut document = json!({
            "type": "Subscription",
            "entities": [{ "type": "Vehicle" }],
            "q": "speed>40",
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &omitting(&["location"]), &context()).expect("it should narrow");

        assert_eq!(at(&document, "/q").and_then(Value::as_str), Some("speed>40"));
        assert_eq!(names(&document, "/notification/omit"), LOCATION);
    }

    #[test]
    fn a_subscription_that_repeats_a_member_read_here_is_refused() {
        let repeated = [
            json!({ "type": "Subscription", "q": "speed>40", "q": "location!=null" }),
            json!({ "type": "Subscription", "watchedAttributes": ["speed"], "watchedAttributes": ["location"] }),
            json!({ "type": "Subscription", "notification": { "format": "keyValues", "pick": ["speed"], "pick": ["location"] } }),
            json!({ "type": "Subscription", "jsonldContext": null, "jsonldContext": "https://example.test/context.jsonld" }),
            json!({ "type": "Subscription", "notification": {}, "notification": { "pick": ["location"] } }),
            json!({ "type": "Subscription", "notification": { "format": "keyValues", "format": "normalized" } }),
        ];

        for mut document in repeated {
            assert_eq!(
                enforce(&mut document, &omitting(&["location"]), &context()),
                Err(FilterError::MalformedBody),
                "{document}"
            );
        }
    }

    #[test]
    fn a_member_read_here_in_a_shape_a_broker_reads_another_way_is_refused() {
        // A JSON-LD broker reads a one-element array, and an array nested in one, as the value it
        // holds, and the one object of an array as the object.
        let shapes = [
            json!({ "type": "Subscription", "q": ["location==1"] }),
            json!({ "type": "Subscription", "q": [["location==1"]] }),
            json!({ "type": "Subscription", "q": 1 }),
            json!({ "type": "Subscription", "geoQ": [{ "geometry": "Point", "coordinates": [1, 2], "georel": "near;maxDistance==1", "geoproperty": "location" }] }),
            json!({ "type": "Subscription", "geoQ": { "geometry": "Point", "coordinates": [1, 2], "georel": "near;maxDistance==1", "geoproperty": ["location"] } }),
            json!({ "type": "Subscription", "watchedAttributes": [["location"]] }),
            json!({ "type": "Subscription", "watchedAttributes": ["speed", { "@id": "location" }] }),
            json!({ "type": "Subscription", "notification": [{ "endpoint": { "uri": "http://sink.test" } }] }),
            json!({ "type": "Subscription", "notification": { "format": "keyValues", "omit": [["speed"]], "endpoint": { "uri": "http://sink.test" } } }),
        ];

        for mut document in shapes {
            assert_eq!(
                enforce(&mut document, &omitting(&["location"]), &context()),
                Err(FilterError::MalformedBody),
                "{document}"
            );
        }
    }

    #[test]
    fn a_notification_in_a_representation_that_carries_sub_attributes_is_refused() {
        // An absent format is the normalized representation (clause 5.2.14.1), and a value the
        // broker does not know may be read as it.
        let formats = [
            None,
            Some(json!("normalized")),
            Some(json!("concise")),
            Some(json!("keyvalues")),
            Some(json!(["keyValues"])),
        ];

        for format in formats {
            for restriction in [omitting(&["location"]), picking(&["speed"])] {
                let mut notification = json!({ "endpoint": { "uri": "http://sink.test" } });
                if let (Some(format), Some(members)) = (format.clone(), notification.as_object_mut()) {
                    members.insert("format".into(), format);
                }
                let mut document = json!({ "type": "Subscription", "entities": [{ "type": "Vehicle" }], "notification": notification });

                assert_eq!(
                    enforce(&mut document, &restriction, &context()),
                    Err(FilterError::NotificationFormatRefused),
                    "{format:?}"
                );
            }
        }
    }

    #[test]
    fn a_simplified_notification_is_forwarded_as_key_values() {
        for format in ["simplified", "keyValues"] {
            for restriction in [omitting(&["location"]), picking(&["speed"])] {
                let mut document = json!({
                    "type": "Subscription",
                    "entities": [{ "type": "Vehicle" }],
                    "notification": { "format": format, "endpoint": { "uri": "http://sink.test" } }
                });

                enforce(&mut document, &restriction, &context()).expect("it should narrow");

                assert_eq!(at(&document, "/notification/format").and_then(Value::as_str), Some("keyValues"), "{format}");
            }
        }
    }

    #[test]
    fn a_member_read_here_written_as_null_is_absent() {
        let mut document = json!({
            "type": "Subscription",
            "entities": [{ "type": "Vehicle" }],
            "q": null,
            "geoQ": null,
            "notification": { "format": "keyValues", "endpoint": { "uri": "http://sink.test" } }
        });

        enforce(&mut document, &omitting(&["location"]), &context()).expect("it should narrow");
    }
}
