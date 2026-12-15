const INVALID_PUBLIC_URL: &str = "API URL must contain a valid public endpoint.";
const CREDENTIAL_URL: &str = "Credentials cannot be saved in public API URLs. Use secure settings.";

// The caller retains its existing scheme policy. Never include the supplied URL
// or a parsed credential in an IPC error or a configuration import warning.
pub fn validate_public_api_url(value: &str) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| INVALID_PUBLIC_URL)?;
    let authority = value
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .ok_or(INVALID_PUBLIC_URL)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || authority.is_empty()
        || value.contains('\\')
        || value.chars().any(char::is_control)
    {
        return Err(INVALID_PUBLIC_URL.into());
    }
    if authority.contains('@') || !url.username().is_empty() || url.password().is_some() {
        return Err(CREDENTIAL_URL.into());
    }
    validate_public_parameters(&url)
}

pub fn validate_public_api_endpoint(path: &str) -> Result<(), String> {
    // Joining against a fixed origin parses relative templates without making
    // a request. Reject network-path references and any absolute URL scheme.
    let base = url::Url::parse("https://endpoint.invalid/").map_err(|_| INVALID_PUBLIC_URL)?;
    if path.trim_start().starts_with("//")
        || url::Url::parse(path).is_ok()
        || path.chars().any(char::is_control)
        || path.contains('\\')
    {
        return Err(INVALID_PUBLIC_URL.into());
    }
    let url = base.join(path).map_err(|_| INVALID_PUBLIC_URL)?;
    if url.origin() != base.origin() {
        return Err(INVALID_PUBLIC_URL.into());
    }
    validate_public_parameters(&url)
}

fn validate_public_parameters(url: &url::Url) -> Result<(), String> {
    // Fragments are never sent to the API and can hold opaque OAuth tokens.
    if url.fragment().is_some_and(|fragment| !fragment.is_empty()) {
        return Err("Fragments cannot be stored in public API URLs.".into());
    }
    // query_pairs decodes percent escapes and '+'. Reject residual escapes
    // in the name so a second decoder cannot turn it into a credential field.
    for (name, value) in url.query_pairs() {
        let mut words = value.split_ascii_whitespace();
        let authorization = words.next().is_some_and(|word| {
            word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic")
        }) && words.next().is_some();
        let nested = value.split(['&', ';', '?']).any(|part| {
            part.split_once('=')
                .is_some_and(|(field, _)| credential_field(field))
        });
        if name.contains('%') || credential_field(&name) || authorization || nested {
            return Err(CREDENTIAL_URL.into());
        }
    }
    Ok(())
}

fn credential_field(name: &str) -> bool {
    let canonical = name
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| byte.to_ascii_lowercase() as char)
        .collect::<String>();
    matches!(
        canonical.as_str(),
        "key"
            | "token"
            | "auth"
            | "pass"
            | "pwd"
            | "pin"
            | "secret"
            | "private"
            | "bearer"
            | "jwt"
            | "sig"
            | "session"
            | "sessionid"
            | "accesskey"
            | "authkey"
            | "secretkey"
            | "clientkey"
            | "accesskeyid"
            | "credential"
            | "credentials"
            | "authcode"
            | "authtoken"
            | "idtoken"
            | "apitoken"
            | "sessiontoken"
            | "securitytoken"
            | "oauth"
            | "oauthtoken"
    ) || [
        "apikey",
        "accesstoken",
        "refreshtoken",
        "privatekey",
        "clientsecret",
        "apisecret",
        "password",
        "passwd",
        "passphrase",
        "authorization",
        "signature",
        "amzcredential",
        "amzsecuritytoken",
    ]
    .iter()
    .any(|field| canonical.ends_with(field))
}
