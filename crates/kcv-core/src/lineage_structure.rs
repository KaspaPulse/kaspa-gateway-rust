//! Bounded sequence validation for *caller-supplied* KIP-20 continuation evidence.
//!
//! This does not validate that a transaction exists on-chain or is accepted,
//! that a UTXO is unspent, or that a covenant program (KSAFE/scripts) executes.
//! Treat a positive result only as "supplied structures are mutually consistent".
use kaspa_consensus_core::tx::{TransactionOutpoint, TransactionOutput};

use crate::{
    ContinuationStructureErrorV1, ContinuationStructureEvidenceV1,
    validate_continuation_structure_v1,
};

/// Admission cap for a local structural scan; not a consensus/KIP depth rule.
pub const HARD_MAX_CALLER_LINEAGE_STEPS_V1: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct CallerLineageStepV1<'a> {
    /// Preexisting per-transition evidence; all bytes originate from a caller.
    pub structure: ContinuationStructureEvidenceV1<'a>,
    /// Caller-asserted outpoint where the child output is created.
    /// No transaction-hash authentication is implied by this field.
    pub child_outpoint: &'a TransactionOutpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerLineageStructureErrorV1 {
    Empty,
    TooMany {
        count: usize,
        limit: usize,
    },
    InvalidStep {
        step: usize,
        reason: ContinuationStructureErrorV1,
    },
    DisconnectedOutpoint {
        step: usize,
    },
    DisconnectedOutputContents {
        step: usize,
    },
    RepeatedOutpoint {
        step: usize,
    },
}

/// Validate only that a bounded list of caller-supplied structures forms
/// a continuous, non-repeating sequence of outpoints and output contents.
///
/// In particular, this **does not** authenticate the caller's child transaction
/// hashes, network membership, signatures, scripts, KSAFE, or state transitions.
pub fn validate_caller_lineage_structure_v1(
    steps: &[CallerLineageStepV1<'_>],
) -> Result<(), CallerLineageStructureErrorV1> {
    if steps.is_empty() {
        return Err(CallerLineageStructureErrorV1::Empty);
    }
    if steps.len() > HARD_MAX_CALLER_LINEAGE_STEPS_V1 {
        return Err(CallerLineageStructureErrorV1::TooMany {
            count: steps.len(),
            limit: HARD_MAX_CALLER_LINEAGE_STEPS_V1,
        });
    }

    let initial_parent = steps[0].structure.parent_outpoint;
    for (index, step) in steps.iter().enumerate() {
        validate_continuation_structure_v1(step.structure).map_err(|reason| {
            CallerLineageStructureErrorV1::InvalidStep {
                step: index,
                reason,
            }
        })?;

        if step.child_outpoint == initial_parent
            || step.child_outpoint == step.structure.parent_outpoint
            || steps[..index]
                .iter()
                .any(|prior| prior.child_outpoint == step.child_outpoint)
        {
            return Err(CallerLineageStructureErrorV1::RepeatedOutpoint { step: index });
        }

        if index > 0 {
            let previous = &steps[index - 1];
            if previous.child_outpoint != step.structure.parent_outpoint {
                return Err(CallerLineageStructureErrorV1::DisconnectedOutpoint { step: index });
            }
            if !same_output(
                previous.structure.child_output,
                step.structure.parent_output,
            ) {
                return Err(CallerLineageStructureErrorV1::DisconnectedOutputContents {
                    step: index,
                });
            }
        }
    }
    Ok(())
}

fn same_output(left: &TransactionOutput, right: &TransactionOutput) -> bool {
    left.value == right.value
        && left.script_public_key == right.script_public_key
        && left.covenant == right.covenant
}
