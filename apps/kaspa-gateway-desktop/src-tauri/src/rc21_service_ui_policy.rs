//! V9 explicit QA-only controls. Never infer authorization from installed service status.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum State{Missing,Stopped,Running,Transition,Unknown}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Access{pub start:bool,pub stop:bool}
pub fn access(state:State,exact_binding:bool,start_preflight:bool,stop_owner:bool,dependent_stopped:bool)->Access{
    Access{start:state==State::Stopped&&exact_binding&&start_preflight,
           stop:state==State::Running&&exact_binding&&stop_owner&&dependent_stopped}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exhaustive_access_matrix_is_fail_closed() {
        for state in [State::Missing, State::Stopped, State::Running, State::Transition, State::Unknown] {
            for mask in 0u8..16 {
                let exact = mask & 1 != 0;
                let preflight = mask & 2 != 0;
                let owner = mask & 4 != 0;
                let dependent_stopped = mask & 8 != 0;
                let actual = access(state, exact, preflight, owner, dependent_stopped);
                assert_eq!(actual.start, state == State::Stopped && exact && preflight);
                assert_eq!(actual.stop, state == State::Running && exact && owner && dependent_stopped);
                assert!(!(actual.start && actual.stop));
            }
        }
    }
    #[test]fn never_control_absent_transitional_unknown_or_unapproved(){
        for state in [State::Missing,State::Transition,State::Unknown]{
            assert_eq!(access(state,true,true,true,true),Access{start:false,stop:false});
        }
        for state in [State::Stopped,State::Running]{
            assert_eq!(access(state,false,true,true,true),Access{start:false,stop:false});
        }
    }
    #[test]fn starts_only_after_preflight_and_stops_only_owned_without_dependents(){
        assert_eq!(access(State::Stopped,true,true,false,false),Access{start:true,stop:false});
        assert!(!access(State::Stopped,true,false,true,true).start);
        assert_eq!(access(State::Running,true,false,true,true),Access{start:false,stop:true});
        assert!(!access(State::Running,true,true,false,true).stop);
        assert!(!access(State::Running,true,true,true,false).stop);
    }
}
