//! Trusted native, current-user enrollment. Private keys are generated in memory and
//! persisted only inside DPAPI capsules. The four CLI operations transport public
//! requests/certificates, never private PEM. No operation starts a node or miner.
#![cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]

use crate::scoped_profile_enrollment as protected;
use ::time::{Duration, OffsetDateTime};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::{PeerGrant, ScopedRpcServerConfig};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PublicKeyData,
    SanType, SerialNumber, SignatureAlgorithm,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use x509_parser::{
    extensions::{GeneralName, ParsedExtension},
    prelude::*,
};
use zeroize::Zeroize;

pub(crate) const CLI_FLAG: &str = "--kgw-native-enrollment-v1";
const ROOT: &str = "KaspaGateway-RC21-NativeEnrollment";
const PROVIDER_FILE: &str = "provider.v1.dpapi";
const PROVIDER_ENTROPY: &[u8] = b"KaspaGateway-RC21-NativeProvider-v1";
const PENDING_ENTROPY: &[u8] = b"KaspaGateway-RC21-NativeClientPending-v1";
const CLIENT_ENTROPY: &[u8] = b"KaspaGateway-RC21-ScopedProfiles-v1";
const PUBLIC_LIMIT: usize = 256 * 1024;
const PRIVATE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_PEERS: usize = 16;
const NETWORK: &str = "testnet10";
const OPEN_REPARSE: u32 = 0x0020_0000;
const REPARSE: u32 = 0x400;

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct PrivateString(String);
impl Drop for PrivateString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
struct PrivateBytes(Vec<u8>);
impl Drop for PrivateBytes {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderPublic {
    version: u32,
    network: String,
    id: String,
    host: String,
    endpoint: String,
    server_dns_name: String,
    ca_certificate_pem: String,
    ca_sha256: String,
    server_certificate_pem: String,
    server_certificate_sha256: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientRequest {
    version: u32,
    network: String,
    provider_id: String,
    provider_ca_sha256: String,
    client_id: String,
    client_host: String,
    peer_ip: String,
    csr_pem: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientResponse {
    version: u32,
    network: String,
    provider: ProviderPublic,
    client_id: String,
    client_host: String,
    peer_ip: String,
    request_sha256: String,
    client_certificate_pem: String,
    client_certificate_sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingClient {
    version: u32,
    host: String,
    provider: ProviderPublic,
    request: ClientRequest,
    client_key_pem: PrivateString,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderPeer {
    client_id: String,
    client_host: String,
    ip: String,
    certificate_sha256: String,
    request_sha256: String,
    client_certificate_pem: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderState {
    version: u32,
    network: String,
    id: String,
    host: String,
    primary: String,
    endpoint: String,
    server_dns_name: String,
    ca_not_before: i64,
    ca_not_after: i64,
    ca_certificate_pem: String,
    ca_key_pem: PrivateString,
    server_certificate_pem: String,
    server_key_pem: PrivateString,
    peers: Vec<ProviderPeer>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientBundle {
    version: u32,
    profiles: Vec<ClientProfile>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientProfile {
    id: String,
    network: String,
    endpoint: String,
    server_dns_name: String,
    server_ca_pem: String,
    client_chain_pem: String,
    client_key_pem: PrivateString,
}

/// This is the complete parent-to-child enrollment binding. It has no PEM.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderBinding {
    pub id: String,
    pub network: String,
    pub host: String,
    pub primary: String,
    pub private_listener: String,
    pub bundle_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicPeerGrant {
    pub client_id: String,
    pub client_host: String,
    pub ip: String,
    pub certificate_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderDescriptor {
    pub binding: ProviderBinding,
    pub peers: Vec<PublicPeerGrant>,
}
pub(crate) struct LoadedProvider {
    pub config: ScopedRpcServerConfig,
    pub descriptor: ProviderDescriptor,
}
#[derive(Debug, Serialize)]
pub(crate) struct EnrollmentReceipt {
    pub operation: String,
    pub profile_id: String,
    pub public_file: Option<String>,
    pub public_sha256: Option<String>,
    pub certificate_sha256: Option<String>,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn current_host() -> Result<String, String> {
    let host = std::env::var("COMPUTERNAME").map_err(|_| "native host identity unavailable")?;
    if !valid_id(&host) {
        return Err("native host identity refused".into());
    }
    Ok(host.to_ascii_uppercase())
}
fn check_host(host: &str) -> Result<(), String> {
    if host != current_host()? {
        return Err("protected enrollment belongs to another host".into());
    }
    Ok(())
}
fn hash(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(64);
    for &byte in Sha256::digest(bytes).iter() {
        output.push(char::from(HEX[(byte >> 4) as usize]));
        output.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    output
}
fn digest(s: &str) -> Result<[u8; 32], String> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("public digest is invalid".into());
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks_exact(2).enumerate() {
        fn nibble(b: u8) -> u8 {
            if b.is_ascii_digit() {
                b - b'0'
            } else {
                b.to_ascii_lowercase() - b'a' + 10
            }
        }
        out[i] = (nibble(pair[0]) << 4) | nibble(pair[1]);
    }
    Ok(out)
}
fn tailnet_ip(s: &str) -> Result<Ipv4Addr, String> {
    let ip: Ipv4Addr = s.parse().map_err(|_| "numeric private IPv4 required")?;
    let o = ip.octets();
    if o[0] != 100 || !(64..=127).contains(&o[1]) {
        return Err("exact tailnet IPv4 required".into());
    }
    Ok(ip)
}
fn endpoint(s: &str) -> Result<SocketAddrV4, String> {
    let a: SocketAddrV4 = s.parse().map_err(|_| "numeric private endpoint required")?;
    tailnet_ip(&a.ip().to_string())?;
    if a.port() < 1024 {
        return Err("private endpoint port refused".into());
    }
    Ok(a)
}
fn primary(s: &str) -> Result<SocketAddr, String> {
    let a: SocketAddr = s.parse().map_err(|_| "numeric loopback primary required")?;
    if !a.ip().is_loopback() || a.port() < 1024 {
        return Err("primary RPC must remain loopback".into());
    }
    Ok(a)
}
fn dns_name(id: &str) -> Result<String, String> {
    if !valid_id(id) {
        return Err("provider identifier does not yield a permitted DNS name".into());
    }
    let label = format!("kgw-{}", id.to_ascii_lowercase().replace('_', "-"));
    let bytes = label.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 63
        || !bytes.first().is_some_and(|b| b.is_ascii_alphanumeric())
        || !bytes.last().is_some_and(|b| b.is_ascii_alphanumeric())
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return Err("provider identifier does not yield a permitted DNS name".into());
    }
    Ok(format!("{label}.internal"))
}
fn root() -> Result<PathBuf, String> {
    Ok(crate::startup_gui_entry::local_app_data()
        .map_err(|_| "native local folder unavailable")?
        .join(ROOT))
}
fn pending_path(id: &str, client: &str) -> Result<PathBuf, String> {
    if !valid_id(id) || !valid_id(client) {
        return Err("native enrollment identifier refused".into());
    }
    Ok(root()?.join(format!("pending-{id}-{client}.v1.dpapi")))
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|_| "native enrollment serialization failed".into())
}
fn read_sealed<T: for<'de> Deserialize<'de>>(
    path: &Path,
    entropy: &[u8],
) -> Result<(T, String), String> {
    let mut ciphertext = protected::read_protected_bundle(path)?;
    let file_hash = hash(&ciphertext);
    let plain = protected::unseal_for_entropy(&mut ciphertext, entropy)?;
    let object = serde_json::from_slice(plain.as_bytes())
        .map_err(|_| "protected enrollment schema refused")?;
    Ok((object, file_hash))
}
fn write_sealed<T: Serialize>(
    path: &Path,
    value: &T,
    entropy: &[u8],
    replace: bool,
) -> Result<(), String> {
    let mut plain = PrivateBytes(encode(value)?);
    if plain.0.len() > PRIVATE_LIMIT {
        return Err("protected enrollment size refused".into());
    }
    let encrypted = protected::seal_for_entropy(&mut plain.0, entropy)?;
    protected::write_atomic_owned(path, &encrypted, replace)
}
fn public_path(name: &str) -> Result<PathBuf, String> {
    Ok(root()?.join("public").join(name))
}
fn export_public<T: Serialize>(name: &str, value: &T) -> Result<(String, String), String> {
    let output = public_path(name)?;
    let data = encode(value)?;
    if data.len() > PUBLIC_LIMIT {
        return Err("public enrollment output size refused".into());
    }
    if output.exists() {
        if protected::read_protected_bundle(&output)? != data {
            return Err("existing public output differs; replacement is not implicit".into());
        }
        return Ok((output.to_string_lossy().into_owned(), hash(&data)));
    }
    protected::write_atomic_owned(&output, &data, false)?;
    Ok((output.to_string_lossy().into_owned(), hash(&data)))
}
fn local_public_path(s: &str) -> Result<PathBuf, String> {
    let b = s.as_bytes();
    if b.len() < 4
        || !b[0].is_ascii_alphabetic()
        || b[1] != b':'
        || !matches!(b[2], b'\\' | b'/')
        || b[2..].contains(&b':')
        || b.contains(&0)
        || s.len() > 1024
    {
        return Err("absolute local public-file path required".into());
    }
    let p = PathBuf::from(s);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("public-file traversal refused".into());
    }
    Ok(p)
}
fn read_public<T: for<'de> Deserialize<'de>>(path_text: &str) -> Result<T, String> {
    let path = local_public_path(path_text)?;
    crate::startup_gui_entry::verify_plain_ancestry(
        path.parent().ok_or("public input path invalid")?,
    )
    .map_err(|_| "public input ancestry refused")?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE)
        .open(path)
        .map_err(|_| "public input file unavailable")?;
    let meta = file
        .metadata()
        .map_err(|_| "public input metadata unavailable")?;
    if !meta.is_file()
        || meta.file_attributes() & REPARSE != 0
        || meta.len() == 0
        || meta.len() > PUBLIC_LIMIT as u64
    {
        return Err("public input must be a bounded plain file".into());
    }
    let mut bytes = PrivateBytes(Vec::with_capacity(meta.len() as usize));
    file.take((PUBLIC_LIMIT + 1) as u64)
        .read_to_end(&mut bytes.0)
        .map_err(|_| "public input read failed")?;
    if bytes.0.len() > PUBLIC_LIMIT {
        return Err("public input size refused".into());
    }
    if bytes
        .0
        .windows(b"PRIVATE KEY".len())
        .any(|w| w == b"PRIVATE KEY")
    {
        return Err("private material is forbidden in public enrollment input".into());
    }
    serde_json::from_slice(&bytes.0).map_err(|_| "public input schema refused".into())
}
fn one_pem(text: &str, tag: &str) -> Result<Vec<u8>, String> {
    if text.is_empty() || text.len() > 128 * 1024 {
        return Err("public certificate size refused".into());
    }
    let list = ::pem::parse_many(text).map_err(|_| "public PEM parse refused")?;
    if list.len() != 1 || list[0].tag() != tag {
        return Err("one exact public PEM object required".into());
    }
    Ok(list[0].contents().to_vec())
}
fn cert_digest(text: &str) -> Result<String, String> {
    Ok(hash(&one_pem(text, "CERTIFICATE")?))
}
fn certificate<'a>(der: &'a [u8]) -> Result<X509Certificate<'a>, String> {
    let (rest, cert) =
        X509Certificate::from_der(der).map_err(|_| "public X509 certificate refused")?;
    if !rest.is_empty() || !cert.validity().is_valid() {
        return Err("certificate lifetime or trailing bytes refused".into());
    }
    Ok(cert)
}
fn verify_ca(text: &str) -> Result<Vec<u8>, String> {
    let der = one_pem(text, "CERTIFICATE")?;
    let cert = certificate(&der)?;
    cert.verify_signature(None)
        .map_err(|_| "CA self-signature refused")?;
    if cert.issuer() != cert.subject() {
        return Err("CA must be self-issued".into());
    }
    let bc = cert
        .basic_constraints()
        .map_err(|_| "CA constraints refused")?
        .ok_or("CA constraints missing")?;
    let ku = cert
        .key_usage()
        .map_err(|_| "CA key usage refused")?
        .ok_or("CA key usage missing")?;
    if !bc.value.ca || bc.value.path_len_constraint != Some(0) || !ku.value.key_cert_sign() {
        return Err("CA authority bounds refused".into());
    }
    Ok(der)
}
enum LeafRole<'a> {
    Server { dns: &'a str, ip: Ipv4Addr },
    Client { ip: Ipv4Addr },
}
fn verify_leaf(text: &str, ca_text: &str, role: LeafRole<'_>) -> Result<Vec<u8>, String> {
    let ca_der = verify_ca(ca_text)?;
    let ca = certificate(&ca_der)?;
    let der = one_pem(text, "CERTIFICATE")?;
    let leaf = certificate(&der)?;
    if leaf.issuer() != ca.subject() {
        return Err("certificate issuer differs from pinned CA".into());
    }
    leaf.verify_signature(Some(ca.public_key()))
        .map_err(|_| "certificate signature refused")?;
    if leaf
        .basic_constraints()
        .map_err(|_| "leaf constraints refused")?
        .is_some_and(|bc| bc.value.ca)
    {
        return Err("leaf must not be a certificate authority".into());
    }
    let ku = leaf
        .key_usage()
        .map_err(|_| "leaf key usage refused")?
        .ok_or("leaf key usage missing")?;
    let eku = leaf
        .extended_key_usage()
        .map_err(|_| "leaf EKU refused")?
        .ok_or("leaf EKU missing")?;
    if !ku.value.digital_signature() || ku.value.key_cert_sign() || eku.value.any {
        return Err("leaf signing purpose refused".into());
    }
    let names = leaf
        .subject_alternative_name()
        .map_err(|_| "leaf names refused")?
        .ok_or("leaf names missing")?;
    match role {
        LeafRole::Server { dns, ip } => {
            if !eku.value.server_auth
                || eku.value.client_auth
                || names.value.general_names.len() != 2
                || !names
                    .value
                    .general_names
                    .iter()
                    .any(|n| matches!(n, GeneralName::DNSName(s) if *s == dns))
                || !names
                    .value
                    .general_names
                    .iter()
                    .any(|n| matches!(n, GeneralName::IPAddress(b) if *b == ip.octets()))
            {
                return Err("server identity or purpose refused".into());
            }
        }
        LeafRole::Client { ip } => {
            if !eku.value.client_auth
                || eku.value.server_auth
                || names.value.general_names.len() != 1
                || !matches!(&names.value.general_names[0], GeneralName::IPAddress(b) if *b == ip.octets())
            {
                return Err("client identity or purpose refused".into());
            }
        }
    }
    Ok(der)
}
fn validate_provider_public(p: &ProviderPublic) -> Result<(), String> {
    if p.version != 1
        || p.network != NETWORK
        || !valid_id(&p.id)
        || !valid_id(&p.host)
        || p.server_dns_name != dns_name(&p.id)?
    {
        return Err("public provider identity refused".into());
    }
    let addr = endpoint(&p.endpoint)?;
    if digest(&p.ca_sha256)? != digest(&cert_digest(&p.ca_certificate_pem)?)?
        || digest(&p.server_certificate_sha256)?
            != digest(&cert_digest(&p.server_certificate_pem)?)?
    {
        return Err("public provider certificate digest differs".into());
    }
    verify_leaf(
        &p.server_certificate_pem,
        &p.ca_certificate_pem,
        LeafRole::Server {
            dns: &p.server_dns_name,
            ip: *addr.ip(),
        },
    )?;
    Ok(())
}
fn public_provider(p: &ProviderState) -> Result<ProviderPublic, String> {
    Ok(ProviderPublic {
        version: 1,
        network: NETWORK.into(),
        id: p.id.clone(),
        host: p.host.clone(),
        endpoint: p.endpoint.clone(),
        server_dns_name: p.server_dns_name.clone(),
        ca_certificate_pem: p.ca_certificate_pem.clone(),
        ca_sha256: cert_digest(&p.ca_certificate_pem)?,
        server_certificate_pem: p.server_certificate_pem.clone(),
        server_certificate_sha256: cert_digest(&p.server_certificate_pem)?,
    })
}
fn key_pair(pem: &PrivateString) -> Result<KeyPair, String> {
    let key = KeyPair::from_pem(&pem.0).map_err(|_| "protected signing key refused")?;
    if key.algorithm() != &PKCS_ECDSA_P256_SHA256 {
        return Err("protected key algorithm refused".into());
    }
    Ok(key)
}
fn match_private_key(key: &KeyPair, certificate_pem: &str) -> Result<(), String> {
    let der = one_pem(certificate_pem, "CERTIFICATE")?;
    let cert = certificate(&der)?;
    if key.public_key_der() != cert.public_key().raw {
        return Err("certificate does not match local private key".into());
    }
    Ok(())
}
fn ca_params(
    id: &str,
    key: &KeyPair,
    before: i64,
    after: i64,
) -> Result<CertificateParams, String> {
    if after <= before {
        return Err("CA lifetime refused".into());
    }
    let mut p = CertificateParams::default();
    p.not_before =
        OffsetDateTime::from_unix_timestamp(before).map_err(|_| "CA start time refused")?;
    p.not_after = OffsetDateTime::from_unix_timestamp(after).map_err(|_| "CA expiry refused")?;
    p.distinguished_name = DistinguishedName::new();
    p.distinguished_name
        .push(DnType::CommonName, format!("KaspaGateway TN10 CA {id}"));
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let mut serial = Sha256::digest(key.public_key_der())[..20].to_vec();
    serial[0] &= 0x7f;
    if serial.iter().all(|x| *x == 0) {
        serial[19] = 1;
    }
    p.serial_number = Some(SerialNumber::from_slice(&serial));
    Ok(p)
}
fn leaf_params(
    common_name: &str,
    ip: Ipv4Addr,
    dns: Option<&str>,
    days: i64,
) -> Result<CertificateParams, String> {
    let now = OffsetDateTime::now_utc();
    let mut p = CertificateParams::default();
    p.not_before = now - Duration::minutes(5);
    p.not_after = now + Duration::days(days);
    p.distinguished_name = DistinguishedName::new();
    p.distinguished_name.push(DnType::CommonName, common_name);
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.subject_alt_names = vec![SanType::IpAddress(IpAddr::V4(ip))];
    if let Some(name) = dns {
        p.subject_alt_names.push(SanType::DnsName(
            name.try_into().map_err(|_| "server DNS name refused")?,
        ));
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    } else {
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    }
    Ok(p)
}
struct VerifiedCsrPublicKey(Vec<u8>);
impl PublicKeyData for VerifiedCsrPublicKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }
    fn algorithm(&self) -> &SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}
fn validate_request(
    r: &ClientRequest,
    provider: &ProviderPublic,
) -> Result<VerifiedCsrPublicKey, String> {
    if r.version != 1
        || r.network != NETWORK
        || r.provider_id != provider.id
        || !valid_id(&r.client_id)
        || !valid_id(&r.client_host)
        || digest(&r.provider_ca_sha256)? != digest(&provider.ca_sha256)?
    {
        return Err("public client request identity refused".into());
    }
    let ip = tailnet_ip(&r.peer_ip)?;
    if ip == *endpoint(&provider.endpoint)?.ip() {
        return Err("client peer must differ from provider".into());
    }
    let der = one_pem(&r.csr_pem, "CERTIFICATE REQUEST")?;
    let (rest, csr) = X509CertificationRequest::from_der(&der).map_err(|_| "public CSR refused")?;
    if !rest.is_empty() {
        return Err("CSR trailing data refused".into());
    }
    csr.verify_signature()
        .map_err(|_| "CSR signature refused")?;
    let info = &csr.certification_request_info;
    let wanted_cn = format!("KaspaGateway TN10 client {}", r.client_id);
    let cn: Vec<_> = info.subject.iter_common_name().collect();
    if cn.len() != 1 || cn[0].as_str().map_err(|_| "CSR subject refused")? != wanted_cn {
        return Err("CSR client name does not match request".into());
    }
    const P256_SPKI: &[u8] = &[
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    let spki = info.subject_pki.raw;
    if spki.len() != P256_SPKI.len() + 65
        || !spki.starts_with(P256_SPKI)
        || spki[P256_SPKI.len()] != 4
        || csr.signature_algorithm.algorithm.to_id_string() != "1.2.840.10045.4.3.2"
    {
        return Err("CSR must use exact ECDSA P256 SHA256".into());
    }
    let mut san_ok = false;
    if let Some(extensions) = csr.requested_extensions() {
        for extension in extensions {
            if let ParsedExtension::SubjectAlternativeName(names) = extension {
                if san_ok
                    || names.general_names.len() != 1
                    || !matches!(&names.general_names[0], GeneralName::IPAddress(b) if *b == ip.octets())
                {
                    return Err("CSR peer identity refused".into());
                }
                san_ok = true;
            }
        }
    }
    if !san_ok {
        return Err("CSR peer identity missing".into());
    }
    Ok(VerifiedCsrPublicKey(spki[P256_SPKI.len()..].to_vec()))
}
fn validate_provider_state(p: &ProviderState) -> Result<(), String> {
    if p.version != 1 || p.network != NETWORK || !valid_id(&p.id) || p.peers.len() > MAX_PEERS {
        return Err("protected provider identity refused".into());
    }
    check_host(&p.host)?;
    primary(&p.primary)?;
    validate_provider_public(&public_provider(p)?)?;
    match_private_key(&key_pair(&p.ca_key_pem)?, &p.ca_certificate_pem)?;
    match_private_key(&key_pair(&p.server_key_pem)?, &p.server_certificate_pem)?;
    let mut ips = std::collections::BTreeSet::new();
    let mut leaves = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    for peer in &p.peers {
        let ip = tailnet_ip(&peer.ip)?;
        if !valid_id(&peer.client_id)
            || !valid_id(&peer.client_host)
            || !ips.insert(ip)
            || !leaves.insert(digest(&peer.certificate_sha256)?)
            || !ids.insert(peer.client_id.clone())
        {
            return Err("protected provider grants are not unique".into());
        }
        digest(&peer.request_sha256)?;
        let der = verify_leaf(
            &peer.client_certificate_pem,
            &p.ca_certificate_pem,
            LeafRole::Client { ip },
        )?;
        if digest(&hash(&der))? != digest(&peer.certificate_sha256)? {
            return Err("protected grant leaf digest differs".into());
        }
    }
    Ok(())
}
fn binding(p: &ProviderState, bundle_sha256: String) -> ProviderBinding {
    ProviderBinding {
        id: p.id.clone(),
        network: NETWORK.into(),
        host: p.host.clone(),
        primary: p.primary.clone(),
        private_listener: p.endpoint.clone(),
        bundle_sha256,
    }
}
pub(crate) fn provider_binding_current_user() -> Result<Option<ProviderBinding>, String> {
    let path = root()?.join(PROVIDER_FILE);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("protected provider metadata unavailable".into()),
        Ok(_) => {}
    }
    let (state, file_hash): (ProviderState, _) = read_sealed(&path, PROVIDER_ENTROPY)?;
    validate_provider_state(&state)?;
    Ok(Some(binding(&state, file_hash)))
}
pub(crate) fn load_provider_current_user(
    id: &str,
    expected_bundle_sha256: &str,
) -> Result<LoadedProvider, String> {
    if !valid_id(id) {
        return Err("native provider identifier refused".into());
    }
    let expected = digest(expected_bundle_sha256)?;
    let mut ciphertext = protected::read_protected_bundle(&root()?.join(PROVIDER_FILE))?;
    let file_hash = hash(&ciphertext);
    if digest(&file_hash)? != expected {
        return Err("protected provider changed since parent binding".into());
    }
    let plain = protected::unseal_for_entropy(&mut ciphertext, PROVIDER_ENTROPY)?;
    let state: ProviderState = serde_json::from_slice(plain.as_bytes())
        .map_err(|_| "protected provider schema refused")?;
    validate_provider_state(&state)?;
    if state.id != id || state.peers.is_empty() {
        return Err("exact provider with explicit mining grants required".into());
    }
    let grants = state
        .peers
        .iter()
        .map(|p| {
            Ok(PeerGrant {
                ip: tailnet_ip(&p.ip)?,
                certificate_sha256: digest(&p.certificate_sha256)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let config = ScopedRpcServerConfig::new_testnet10_mining(
        primary(&state.primary)?,
        endpoint(&state.endpoint)?,
        Vec::new(),
        grants,
        state.server_certificate_pem.as_bytes().to_vec(),
        state.server_key_pem.0.as_bytes().to_vec(),
        state.ca_certificate_pem.as_bytes().to_vec(),
    )
    .map_err(|_| "native scoped provider policy refused")?;
    let descriptor = ProviderDescriptor {
        binding: binding(&state, file_hash),
        peers: state
            .peers
            .iter()
            .map(|p| PublicPeerGrant {
                client_id: p.client_id.clone(),
                client_host: p.client_host.clone(),
                ip: p.ip.clone(),
                certificate_sha256: p.certificate_sha256.clone(),
            })
            .collect(),
    };
    Ok(LoadedProvider { config, descriptor })
}

struct Cli {
    operation: String,
    fields: BTreeMap<String, String>,
}
fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let operation = args
        .first()
        .ok_or("native enrollment operation required")?
        .clone();
    let required: &[&str] = match operation.as_str() {
        "provider-create" => &["id", "listener", "primary"],
        "client-request" => &["id", "client", "peer", "provider-public"],
        "provider-sign" => &["id", "peer", "request-public"],
        "client-complete" => &["id", "client", "response-public"],
        _ => return Err("unknown native enrollment operation".into()),
    };
    if args.len() != 1 + required.len() * 2 {
        return Err("native enrollment argument count refused".into());
    }
    let mut fields = BTreeMap::new();
    for pair in args[1..].chunks_exact(2) {
        let key = pair[0]
            .strip_prefix("--")
            .ok_or("native enrollment named arguments required")?;
        if !required.contains(&key)
            || pair[1].is_empty()
            || pair[1].len() > 1024
            || fields.insert(key.into(), pair[1].clone()).is_some()
        {
            return Err("native enrollment unknown or duplicate argument".into());
        }
    }
    if required.iter().any(|k| !fields.contains_key(*k))
        || !valid_id(&fields["id"])
        || fields.get("client").is_some_and(|s| !valid_id(s))
    {
        return Err("native enrollment identifier refused".into());
    }
    // Reject unusable generated server identities before any directory, lock or key work.
    dns_name(&fields["id"])?;
    Ok(Cli { operation, fields })
}
fn receipt(
    operation: &str,
    id: &str,
    public: Option<(String, String)>,
    leaf: Option<String>,
) -> EnrollmentReceipt {
    let (public_file, public_sha256) = public
        .map(|(a, b)| (Some(a), Some(b)))
        .unwrap_or((None, None));
    EnrollmentReceipt {
        operation: operation.into(),
        profile_id: id.into(),
        public_file,
        public_sha256,
        certificate_sha256: leaf,
    }
}
fn create_provider(cli: &Cli) -> Result<EnrollmentReceipt, String> {
    let id = &cli.fields["id"];
    let listener = endpoint(&cli.fields["listener"])?;
    let primary_address = primary(&cli.fields["primary"])?;
    let private = root()?.join(PROVIDER_FILE);
    if private.exists() {
        let (existing, _): (ProviderState, _) = read_sealed(&private, PROVIDER_ENTROPY)?;
        validate_provider_state(&existing)?;
        if existing.id != *id
            || existing.endpoint != listener.to_string()
            || existing.primary != primary_address.to_string()
        {
            return Err(
                "one protected TN10 provider already exists; replacement is not implicit".into(),
            );
        }
        let public = public_provider(&existing)?;
        let export = export_public(&format!("provider-{id}.v1.json"), &public)?;
        return Ok(receipt(
            &cli.operation,
            id,
            Some(export),
            Some(public.server_certificate_sha256),
        ));
    }
    let host = current_host()?;
    let dns = dns_name(id)?;
    let now = OffsetDateTime::now_utc();
    let before = (now - Duration::minutes(5)).unix_timestamp();
    let after = (now + Duration::days(730)).unix_timestamp();
    let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "native CA key generation failed")?;
    let ca = ca_params(id, &ca_key, before, after)?
        .self_signed(&ca_key)
        .map_err(|_| "native CA signing failed")?;
    let server_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "native server key generation failed")?;
    let server = leaf_params(&dns, *listener.ip(), Some(&dns), 180)?
        .signed_by(&server_key, &ca, &ca_key)
        .map_err(|_| "native server certificate signing failed")?;
    let state = ProviderState {
        version: 1,
        network: NETWORK.into(),
        id: id.clone(),
        host,
        primary: primary_address.to_string(),
        endpoint: listener.to_string(),
        server_dns_name: dns,
        ca_not_before: before,
        ca_not_after: after,
        ca_certificate_pem: ca.pem(),
        ca_key_pem: PrivateString(ca_key.serialize_pem()),
        server_certificate_pem: server.pem(),
        server_key_pem: PrivateString(server_key.serialize_pem()),
        peers: Vec::new(),
    };
    validate_provider_state(&state)?;
    let public = public_provider(&state)?;
    write_sealed(&private, &state, PROVIDER_ENTROPY, false)?;
    let export = export_public(&format!("provider-{id}.v1.json"), &public)?;
    Ok(receipt(
        &cli.operation,
        id,
        Some(export),
        Some(public.server_certificate_sha256),
    ))
}
fn request_client(cli: &Cli) -> Result<EnrollmentReceipt, String> {
    let id = &cli.fields["id"];
    let client = &cli.fields["client"];
    let ip = tailnet_ip(&cli.fields["peer"])?;
    let provider: ProviderPublic = read_public(&cli.fields["provider-public"])?;
    validate_provider_public(&provider)?;
    if provider.id != *id || ip == *endpoint(&provider.endpoint)?.ip() {
        return Err("requested provider or peer differs".into());
    }
    let path = pending_path(id, client)?;
    if path.exists() {
        let (existing, _): (PendingClient, _) = read_sealed(&path, PENDING_ENTROPY)?;
        check_host(&existing.host)?;
        if existing.version != 1
            || hash(&encode(&existing.provider)?) != hash(&encode(&provider)?)
            || existing.request.client_id != *client
            || existing.request.peer_ip != ip.to_string()
            || existing.request.client_host != current_host()?
        {
            return Err("pending native client request differs".into());
        }
        validate_request(&existing.request, &provider)?;
        let export = export_public(&format!("request-{id}-{client}.v1.json"), &existing.request)?;
        return Ok(receipt(&cli.operation, id, Some(export), None));
    }
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "native client key generation failed")?;
    let mut params = leaf_params(&format!("KaspaGateway TN10 client {client}"), ip, None, 90)?;
    // rcgen deliberately rejects BasicConstraints in CSR parameters. The provider
    // ignores requested authority and issues its own explicit non-CA leaf policy.
    params.is_ca = IsCa::NoCa;
    let csr = params
        .serialize_request(&key)
        .map_err(|_| "native public CSR creation failed")?;
    let request = ClientRequest {
        version: 1,
        network: NETWORK.into(),
        provider_id: id.clone(),
        provider_ca_sha256: provider.ca_sha256.clone(),
        client_id: client.clone(),
        client_host: current_host()?,
        peer_ip: ip.to_string(),
        csr_pem: csr.pem().map_err(|_| "native public CSR encoding failed")?,
    };
    validate_request(&request, &provider)?;
    let pending = PendingClient {
        version: 1,
        host: current_host()?,
        provider,
        request: request.clone(),
        client_key_pem: PrivateString(key.serialize_pem()),
    };
    write_sealed(&path, &pending, PENDING_ENTROPY, false)?;
    let export = export_public(&format!("request-{id}-{client}.v1.json"), &request)?;
    Ok(receipt(&cli.operation, id, Some(export), None))
}
fn sign_client(cli: &Cli) -> Result<EnrollmentReceipt, String> {
    let id = &cli.fields["id"];
    let approved_ip = tailnet_ip(&cli.fields["peer"])?;
    let private = root()?.join(PROVIDER_FILE);
    let (mut state, _): (ProviderState, _) = read_sealed(&private, PROVIDER_ENTROPY)?;
    validate_provider_state(&state)?;
    if state.id != *id {
        return Err("native provider identity refused".into());
    }
    let request: ClientRequest = read_public(&cli.fields["request-public"])?;
    let public = public_provider(&state)?;
    let public_key = validate_request(&request, &public)?;
    if approved_ip != tailnet_ip(&request.peer_ip)? {
        return Err("explicit peer grant differs".into());
    }
    let request_hash = hash(&encode(&request)?);
    if let Some(existing) = state
        .peers
        .iter()
        .find(|p| p.ip == request.peer_ip || p.client_id == request.client_id)
    {
        if existing.ip != request.peer_ip
            || existing.client_id != request.client_id
            || existing.client_host != request.client_host
            || existing.request_sha256 != request_hash
        {
            return Err("existing explicit peer grant differs".into());
        }
        let response = ClientResponse {
            version: 1,
            network: NETWORK.into(),
            provider: public,
            client_id: existing.client_id.clone(),
            client_host: existing.client_host.clone(),
            peer_ip: existing.ip.clone(),
            request_sha256: existing.request_sha256.clone(),
            client_certificate_pem: existing.client_certificate_pem.clone(),
            client_certificate_sha256: existing.certificate_sha256.clone(),
        };
        let export = export_public(
            &format!("response-{id}-{}.v1.json", response.client_id),
            &response,
        )?;
        return Ok(receipt(
            &cli.operation,
            id,
            Some(export),
            Some(response.client_certificate_sha256),
        ));
    }
    if state.peers.len() >= MAX_PEERS {
        return Err("native grant count refused".into());
    }
    let ca_key = key_pair(&state.ca_key_pem)?;
    // Recreate the issuer object from protected deterministic DN/serial/validity and
    // the same key. Only the original stored CA certificate is exported/trusted.
    let issuer: Certificate =
        ca_params(&state.id, &ca_key, state.ca_not_before, state.ca_not_after)?
            .self_signed(&ca_key)
            .map_err(|_| "native issuer reconstruction failed")?;
    let leaf = leaf_params(
        &format!("KaspaGateway TN10 client {}", request.client_id),
        approved_ip,
        None,
        90,
    )?
    .signed_by(&public_key, &issuer, &ca_key)
    .map_err(|_| "native client certificate signing failed")?;
    let client_pem = leaf.pem();
    let leaf_hash = cert_digest(&client_pem)?;
    verify_leaf(
        &client_pem,
        &state.ca_certificate_pem,
        LeafRole::Client { ip: approved_ip },
    )?;
    if state
        .peers
        .iter()
        .any(|p| p.certificate_sha256 == leaf_hash)
    {
        return Err("duplicate client leaf refused".into());
    }
    let response = ClientResponse {
        version: 1,
        network: NETWORK.into(),
        provider: public,
        client_id: request.client_id.clone(),
        client_host: request.client_host.clone(),
        peer_ip: request.peer_ip.clone(),
        request_sha256: request_hash.clone(),
        client_certificate_pem: client_pem.clone(),
        client_certificate_sha256: leaf_hash.clone(),
    };
    state.peers.push(ProviderPeer {
        client_id: request.client_id.clone(),
        client_host: request.client_host,
        ip: request.peer_ip,
        certificate_sha256: leaf_hash.clone(),
        request_sha256: request_hash,
        client_certificate_pem: client_pem,
    });
    validate_provider_state(&state)?;
    write_sealed(&private, &state, PROVIDER_ENTROPY, true)?;
    let export = export_public(
        &format!("response-{id}-{}.v1.json", response.client_id),
        &response,
    )?;
    Ok(receipt(&cli.operation, id, Some(export), Some(leaf_hash)))
}
fn complete_client(cli: &Cli) -> Result<EnrollmentReceipt, String> {
    let id = &cli.fields["id"];
    let client = &cli.fields["client"];
    let (mut pending, _): (PendingClient, _) =
        read_sealed(&pending_path(id, client)?, PENDING_ENTROPY)?;
    if pending.version != 1 {
        return Err("protected pending version refused".into());
    }
    check_host(&pending.host)?;
    validate_provider_public(&pending.provider)?;
    validate_request(&pending.request, &pending.provider)?;
    if pending.provider.id != *id
        || pending.request.client_id != *client
        || pending.request.client_host != current_host()?
    {
        return Err("protected pending identity differs".into());
    }
    let response: ClientResponse = read_public(&cli.fields["response-public"])?;
    validate_provider_public(&response.provider)?;
    if response.version != 1
        || response.network != NETWORK
        || response.client_id != *client
        || response.client_host != current_host()?
        || response.peer_ip != pending.request.peer_ip
        || hash(&encode(&response.provider)?) != hash(&encode(&pending.provider)?)
        || digest(&response.request_sha256)? != digest(&hash(&encode(&pending.request)?))?
    {
        return Err("public response does not match protected request".into());
    }
    let ip = tailnet_ip(&response.peer_ip)?;
    let cert = verify_leaf(
        &response.client_certificate_pem,
        &pending.provider.ca_certificate_pem,
        LeafRole::Client { ip },
    )?;
    if digest(&hash(&cert))? != digest(&response.client_certificate_sha256)? {
        return Err("public response leaf digest differs".into());
    }
    match_private_key(
        &key_pair(&pending.client_key_pem)?,
        &response.client_certificate_pem,
    )?;
    let base = crate::startup_gui_entry::local_app_data()
        .map_err(|_| "native local folder unavailable")?;
    let path = base
        .join("KaspaGateway-RC21-ScopedProfiles")
        .join("approved-profiles.v1.dpapi");
    let mut bundle: ClientBundle = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => ClientBundle {
            version: 1,
            profiles: Vec::new(),
        },
        Err(_) => return Err("approved profile metadata unavailable".into()),
        Ok(_) => read_sealed(&path, CLIENT_ENTROPY)?.0,
    };
    if bundle.version != 1 {
        return Err("approved profile version refused".into());
    }
    if let Some(existing) = bundle.profiles.iter().find(|p| p.id == *id) {
        if existing.network != NETWORK
            || existing.endpoint != pending.provider.endpoint
            || existing.server_dns_name != pending.provider.server_dns_name
            || existing.server_ca_pem != pending.provider.ca_certificate_pem
            || existing.client_chain_pem != response.client_certificate_pem
            || hash(existing.client_key_pem.0.as_bytes())
                != hash(pending.client_key_pem.0.as_bytes())
        {
            return Err("approved profile differs; replacement is not implicit".into());
        }
        let plain = PrivateBytes(encode(&bundle)?);
        protected::validate_client_bundle(&plain.0)?;
        return Ok(receipt(
            &cli.operation,
            id,
            None,
            Some(response.client_certificate_sha256),
        ));
    }
    if bundle.profiles.len() >= MAX_PEERS {
        return Err("approved profile count refused".into());
    }
    bundle.profiles.push(ClientProfile {
        id: id.clone(),
        network: NETWORK.into(),
        endpoint: pending.provider.endpoint.clone(),
        server_dns_name: pending.provider.server_dns_name.clone(),
        server_ca_pem: pending.provider.ca_certificate_pem.clone(),
        client_chain_pem: response.client_certificate_pem,
        client_key_pem: PrivateString(std::mem::take(&mut pending.client_key_pem.0)),
    });
    let mut plain = PrivateBytes(encode(&bundle)?);
    protected::validate_client_bundle(&plain.0)?;
    let sealed = protected::seal_for_entropy(&mut plain.0, CLIENT_ENTROPY)?;
    protected::write_atomic_owned(&path, &sealed, true)?;
    // Retain the encrypted pending capsule as recovery evidence; no plaintext key
    // file is ever created; identical completion can recover, while a differing profile is refused.
    Ok(receipt(
        &cli.operation,
        id,
        None,
        Some(response.client_certificate_sha256),
    ))
}

pub(crate) fn run_native_cli(args: &[String]) -> Result<EnrollmentReceipt, String> {
    let cli = parse_cli(args)?;
    let dir = root()?;
    let _directory = protected::ensure_owned_directory(&dir)?;
    // A delete-on-close owned handle serializes all enrollment state transitions.
    // It is released by Windows even after a process crash; no stale-lock bypass.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .access_mode(0xc00f0000)
        .custom_flags(OPEN_REPARSE | 0x0400_0000)
        .open(dir.join("enrollment.lock"))
        .map_err(|_| "another native enrollment operation owns the lock")?;
    protected::harden_created_file(&lock)?;
    match cli.operation.as_str() {
        "provider-create" => create_provider(&cli),
        "client-request" => request_client(&cli),
        "provider-sign" => sign_client(&cli),
        "client-complete" => complete_client(&cli),
        _ => Err("unknown native enrollment operation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).into()).collect()
    }
    #[test]
    fn identifiers_cannot_be_paths_or_arguments() {
        for s in [
            "", "../ai", "a/b", "a\\b", "a:b", " a", "a b", "--id=ai", "a\n",
        ] {
            assert!(!valid_id(s));
        }
        assert!(valid_id("ai-testnet10"));
        assert!(valid_id("DESKTOP_TEST002"));
        assert!(!valid_id(&"x".repeat(49)));
        assert_eq!(
            dns_name("ai-testnet10").unwrap(),
            "kgw-ai-testnet10.internal"
        );
        assert_eq!(dns_name("AI_TN10").unwrap(), "kgw-ai-tn10.internal");
        assert!(dns_name(&"x".repeat(48)).is_ok());
        assert!(dns_name(&"x".repeat(49)).is_err());
        for id in ["ai-", "ai_", "-", "_"] {
            assert!(valid_id(id));
            assert!(dns_name(id).is_err());
        }
    }
    #[test]
    fn only_exact_tailnet_endpoints_and_loopback_primary_are_admitted() {
        for s in [
            "0.0.0.0:36229",
            "192.168.8.23:36229",
            "8.8.8.8:36229",
            "127.0.0.1:36229",
            "[::1]:36229",
            "100.64.0.1:0",
        ] {
            assert!(endpoint(s).is_err());
        }
        assert!(endpoint("100.64.0.31:36229").is_ok());
        assert!(primary("127.0.0.1:16210").is_ok());
        assert!(primary("100.64.0.31:16210").is_err());
        assert!(primary("0.0.0.0:16210").is_err());
    }
    #[test]
    fn cli_has_no_private_material_or_unknown_flag_channel() {
        let good = args(&[
            "provider-create",
            "--id",
            "ai-testnet10",
            "--listener",
            "100.64.0.31:36229",
            "--primary",
            "127.0.0.1:16210",
        ]);
        assert!(parse_cli(&good).is_ok());
        for id in ["ai-", "ai_"] {
            let mut invalid_dns = good.clone();
            invalid_dns[2] = id.into();
            assert!(parse_cli(&invalid_dns).is_err());
        }
        let mut bad = good.clone();
        bad[1] = "--private-key".into();
        assert!(parse_cli(&bad).is_err());
        bad = good.clone();
        bad[3] = "--id".into();
        assert!(parse_cli(&bad).is_err());
        bad = good;
        bad.push("--force".into());
        assert!(parse_cli(&bad).is_err());
    }
    #[test]
    fn public_input_is_local_absolute_bounded_and_not_traversal() {
        for s in [
            "https://host/cert",
            "\\\\server\\share\\cert",
            "relative.json",
            "C:\\x\\..\\cert",
            "C:\\x.json:secret",
            "C:\\x\0.json",
        ] {
            assert!(local_public_path(s).is_err());
        }
        assert!(local_public_path("C:\\Users\\Operator\\Downloads\\provider.json").is_ok());
    }
    #[test]
    fn digests_are_exact_and_case_normalized() {
        assert_eq!(
            hash(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
        assert_eq!(
            digest(&"ab".repeat(32)).unwrap(),
            digest(&"AB".repeat(32)).unwrap()
        );
        assert!(digest(&"ab".repeat(31)).is_err());
        assert!(digest(&"zz".repeat(32)).is_err());
    }
    #[test]
    fn public_receipt_and_binding_cannot_serialize_key_fields() {
        let b = ProviderBinding {
            id: "ai-testnet10".into(),
            network: NETWORK.into(),
            host: "AI".into(),
            primary: "127.0.0.1:16210".into(),
            private_listener: "100.64.0.31:36229".into(),
            bundle_sha256: "AB".repeat(32),
        };
        let object: serde_json::Value = serde_json::from_slice(&encode(&b).unwrap()).unwrap();
        assert_eq!(object.as_object().unwrap().len(), 6);
        for key in object.as_object().unwrap().keys() {
            assert!(!key.contains("pem") && !key.contains("key") && !key.contains("secret"));
        }
        let r = receipt(
            "client-complete",
            "ai-testnet10",
            None,
            Some("AB".repeat(32)),
        );
        assert!(
            !String::from_utf8(encode(&r).unwrap())
                .unwrap()
                .contains("PRIVATE KEY")
        );
    }
    #[test]
    fn public_schema_rejects_unknown_private_material() {
        let r = r#"{"version":1,"network":"testnet10","provider_id":"ai-testnet10","provider_ca_sha256":"x","client_id":"build","client_host":"BUILD","peer_ip":"100.64.0.32","csr_pem":"public","client_key_pem":"forbidden"}"#;
        assert!(serde_json::from_str::<ClientRequest>(r).is_err());
    }
    #[test]
    fn malformed_public_crypto_does_not_reach_file_or_key_generation() {
        assert!(one_pem("not a PEM", "CERTIFICATE").is_err());
        assert!(verify_ca("not a certificate").is_err());
        assert!(certificate(&[0, 1, 2, 3]).is_err());
    }
}
