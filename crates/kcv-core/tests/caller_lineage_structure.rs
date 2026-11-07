//! This test suite deliberately uses caller-owned synthetic transaction IDs.
//! A PASS means structural consistency, not chain acceptance, KSAFE or proof.
use kaspa_consensus_core::{
    Hash,
    tx::{CovenantBinding, ScriptPublicKey, TransactionOutpoint, TransactionOutput},
};
use kcv_core::{
    ContinuationStructureErrorV1, ContinuationStructureEvidenceV1,
    lineage_structure::{
        CallerLineageStepV1, CallerLineageStructureErrorV1 as Error,
        HARD_MAX_CALLER_LINEAGE_STEPS_V1, validate_caller_lineage_structure_v1,
    },
};

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}
fn output(value: u64, id: Hash, auth_input: u16) -> TransactionOutput {
    TransactionOutput::with_covenant(
        value,
        ScriptPublicKey::from_vec(0, vec![0x51, value as u8]),
        Some(CovenantBinding::new(auth_input, id)),
    )
}

struct Fixture {
    anchor: TransactionOutpoint,
    child1: TransactionOutpoint,
    child2: TransactionOutpoint,
    parent: TransactionOutput,
    middle: TransactionOutput,
    last: TransactionOutput,
    id: Hash,
}

impl Fixture {
    fn new() -> Self {
        let id = hash(0x88);
        Self {
            anchor: TransactionOutpoint::new(hash(1), 1),
            child1: TransactionOutpoint::new(hash(2), 0),
            child2: TransactionOutpoint::new(hash(3), 0),
            parent: output(10, id, 1),
            middle: output(9, id, 0),
            last: output(8, id, 0),
            id,
        }
    }

    fn steps(&self) -> [CallerLineageStepV1<'_>; 2] {
        [
            CallerLineageStepV1 {
                structure: ContinuationStructureEvidenceV1 {
                    parent_outpoint: &self.anchor,
                    child_authorizing_prevout: &self.anchor,
                    parent_output: &self.parent,
                    spent_utxo_covenant_id: Some(self.id),
                    child_output: &self.middle,
                    child_authorizing_input_index: 0,
                    child_input_count: 2,
                    child_transaction_version: 1,
                },
                child_outpoint: &self.child1,
            },
            CallerLineageStepV1 {
                structure: ContinuationStructureEvidenceV1 {
                    parent_outpoint: &self.child1,
                    child_authorizing_prevout: &self.child1,
                    parent_output: &self.middle,
                    spent_utxo_covenant_id: Some(self.id),
                    child_output: &self.last,
                    child_authorizing_input_index: 0,
                    child_input_count: 2,
                    child_transaction_version: 1,
                },
                child_outpoint: &self.child2,
            },
        ]
    }
}

#[test]
fn accepts_two_consistent_caller_links_but_does_not_authenticate_chain() {
    let f = Fixture::new();
    assert_eq!(validate_caller_lineage_structure_v1(&f.steps()), Ok(()));
}

#[test]
fn refuses_empty_and_bounded_depth_before_scanning() {
    assert_eq!(validate_caller_lineage_structure_v1(&[]), Err(Error::Empty));
    let f = Fixture::new();
    let too_long = vec![f.steps()[0]; HARD_MAX_CALLER_LINEAGE_STEPS_V1 + 1];
    assert_eq!(
        validate_caller_lineage_structure_v1(&too_long),
        Err(Error::TooMany {
            count: HARD_MAX_CALLER_LINEAGE_STEPS_V1 + 1,
            limit: HARD_MAX_CALLER_LINEAGE_STEPS_V1
        })
    );
}

#[test]
fn refuses_reordered_or_disconnected_prevouts() {
    let f = Fixture::new();
    let [a, b] = f.steps();
    assert_eq!(
        validate_caller_lineage_structure_v1(&[b, a]),
        // Reordering reuses the original parent outpoint as a created output.
        Err(Error::RepeatedOutpoint { step: 1 })
    );
    let bad_end = TransactionOutpoint::new(hash(7), 0);
    let tampered = CallerLineageStepV1 {
        child_outpoint: &bad_end,
        ..a
    };
    assert_eq!(
        validate_caller_lineage_structure_v1(&[tampered, b]),
        Err(Error::DisconnectedOutpoint { step: 1 })
    );
}

#[test]
fn refuses_modified_intermediate_output_even_if_covenant_id_is_unchanged() {
    let f = Fixture::new();
    let [a, b] = f.steps();
    let altered = output(100, f.id, 0);
    let altered_b = CallerLineageStepV1 {
        structure: ContinuationStructureEvidenceV1 {
            parent_output: &altered,
            ..b.structure
        },
        ..b
    };
    assert_eq!(
        validate_caller_lineage_structure_v1(&[a, altered_b]),
        Err(Error::DisconnectedOutputContents { step: 1 })
    );
}

#[test]
fn refuses_cycle_or_repeated_created_outpoint() {
    let f = Fixture::new();
    let [a, b] = f.steps();
    let cycle = CallerLineageStepV1 {
        child_outpoint: &f.anchor,
        ..a
    };
    assert_eq!(
        validate_caller_lineage_structure_v1(&[cycle]),
        Err(Error::RepeatedOutpoint { step: 0 })
    );
    assert_eq!(
        validate_caller_lineage_structure_v1(&[a, b, b]),
        Err(Error::RepeatedOutpoint { step: 2 })
    );
}

#[test]
fn carries_forward_per_step_covenant_validation_fail_closed() {
    let f = Fixture::new();
    let [a, b] = f.steps();
    let corrupted = output(8, hash(0xee), 0);
    let bad = CallerLineageStepV1 {
        structure: ContinuationStructureEvidenceV1 {
            child_output: &corrupted,
            ..b.structure
        },
        ..b
    };
    assert_eq!(
        validate_caller_lineage_structure_v1(&[a, bad]),
        Err(Error::InvalidStep {
            step: 1,
            reason: ContinuationStructureErrorV1::ChildCovenantMismatch
        })
    );
}

#[test]
fn accepts_exact_64_step_admission_cap_and_rejects_late_cycle() {
    let id = hash(0x88);
    let anchors: Vec<_> = (0..=HARD_MAX_CALLER_LINEAGE_STEPS_V1)
        .map(|i| TransactionOutpoint::new(hash((i + 1) as u8), 0))
        .collect();
    let outputs: Vec<_> = (0..=HARD_MAX_CALLER_LINEAGE_STEPS_V1)
        .map(|i| output(1_000 - i as u64, id, 0))
        .collect();
    let mut steps: Vec<_> = (0..HARD_MAX_CALLER_LINEAGE_STEPS_V1)
        .map(|i| CallerLineageStepV1 {
            structure: ContinuationStructureEvidenceV1 {
                parent_outpoint: &anchors[i],
                child_authorizing_prevout: &anchors[i],
                parent_output: &outputs[i],
                spent_utxo_covenant_id: Some(id),
                child_output: &outputs[i + 1],
                child_authorizing_input_index: 0,
                child_input_count: 1,
                child_transaction_version: 1,
            },
            child_outpoint: &anchors[i + 1],
        })
        .collect();
    assert_eq!(validate_caller_lineage_structure_v1(&steps), Ok(()));
    let last = steps.len() - 1;
    steps[last].child_outpoint = &anchors[0];
    assert_eq!(
        validate_caller_lineage_structure_v1(&steps),
        Err(Error::RepeatedOutpoint { step: last })
    );
}
