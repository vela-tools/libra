//! What an aggregated temporal query asks for (NGSI-LD clause 4.5.19).

use crate::{error::QueryError, parameter_name::ParameterName, parameters::QueryParameters};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use strum::{Display, EnumString};
use tempora::iso;

/// An aggregation method (NGSI-LD clause 4.5.19.1), spelled as the specification spells it.
///
/// A policy names methods with the same spelling, so the serde form is the specification's too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, Serialize, Deserialize)]
#[strum(serialize_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub enum AggregationMethod {
    /// `avg`, the average of the values inside the period.
    Avg,
    /// `distinctCount`, the number of distinct values inside the period.
    DistinctCount,
    /// `max`, the largest value inside the period.
    Max,
    /// `min`, the smallest value inside the period.
    Min,
    /// `stddev`, the standard deviation of the values inside the period.
    #[strum(serialize = "stddev")]
    #[serde(rename = "stddev")]
    StdDev,
    /// `sum`, the sum of the values inside the period.
    Sum,
    /// `sumsq`, the sum of the squares of the values inside the period.
    #[strum(serialize = "sumsq")]
    #[serde(rename = "sumsq")]
    SumSq,
    /// `totalCount`, the number of times the value was updated inside the period.
    TotalCount,
}

/// An `aggrPeriodDuration` value (NGSI-LD clause 4.5.19.1): a non-negative ISO 8601 duration in the
/// designator format.
///
/// The same value can arrive in a query string or in the `AggregationParams` of a `Query` body
/// (clause 5.2.44), and both are read by this one parser, so the two places cannot disagree about
/// what a period is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AggregationPeriod(iso::Duration);

impl AggregationPeriod {
    /// The period, in the units it was written in.
    #[must_use]
    pub const fn duration(self) -> iso::Duration {
        self.0
    }
}

// Not derivable: a value `iso::Duration` refuses is an unknown value of this parameter, not a
// duration error of its own.
impl FromStr for AggregationPeriod {
    type Err = QueryError;

    /// Reads one `aggrPeriodDuration` value.
    ///
    /// The reading is ISO 8601-1's format with designators and nothing else. It refuses a sign,
    /// since a period is a length of time and clause 4.5.19.1 gives it none; the combined date and
    /// time alternative (`P0001-02-03T04:05:06`) that clause excludes; lowercase designators, weeks
    /// beside other units and trailing text, none of which ISO 8601 writes. A broker that reads one
    /// of those its own way would otherwise aggregate over a period Libra did not check.
    fn from_str(value: &str) -> Result<Self, QueryError> {
        value.parse().map(Self).map_err(|_| QueryError::UnknownValue {
            name: ParameterName::AGGR_PERIOD_DURATION,
            value: value.to_owned(),
        })
    }
}

impl QueryParameters {
    /// The aggregation methods the query asks for.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError::UnknownValue`] for a method NGSI-LD clause 4.5.19.1 does not define.
    /// A method Libra cannot name is one no aggregation restriction can be checked against.
    pub fn aggregation_methods(&self) -> Result<Vec<AggregationMethod>, QueryError> {
        let Some(value) = self.get(&ParameterName::AGGR_METHODS) else {
            return Ok(Vec::new());
        };

        value
            .split(',')
            .map(str::trim)
            .filter(|piece| !piece.is_empty())
            .map(|piece| {
                AggregationMethod::from_str(piece).map_err(|_| QueryError::UnknownValue {
                    name: ParameterName::AGGR_METHODS,
                    value: piece.to_owned(),
                })
            })
            .collect()
    }

    /// The aggregation period the query asks for.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError::UnknownValue`] for a value that is not an ISO 8601 duration in the
    /// format NGSI-LD clause 4.5.19.1 allows, including trailing text after one.
    pub fn aggregation_period(&self) -> Result<Option<AggregationPeriod>, QueryError> {
        self.get(&ParameterName::AGGR_PERIOD_DURATION).map(AggregationPeriod::from_str).transpose()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        aggregation::{AggregationMethod, AggregationPeriod},
        error::QueryError,
        parameter_name::ParameterName,
        parameters::QueryParameters,
    };
    use pretty_assertions::assert_eq;
    use std::str::FromStr;

    fn query(source: &str) -> QueryParameters {
        QueryParameters::parse(source).expect("the test query should parse")
    }

    #[test]
    fn every_method_is_read_by_its_specification_spelling() {
        let methods = query("aggrMethods=avg,distinctCount,max,min,stddev,sum,sumsq,totalCount").aggregation_methods();

        assert_eq!(
            methods,
            Ok(vec![
                AggregationMethod::Avg,
                AggregationMethod::DistinctCount,
                AggregationMethod::Max,
                AggregationMethod::Min,
                AggregationMethod::StdDev,
                AggregationMethod::Sum,
                AggregationMethod::SumSq,
                AggregationMethod::TotalCount,
            ])
        );
    }

    #[test]
    fn a_method_displays_as_the_specification_spells_it() {
        assert_eq!(AggregationMethod::DistinctCount.to_string(), "distinctCount");
        assert_eq!(AggregationMethod::SumSq.to_string(), "sumsq");
    }

    #[test]
    fn an_unknown_method_is_refused_rather_than_dropped() {
        assert_eq!(
            query("aggrMethods=max,median").aggregation_methods(),
            Err(QueryError::UnknownValue {
                name: ParameterName::AGGR_METHODS,
                value: "median".to_owned()
            })
        );
    }

    #[test]
    fn no_methods_is_an_empty_list_and_empty_pieces_are_not_methods() {
        assert_eq!(query("type=T").aggregation_methods(), Ok(Vec::new()));
        assert_eq!(
            query("aggrMethods=max,,min").aggregation_methods(),
            Ok(vec![AggregationMethod::Max, AggregationMethod::Min])
        );
    }

    /// A period read from `source`, written back in its canonical form.
    fn canonical(source: &str) -> Result<String, QueryError> {
        AggregationPeriod::from_str(source).map(|period| period.duration().to_string())
    }

    #[test]
    fn a_designated_duration_is_read() {
        let period = |source: &str| {
            query(source)
                .aggregation_period()
                .map(|period| period.map(|period| period.duration().to_string()))
        };

        assert_eq!(period("aggrPeriodDuration=P2W"), Ok(Some("P2W".to_owned())));
        assert_eq!(period("aggrPeriodDuration=PT4M"), Ok(Some("PT4M".to_owned())));
        assert_eq!(period("aggrPeriodDuration=P1Y2M3DT4H5M6S"), Ok(Some("P1Y2M3DT4H5M6S".to_owned())));
    }

    #[test]
    fn a_fraction_on_the_last_component_is_read_exactly() {
        assert_eq!(canonical("P1.5D"), Ok("P1.5D".to_owned()));
        assert_eq!(canonical("PT0,25H"), Ok("PT0.25H".to_owned()));
    }

    #[test]
    fn what_iso_8601_does_not_write_is_refused() {
        for value in ["pt1h", "P1d", "+PT1H", "P1W2D", "P1.5DT2H"] {
            assert!(canonical(value).is_err(), "{value}");
        }
    }

    #[test]
    fn a_zero_duration_is_valid() {
        // Clause 4.5.19.1: a duration of zero spans the whole time range of the temporal query.
        assert!(query("aggrPeriodDuration=PT0S").aggregation_period().is_ok_and(|period| period.is_some()));
    }

    #[test]
    fn the_combined_date_and_time_form_is_refused() {
        for value in ["P0001-02-03T04:05:06", "P00010203T040506"] {
            assert!(query(&format!("aggrPeriodDuration={value}")).aggregation_period().is_err(), "{value}");
        }
    }

    #[test]
    fn trailing_text_after_a_duration_is_refused() {
        assert!(query("aggrPeriodDuration=PT1Hx").aggregation_period().is_err());
        assert!(query("aggrPeriodDuration=4M").aggregation_period().is_err());
    }

    #[test]
    fn the_friendly_format_is_not_an_iso_duration() {
        assert!(query("aggrPeriodDuration=1%20hour").aggregation_period().is_err());
    }

    #[test]
    fn a_negative_period_is_refused() {
        assert!(query("aggrPeriodDuration=-PT1H").aggregation_period().is_err());
    }

    #[test]
    fn no_period_is_none() {
        assert!(query("type=T").aggregation_period().is_ok_and(|period| period.is_none()));
    }

    #[test]
    fn a_period_written_in_a_body_is_read_by_the_query_string_parser() {
        assert_eq!(canonical("PT1H"), Ok("PT1H".to_owned()));
        assert_eq!(canonical("P2W"), Ok("P2W".to_owned()));

        for refused in ["1 hour", "-PT1H", "P0001-02-03T04:05:06", "PT1Hx"] {
            assert_eq!(
                canonical(refused),
                Err(QueryError::UnknownValue {
                    name: ParameterName::AGGR_PERIOD_DURATION,
                    value: refused.to_owned()
                }),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_method_is_read_from_a_policy_by_its_specification_spelling() {
        let methods: Vec<AggregationMethod> =
            serde_json::from_str(r#"["avg","distinctCount","max","min","stddev","sum","sumsq","totalCount"]"#).expect("the methods should parse");

        assert_eq!(methods.len(), 8);
        assert!(serde_json::from_str::<AggregationMethod>(r#""median""#).is_err());
        assert!(serde_json::from_str::<AggregationMethod>(r#""TotalCount""#).is_err());
        assert!(serde_json::from_str::<AggregationMethod>(r#""stdDev""#).is_err());
    }
}
