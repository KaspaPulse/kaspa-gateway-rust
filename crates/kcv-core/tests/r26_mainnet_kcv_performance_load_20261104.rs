//! Bounded, offline Mainnet covenant explorer load test using real KIP-20
//! genesis data. No external indexer requests and no production data mutations.
use kcv_core::{CoreVerificationError, compute_covenant_id};
use kcv_types::{CovenantId, GenesisOutput, Outpoint, ScriptPublicKey};
use std::time::Instant;
const BASELINE: &str = "f817e29db006b747489493ac168f386afcae82a741cc133002996e41e89a5752";
fn hash32(value: &str) -> [u8; 32] {
    hex::decode(value)
        .expect("valid canonical hex")
        .try_into()
        .expect("32 bytes")
}
fn fixture() -> (Outpoint, Vec<GenesisOutput>) {
    let auth = Outpoint {
        transaction_id: hash32("018219ebca34717b10203db57d71ba3b61c3b265a909ccb248bc01c0457b13c8"),
        index: 1,
    };
    let rows = [
        (
            0,
            "aa2063bb08c6f101c5a01b4898342f1e36bbc2ed3674e77349b1513711dba55ba04f87",
        ),
        (
            1,
            "aa206204c471522d0d57ed941a78096cf03b4826cb4f0f86f6660c68ac692d5f19c687",
        ),
    ]
    .map(|(index, script)| GenesisOutput {
        index,
        value: 30_000_000,
        script_public_key: ScriptPublicKey {
            version: 0,
            script: hex::decode(script).expect("real script"),
        },
    });
    (auth, rows.into_iter().collect())
}
#[test]
fn mainnet_kcv_genesis_load_and_mutation_gate_3000_offline_calls() {
    let (out, rows) = fixture();
    let expected = CovenantId(hash32(BASELINE));
    let started = Instant::now();
    for i in 0..1500u32 {
        let got = compute_covenant_id(out, &rows).expect("canonical hash");
        assert_eq!(got, expected, "valid case {i}");
    }
    let valid_elapsed = started.elapsed();
    let mutation_start = Instant::now();
    let mut changed = rows.clone();
    for i in 0..1500usize {
        changed[0].script_public_key.script[5] ^= (i as u8).wrapping_add(1);
        if changed[0].script_public_key.script[5] == rows[0].script_public_key.script[5] {
            changed[0].script_public_key.script[5] ^= 1;
        }
        assert_ne!(
            compute_covenant_id(out, &changed).expect("changed hash"),
            expected,
            "tampered output {i}"
        );
        changed[0].script_public_key.script[5] = rows[0].script_public_key.script[5];
    }
    let mutate_elapsed = mutation_start.elapsed();
    let cap_start = Instant::now();
    for _ in 0..150usize {
        let mut invalid = rows.clone();
        invalid[1].index = invalid[0].index;
        assert!(matches!(
            compute_covenant_id(out, &invalid),
            Err(CoreVerificationError::OutputIndicesNotStrictlyIncreasing { .. })
        ));
    }
    println!(
        "R26_KCV_LOCAL_LOAD_VALID_1500_MS={:.3} MUTATED_1500_MS={:.3} REJECT_150_MS={:.3} TOTAL_CHECKS=3150",
        valid_elapsed.as_secs_f64() * 1000.0,
        mutate_elapsed.as_secs_f64() * 1000.0,
        cap_start.elapsed().as_secs_f64() * 1000.0
    );
}
