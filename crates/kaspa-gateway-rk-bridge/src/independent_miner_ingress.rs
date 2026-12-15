//! V28: bounded, scoped ingress for a future private inherited worker pipe.
//! This is NOT an authentication mechanism. Only the verified native child
//! may construct this adapter from its own mailbox after parent verification.
//! No filesystem endpoint, listener, automatic mining, or UI registration.
use crate::independent_miner_control::{EngineId, Limits};
use crate::independent_miner_mailbox::{MailboxError, OperatorMailbox, Receipt};
use crate::independent_miner_session::{Network, Operation, OperatorRequest, OwnerScope};
use std::io::BufRead;
use std::time::Instant;

pub const MAX_FRAME: usize = 512;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngressError { Invalid, WrongOwner, TooLarge, Truncated, Io, Closed, Mailbox(MailboxError) }

fn number<T: std::str::FromStr>(s: &str) -> Result<T, IngressError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IngressError::Invalid);
    }
    s.parse().map_err(|_| IngressError::Invalid)
}
fn engine(s: &str) -> Result<EngineId, IngressError> {
    if s == "cpu" { return Ok(EngineId::Cpu); }
    if s.starts_with("GPU-") && s.len() > 4 && s.len() <= 80 &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Ok(EngineId::Gpu(s.to_owned()));
    }
    Err(IngressError::Invalid)
}

/// Exact wire scope + sequence; the mailbox owns sequencing and admission.
/// KGW1 testnet10 PID EPOCH SEQUENCE OP [ARGS], one LF-terminated ASCII frame.
pub fn decode(frame: &[u8], scope: OwnerScope) -> Result<OperatorRequest, IngressError> {
    if frame.len() > MAX_FRAME { return Err(IngressError::TooLarge); }
    if scope.network != Network::Testnet10 || scope.worker_pid == 0 || scope.bridge_epoch == 0 {
        return Err(IngressError::WrongOwner);
    }
    let line = std::str::from_utf8(frame).map_err(|_| IngressError::Invalid)?;
    let line = line.strip_suffix('\n').ok_or(IngressError::Truncated)?;
    if !line.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
        return Err(IngressError::Invalid);
    }
    let p: Vec<_> = line.split(' ').collect();
    if p.len() < 6 || p.iter().any(|x| x.is_empty()) || p[0] != "KGW1" {
        return Err(IngressError::Invalid);
    }
    if p[1] != "testnet10" || number::<u32>(p[2])? != scope.worker_pid ||
        number::<u64>(p[3])? != scope.bridge_epoch {
        return Err(IngressError::WrongOwner);
    }
    let sequence = number::<u64>(p[4])?;
    if sequence == 0 { return Err(IngressError::Invalid); }
    let operation = match &p[5..] {
        ["enable", id] => Operation::Enable { engine: engine(id)?, enabled: true },
        ["disable", id] => Operation::Enable { engine: engine(id)?, enabled: false },
        ["select", a] => Operation::Select { engines: vec![engine(a)?] },
        ["select", a, b] => {
            let a = engine(a)?; let b = engine(b)?;
            if a == b { return Err(IngressError::Invalid); }
            Operation::Select { engines: vec![a, b] }
        }
        ["start-cpu", n] => {
            let threads = number::<u16>(n)?;
            if threads.to_string() != *n || !(1..=256).contains(&threads) { return Err(IngressError::Invalid); }
            Operation::StartCpu { threads }
        }
        ["cpu-threads", n] => {
            let threads = number::<u16>(n)?;
            if threads == 0 || threads > 256 { return Err(IngressError::Invalid); }
            Operation::SetLimits { engine: EngineId::Cpu, limits: Limits::Cpu { threads } }
        }
        ["stop-all"] => Operation::StopAll,
        ["retry-stop", id] => Operation::RetryStop { engine: engine(id)? },
        _ => return Err(IngressError::Invalid),
    };
    Ok(OperatorRequest { scope, sequence, operation })
}

/// Read at most MAX_FRAME bytes, including LF. Oversized or partial frames
/// are terminal; callers must not attempt to resynchronize the stream.
pub fn read_frame<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, IngressError> {
    let mut frame = Vec::with_capacity(MAX_FRAME);
    loop {
        let buf = reader.fill_buf().map_err(|_| IngressError::Io)?;
        if buf.is_empty() {
            return if frame.is_empty() { Ok(None) } else { Err(IngressError::Truncated) };
        }
        let end = buf.iter().position(|b| *b == b'\n');
        let count = end.map(|n| n + 1).unwrap_or(buf.len());
        if count > MAX_FRAME - frame.len() { return Err(IngressError::TooLarge); }
        frame.extend_from_slice(&buf[..count]);
        reader.consume(count);
        if end.is_some() { return Ok(Some(frame)); }
        if frame.len() == MAX_FRAME { return Err(IngressError::TooLarge); }
    }
}

/// The authenticated pipe lifetime owns this capability. EOF/error/drop
/// permanently disarms the owner. A receipt is admission only, not a start.
pub struct WorkerIngress {
    scope: OwnerScope,
    operator: OperatorMailbox,
    closed: bool,
}
impl WorkerIngress {
    pub fn new(operator: OperatorMailbox) -> Result<Self, IngressError> {
        let scope = operator.scope();
        if scope.network != Network::Testnet10 || scope.worker_pid == 0 || scope.bridge_epoch == 0 {
            operator.close();
            return Err(IngressError::WrongOwner);
        }
        Ok(Self { scope, operator, closed: false })
    }
    pub fn close(&mut self) { self.closed = true; self.operator.close(); }
    pub fn receive<R: BufRead>(&mut self, reader: &mut R) -> Result<Option<Receipt>, IngressError> {
        if self.closed { return Err(IngressError::Closed); }
        let frame = match read_frame(reader) {
            Ok(Some(frame)) => frame,
            Ok(None) => { self.close(); return Ok(None); }
            Err(e) => { self.close(); return Err(e); }
        };
        self.submit_frame(&frame).map(Some)
    }
    pub(crate) fn submit_frame(&mut self, frame:&[u8])->Result<Receipt,IngressError>{
        if self.closed{return Err(IngressError::Closed);}
        let request = match decode(frame, self.scope) {
            Ok(request) => request,
            Err(e) => { self.close(); return Err(e); }
        };
        match self.operator.submit(request, Instant::now()) {
            Ok(receipt) => Ok(receipt),
            Err(e) => { self.close(); Err(IngressError::Mailbox(e)) }
        }
    }
}
impl Drop for WorkerIngress { fn drop(&mut self) { self.close(); } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::independent_miner_control::{Capability, SafetyGate};
    use crate::independent_miner_mailbox::{channel, GateSample};
    use crate::independent_miner_session::OwnerSession;
    use std::io::{BufReader, Cursor};
    fn scope() -> OwnerScope { OwnerScope { network: Network::Testnet10, worker_pid: 42, bridge_epoch: 19 } }
    fn pair() -> (WorkerIngress, crate::independent_miner_mailbox::OwnerMailbox) {
        let mut session = OwnerSession::new(scope()).unwrap();
        session.register(EngineId::Cpu, Capability::Cpu { max_threads: 12 }, Limits::Cpu { threads: 1 }).unwrap();
        let (operator, owner) = channel(session);
        (WorkerIngress::new(operator).unwrap(), owner)
    }
    #[test] fn typed_operations() {
        let r = decode(b"KGW1 testnet10 42 19 1 select cpu GPU-abc\n", scope()).unwrap();
        assert_eq!(r.operation, Operation::Select { engines: vec![EngineId::Cpu, EngineId::Gpu("GPU-abc".into())] });
        for invalid in ["0","257","-1","03","1 extra","1.5"] {
            assert!(decode(format!("KGW1 testnet10 42 19 1 start-cpu {invalid}\n").as_bytes(),scope()).is_err());
        }
        assert_eq!(decode(b"KGW1 testnet10 42 19 1 start-cpu 3\n",scope()).unwrap().operation, Operation::StartCpu{threads:3});
        let r = decode(b"KGW1 testnet10 42 19 2 cpu-threads 3\n", scope()).unwrap();
        assert_eq!(r.operation, Operation::SetLimits { engine: EngineId::Cpu, limits: Limits::Cpu { threads: 3 } });
    }
    #[test] fn wrong_owner_rejected() {
        for frame in [b"KGW1 testnet10 43 19 1 stop-all\n".as_slice(), b"KGW1 testnet10 42 20 1 stop-all\n", b"KGW1 mainnet 42 19 1 stop-all\n"] {
            assert_eq!(decode(frame, scope()), Err(IngressError::WrongOwner));
        }
    }
    #[test] fn malformed_commands_rejected() {
        for frame in [b"KGW1 testnet10 42 19 0 stop-all\n".as_slice(), b"KGW1 testnet10 42 19 1 select cpu cpu\n", b"KGW1 testnet10 42 19 1 enable GPU-\n", b"KGW1 testnet10 42 19 1 stop-all extra\n", b"KGW1 testnet10 42 19 1 cpu-threads 0\n", b"KGW1 testnet10 42 19 1 stop-all\r\n"] {
            assert_eq!(decode(frame, scope()), Err(IngressError::Invalid));
        }
    }
    #[test] fn bounded_reader_and_partial_eof() {
        let mut reader = BufReader::with_capacity(8, Cursor::new(vec![b'x'; MAX_FRAME+1]));
        assert_eq!(read_frame(&mut reader), Err(IngressError::TooLarge));
        assert_eq!(read_frame(&mut Cursor::new(b"partial")), Err(IngressError::Truncated));
        assert_eq!(read_frame(&mut Cursor::new(b"")), Ok(None));
    }
    #[test] fn split_reads_and_back_to_back_frames() {
        let mut reader = BufReader::with_capacity(3, Cursor::new(b"a\nb\n"));
        assert_eq!(read_frame(&mut reader), Ok(Some(b"a\n".to_vec())));
        assert_eq!(read_frame(&mut reader), Ok(Some(b"b\n".to_vec())));
        assert_eq!(read_frame(&mut reader), Ok(None));
    }
    #[test] fn eof_disarms_pending_start() {
        let (mut ingress, mut owner) = pair();
        let mut reader = Cursor::new(b"KGW1 testnet10 42 19 1 enable cpu\n");
        let receipt = ingress.receive(&mut reader).unwrap().unwrap();
        assert_eq!(receipt.try_receive().unwrap(), None);
        assert!(ingress.receive(&mut reader).unwrap().is_none());
        let now = Instant::now();
        let commands = owner.poll(now, GateSample { observed_at: now, gate: SafetyGate { network_allowed: true, identity_verified: true, synchronized: true, observation_fresh: true, bridge_ready: true, operator_session: true } }).unwrap();
        assert!(commands.is_empty());
        assert_eq!(receipt.try_receive().unwrap().unwrap().result, Err(MailboxError::Closed));
        assert!(owner.is_closed());
    }
    #[test] fn malformed_frame_disarms() {
        let (mut ingress, owner) = pair();
        assert!(matches!(ingress.receive(&mut Cursor::new(b"invalid\n")), Err(IngressError::Invalid)));
        assert!(owner.is_closed());
        assert!(matches!(ingress.receive(&mut Cursor::new(b"")), Err(IngressError::Closed)));
    }
    #[test] fn pending_collision_disarms() {
        let (mut ingress, owner) = pair();
        let mut reader = Cursor::new(b"KGW1 testnet10 42 19 1 enable cpu\nKGW1 testnet10 42 19 2 stop-all\n");
        let _receipt = ingress.receive(&mut reader).unwrap().unwrap();
        assert!(matches!(ingress.receive(&mut reader), Err(IngressError::Mailbox(MailboxError::Busy))));
        assert!(owner.is_closed());
    }
}
