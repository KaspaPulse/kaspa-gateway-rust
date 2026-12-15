//! Native scoped-stream RPC operation authorization.
//! mTLS establishes identity, not permission. The primary loopback listener
//! retains its original dispatch. Scoped observers never submit blocks or
//! transactions, alter peers, administer the node, or request mining templates.
//! An explicitly approved Testnet10 mining peer has only three extra methods;
//! their live network/sync gate is evaluated against the same RPC core service.
use kaspa_grpc_core::{ops::KaspadPayloadOps as Op,protowire::{KaspadRequest,kaspad_request::Payload}};
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum ScopedRpcAccess { Observer, Testnet10Mining }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Decision { Allow, RequireSyncedTestnet10, Deny }

pub(crate) fn operation_decision(access:ScopedRpcAccess,op:Op)->Decision{
    match op{
        Op::GetInfo|Op::GetServerInfo|Op::GetCurrentNetwork|Op::GetSyncStatus|Op::Ping|Op::NotifyNewBlockTemplate=>Decision::Allow,
        Op::GetBlockTemplate|Op::SubmitBlock|Op::GetCurrentBlockColor
            if access==ScopedRpcAccess::Testnet10Mining=>Decision::RequireSyncedTestnet10,
        _=>Decision::Deny,
    }
}
pub(crate) fn request_decision(access:ScopedRpcAccess,request:&KaspadRequest)->Decision{
    let Some(payload)=request.payload.as_ref()else{return Decision::Deny;};
    if let Payload::SubmitBlockRequest(block)=payload{
        if block.allow_non_daa_blocks||block.block.is_none(){return Decision::Deny;}
    }
    operation_decision(access,payload.into())
}
pub(crate) fn mining_network_allowed(network:&str,unsafe_rpc:bool,unsynced_mining:bool)->bool{
    network=="testnet-10"&&!unsafe_rpc&&!unsynced_mining
}
pub(crate) fn live_mining_gate(network:&str,synced:bool)->bool{
    network=="testnet-10"&&synced
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn observer_handshake_and_readiness_allowed(){
        for op in [Op::GetInfo,Op::GetServerInfo,Op::GetCurrentNetwork,Op::GetSyncStatus,Op::Ping,Op::NotifyNewBlockTemplate]{
            assert_eq!(operation_decision(ScopedRpcAccess::Observer,op),Decision::Allow);
            assert_eq!(operation_decision(ScopedRpcAccess::Testnet10Mining,op),Decision::Allow);
        }
    }
    #[test]fn observer_never_gets_mining_capability(){
        for op in [Op::GetBlockTemplate,Op::SubmitBlock,Op::GetCurrentBlockColor]{
            assert_eq!(operation_decision(ScopedRpcAccess::Observer,op),Decision::Deny);
        }
    }
    #[test]fn miner_methods_require_live_gate(){
        for op in [Op::GetBlockTemplate,Op::SubmitBlock,Op::GetCurrentBlockColor]{
            assert_eq!(operation_decision(ScopedRpcAccess::Testnet10Mining,op),Decision::RequireSyncedTestnet10);
        }
    }
    #[test]fn administrative_wallet_and_unqualified_methods_denied_for_both(){
        for access in [ScopedRpcAccess::Observer,ScopedRpcAccess::Testnet10Mining]{
            for op in [Op::Shutdown,Op::AddPeer,Op::Ban,Op::Unban,Op::ResolveFinalityConflict,
                Op::SubmitTransaction,Op::SubmitTransactionReplacement,Op::GetBalancesByAddresses,
                Op::GetUtxosByAddresses,Op::NotifyUtxosChanged,Op::GetSystemInfo,Op::GetBlocks]{
                assert_eq!(operation_decision(access,op),Decision::Deny);
            }
        }
    }
    #[test]fn empty_payload_and_non_daa_submission_denied(){
        use kaspa_grpc_core::protowire::SubmitBlockRequestMessage;
        let empty=KaspadRequest{ id:1,payload:None };
        assert_eq!(request_decision(ScopedRpcAccess::Testnet10Mining,&empty),Decision::Deny);
        let req=KaspadRequest{id:2,payload:Some(Payload::SubmitBlockRequest(SubmitBlockRequestMessage{
            block:None,allow_non_daa_blocks:true
        }))};
        assert_eq!(request_decision(ScopedRpcAccess::Testnet10Mining,&req),Decision::Deny);
        let req=KaspadRequest{id:3,payload:Some(Payload::SubmitBlockRequest(SubmitBlockRequestMessage{
            block:Some(Default::default()),allow_non_daa_blocks:true
        }))};
        assert_eq!(request_decision(ScopedRpcAccess::Testnet10Mining,&req),Decision::Deny);
        let req=KaspadRequest{id:4,payload:Some(Payload::SubmitBlockRequest(SubmitBlockRequestMessage{
            block:Some(Default::default()),allow_non_daa_blocks:false
        }))};
        assert_eq!(request_decision(ScopedRpcAccess::Testnet10Mining,&req),Decision::RequireSyncedTestnet10);
    }
    #[test]fn mining_requires_actual_testnet10_and_synced(){
        for net in ["mainnet","testnet-13","devnet","simnet","testnet10",""]{
            assert!(!mining_network_allowed(net,false,false));assert!(!live_mining_gate(net,true));
        }
        assert!(mining_network_allowed("testnet-10",false,false));
        assert!(!mining_network_allowed("testnet-10",true,false));
        assert!(!mining_network_allowed("testnet-10",false,true));
        assert!(live_mining_gate("testnet-10",true));assert!(!live_mining_gate("testnet-10",false));
    }
}