//! `EdgeScoreDetail` — the `score=<f64>` provenance-detail codec.
//!
//! The CLASS of an edge rides the fact's provenance class; the SCORE the
//! class was obtained with rides the detail, because a class without its
//! score cannot be published as a confidence — and the graph publishes the
//! confidence of every edge it holds.
//!
//! This module is the ONE codec for that convention:
//!
//! - [`encode`](EdgeScoreDetail::encode) — forward (producer side).
//! - [`decode`](EdgeScoreDetail::decode) — inverse (consumer side); it
//!   returns `None` for a detail that carries no score, and there is NO
//!   silent fallback: the caller says what it does with an edge whose
//!   score it does not know (E38.1 loud-fallback rule).

use crate::domain::services::{ConfidenceRules, ExtractionContext};
use crate::domain::value_objects::Provenance;

/// The `score=<f64>` provenance-detail convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeScoreDetail;

impl EdgeScoreDetail {
    /// The detail prefix that carries the score.
    pub const PREFIX: &str = "score=";

    /// Encodes `score` as the `score=<f64>` provenance detail.
    pub fn encode(score: f64) -> String {
        format!("{}{}", Self::PREFIX, score)
    }

    /// Decodes a provenance detail onto the score it carries.
    ///
    /// The detail may carry more than the score —the tier attestation
    /// appends its own pairs to it— so the score is looked up among the
    /// pairs of the detail and not at its head.
    pub fn decode(detail: &str) -> Option<f64> {
        detail.split_whitespace().find_map(|pair| {
            let value = pair.strip_prefix(Self::PREFIX)?;
            value.parse::<f64>().ok()
        })
    }

    /// The confidence an edge of this class is published with.
    ///
    /// The class says how the edge was obtained and the score says how
    /// sure the reader was; the domain's rules decide what the pair is
    /// worth, and they are the only place a confidence is assigned.
    ///
    /// An edge whose detail carries no score is published with the worth
    /// the rules give its class: the rules know what a class is worth
    /// without a score. A score the rules refuse —a `NaN`, an infinite
    /// one, one outside `[0.0, 1.0]`— yields `None`, and the caller says
    /// what it does with an edge it cannot price.
    pub fn confidence_of(class: Provenance, detail: Option<&str>) -> Option<f64> {
        let score = detail.and_then(Self::decode).unwrap_or(1.0);
        ConfidenceRules::new()
            .assign(ExtractionContext::from_provenance(class, score))
            .ok()
            .map(|(_, confidence)| confidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_score_round_trips_through_the_detail() {
        let detail = EdgeScoreDetail::encode(0.6);
        assert_eq!(detail, "score=0.6");
        assert_eq!(EdgeScoreDetail::decode(&detail), Some(0.6));
    }

    #[test]
    fn a_detail_without_a_score_decodes_to_nothing() {
        assert_eq!(EdgeScoreDetail::decode("kind=Function"), None);
        assert_eq!(EdgeScoreDetail::decode(""), None);
    }

    #[test]
    fn an_extracted_edge_is_worth_one() {
        assert_eq!(
            EdgeScoreDetail::confidence_of(Provenance::Extracted, None),
            Some(1.0)
        );
    }

    #[test]
    fn an_inferred_edge_is_worth_the_score_it_carries() {
        let detail = EdgeScoreDetail::encode(0.6);
        assert_eq!(
            EdgeScoreDetail::confidence_of(Provenance::Inferred, Some(&detail)),
            Some(0.6)
        );
    }

    #[test]
    fn a_score_is_found_among_the_pairs_of_the_detail() {
        assert_eq!(
            EdgeScoreDetail::decode("score=0.8 tier=S0 provider=rust-analyzer"),
            Some(0.8)
        );
    }
}
