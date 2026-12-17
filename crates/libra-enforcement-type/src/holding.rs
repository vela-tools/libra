//! Whether an entity the caller may see holds an attribute the index lists under an allowed type.
//!
//! The attribute index (NGSI-LD 5.7.8 to 5.7.10) lists an attribute under every type of every
//! entity that has it, and an entity may have several types (clause 4.17). An entity of an allowed
//! and a forbidden type is withheld whole, but its attributes are listed under the allowed type as
//! well, and the index cannot tell them from the attributes an entity of allowed types alone has.
//! Where it could, by the types listed beside an attribute, only a forbidden one is missing from
//! them: the attribute is one a forbidden type shares (see [`Shared`]). Those are the attributes
//! asked about here, one query each, and the others are listed on the index's word. The type index
//! lists such an attribute under the allowed type, and there it is asked about for that type alone.
//!
//! The question is put to the broker as a query for entities of the allowed types that have the
//! attribute, read as any query answer is: an entity is shown when every one of its types is
//! allowed. The attribute stays listed when a shown entity has it. The query reads [`SCAN`]
//! entities at most, so an attribute held by many entities that are withheld, and only past them by
//! one the caller may see, is withheld too. That fails closed: it hides an attribute the caller may
//! see, and never lists one only withheld entities have.

use crate::{
    error::TypeError,
    index::{Holders, Shared},
    response::judge_entity,
};
use http::HeaderMap;
use jstrict::Value;
use libra_entity_preflight::preflight::Preflight;
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};
use libra_ngsi_ld_entity_document::{
    entities::{Entity, for_each_entity},
    linked::Visibility,
};
use libra_ngsi_ld_representation::accept::MediaType;
use libra_policy_model::entity_type::CompiledTypeRestriction;
use tracing::debug;

/// How many entities holding a shared attribute are read.
///
/// Fifty withheld holders before the first one the caller may see, and one more for that one. Past
/// that, the attribute is withheld rather than read further for. The query takes one request
/// whatever its answer, so how long a check takes does not depend on whether it found a holder.
pub const SCAN: usize = 51;

/// The broker the holders of a shared attribute are asked about, and the request asking.
#[derive(Debug, Clone, Copy)]
pub struct HolderCheck<'a> {
    /// The client that asks.
    pub preflight: &'a Preflight,
    /// The headers of the request, whose tenant the broker is asked in.
    pub headers: &'a HeaderMap,
}

impl HolderCheck<'_> {
    /// Withholds each attribute an allowed type shares with a forbidden one, unless an entity the
    /// restriction shows holds it.
    ///
    /// # Errors
    ///
    /// Returns [`TypeError::UnknownHolders`] when a query cannot be made or answered: an attribute
    /// whose holders are unknown cannot be shown to be held by an entity the caller may see.
    pub async fn confirm(&self, holders: &mut Holders, restriction: &CompiledTypeRestriction) -> Result<(), TypeError> {
        let unseen = self.unseen(holders.shared(), restriction).await?;
        debug!(withheld = unseen.len(), "withheld the shared attributes no shown entity holds");

        for shared in &unseen {
            holders.withhold(&shared.attribute);
        }

        Ok(())
    }

    /// Withholds each attribute in `listed`, which a type index answer lists under an allowed type
    /// and a forbidden type shares, from what is listed under that type, unless an entity of it the
    /// restriction shows holds the attribute.
    ///
    /// # Errors
    ///
    /// As [`HolderCheck::confirm`].
    pub async fn confirm_under_types(&self, holders: &mut Holders, listed: &[Shared], restriction: &CompiledTypeRestriction) -> Result<(), TypeError> {
        let unseen = self.unseen(listed, restriction).await?;
        debug!(withheld = unseen.len(), "withheld the shared attributes no shown entity of their type holds");

        for shared in &unseen {
            for entity_type in &shared.types {
                holders.withhold_under(entity_type, &shared.attribute);
            }
        }

        Ok(())
    }

    /// The candidates no entity the restriction shows was found to hold.
    async fn unseen<'s>(&self, candidates: impl IntoIterator<Item = &'s Shared>, restriction: &CompiledTypeRestriction) -> Result<Vec<Shared>, TypeError> {
        let mut unseen = Vec::new();

        for shared in candidates {
            if !self.shown_holder(shared, restriction).await? {
                unseen.push(shared.clone());
            }
        }

        Ok(unseen)
    }

    /// Whether the broker answers with an entity the restriction shows that holds the attribute.
    async fn shown_holder(&self, shared: &Shared, restriction: &CompiledTypeRestriction) -> Result<bool, TypeError> {
        let mut answer = self
            .preflight
            .entities_holding(&shared.attribute, &shared.types, SCAN, self.headers)
            .await
            .map_err(TypeError::UnknownHolders)?;

        Ok(shows_a_holder(&mut answer, &shared.attribute, restriction, self.preflight.answer_context()))
    }
}

/// Whether an answer to a query holds an entity the restriction shows that has `attribute`.
///
/// `context` is the one the answer was compacted under. The attribute is looked for in each entity,
/// not taken from the query: a broker that answered with entities lacking it, or more than the
/// query asked for, still gets the attribute withheld unless a shown entity has it.
fn shows_a_holder(answer: &mut Value, attribute: &ExpandedIri, restriction: &CompiledTypeRestriction, context: &ResolvedContext) -> bool {
    let mut found = false;

    let walked = for_each_entity(answer, MediaType::JsonLd, |mut entity| {
        let Ok(Some(members)) = entity.members() else {
            return;
        };

        let holds = members
            .iter()
            .any(|entry| context.expand(&Term::new(entry.key.as_str())).as_ref() == Some(attribute));

        if holds && judge_entity(Entity::Plain(members), restriction, context) == Visibility::Show {
            found = true;
        }
    });

    walked.is_ok() && found
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use libra_policy_model::{entity_type::TypeRestriction, member_on_write::MemberOnWrite, policy::PolicyId};

    const VEHICLE: &str = "https://uri.fiware.org/ns/data-models#Vehicle";
    const VAULT: &str = "https://uri.fiware.org/ns/data-models#Vault";
    const ALARM: &str = "https://uri.fiware.org/ns/data-models#alarmCode";

    /// A stand-in for the core context an answer is compacted under, with its keyword aliases.
    fn core() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "id": "@id",
                "type": "@type",
                "ngsi-ld": "https://uri.etsi.org/ngsi-ld/"
            }"#,
        )
        .expect("the stand-in core context should process")
    }

    fn vehicles() -> CompiledTypeRestriction {
        TypeRestriction {
            allowed: vec![Term::new(VEHICLE)],
            type_on_write: MemberOnWrite::Optional,
        }
        .compile(&PolicyId::new("test").unwrap(), &core())
        .expect("the test restriction should compile")
    }

    fn shows(mut answer: Value, attribute: &str) -> bool {
        shows_a_holder(&mut answer, &ExpandedIri::new(attribute), &vehicles(), &core())
    }

    #[test]
    fn an_entity_also_of_a_forbidden_type_does_not_hold_the_attribute_for_the_caller() {
        let answer = json!([
            { "id": "urn:ngsi-ld:Vehicle:mixed", "type": [VEHICLE, VAULT], "https://uri.fiware.org/ns/data-models#alarmCode": { "type": "Property", "value": "1234" } }
        ]);

        assert!(!shows(answer, ALARM));
    }

    #[test]
    fn an_entity_of_allowed_types_alone_holds_it() {
        let answer = json!([
            { "id": "urn:ngsi-ld:Vehicle:mixed", "type": [VEHICLE, VAULT], "https://uri.fiware.org/ns/data-models#alarmCode": { "type": "Property", "value": "1234" } },
            { "id": "urn:ngsi-ld:Vehicle:plain", "type": VEHICLE, "https://uri.fiware.org/ns/data-models#alarmCode": { "type": "Property", "value": "0000" } }
        ]);

        assert!(shows(answer, ALARM));
    }

    #[test]
    fn the_attribute_is_matched_by_what_its_name_means_under_the_answers_context() {
        // Under the core context `ngsi-ld:name` is the core `name`, and `plate` is in the default
        // vocabulary.
        let answer =
            json!([{ "id": "urn:a", "type": VEHICLE, "ngsi-ld:name": { "type": "Property", "value": "a" }, "plate": { "type": "Property", "value": "LJ-1" } }]);

        assert!(shows(answer.clone(), "https://uri.etsi.org/ngsi-ld/name"));
        assert!(shows(answer, "https://uri.etsi.org/ngsi-ld/default-context/plate"));
    }

    #[test]
    fn a_shown_entity_without_the_attribute_does_not_hold_it() {
        // A broker that ignores `attrs` as a filter answers with any entity of the type.
        let answer = json!([{ "id": "urn:ngsi-ld:Vehicle:plain", "type": VEHICLE, "speed": { "type": "Property", "value": 1 } }]);

        assert!(!shows(answer, ALARM));
    }

    #[test]
    fn an_answer_without_entities_holds_nothing() {
        for answer in [
            json!([]),
            json!("nothing"),
            json!([{ "id": "urn:a", "https://uri.fiware.org/ns/data-models#alarmCode": { "type": "Property", "value": 1 } }]),
        ] {
            assert!(!shows(answer.clone(), ALARM), "{answer}");
        }
    }
}
