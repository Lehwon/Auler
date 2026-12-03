use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{digest, rand::SecureRandom, signature};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

const ISSUER: &str = "https://auth.openai.com";
const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const DISCOVERY: &str = "https://auth.openai.com/.well-known/openid-configuration";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const RESOURCE: &str = "https://api.openai.com/v1";
const MODELS: &str = "https://api.openai.com/v1/models";
const RESPONSES: &str = "https://api.openai.com/v1/responses";
const CALLBACK_PATH: &str = "/auth/callback";
const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
const PLAN_GRANT: &str = "chatgpt.tokens.use.direct";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const MAX_BODY: u64 = 1024 * 1024;
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AuthError {
    Cancelled,
    Timeout,
    Declined,
    AccountMismatch,
    Expired,
    Ineligible,
    Limit,
    Unavailable,
    Network,
    Credentials,
    Busy,
    CleanupPending,
    Browser,
    Protocol,
    RequestRejected,
    Incomplete,
    Refused,
    EmptyReply,
}

type Result<T> = std::result::Result<T, AuthError>;

#[derive(Default)]
pub(super) struct Cancellation(AtomicU8);

impl Cancellation {
    pub fn active(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }

    pub fn cancel(&self) -> bool {
        self.0
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == 1
    }

    pub fn begin_commit(&self) -> bool {
        self.0
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Registration {
    pub client_id: String,
    pub subject: String,
    pub name: String,
    #[serde(default)]
    login_hint: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Credentials {
    access: Secret,
    refresh: Option<Secret>,
    scopes: String,
    expires_at: u64,
    refresh_at: u64,
}

impl Credentials {
    pub fn plan_allowed(&self) -> bool {
        let has = |scope| {
            self.scopes
                .split_ascii_whitespace()
                .any(|value| value == scope)
        };
        has(PLAN_GRANT) && has("resource.invoke")
    }

    fn bearer(&self) -> Result<Zeroizing<String>> {
        if !self.plan_allowed() {
            return Err(AuthError::Declined);
        }
        if self.expires_at <= now() {
            return Err(AuthError::Expired);
        }
        Ok(Zeroizing::new(format!("Bearer {}", self.access.0)))
    }

    pub fn renewal_due(&self) -> bool {
        now() >= self.expires_at
            || (self.expires_at <= now().saturating_add(60) && now() >= self.refresh_at)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Model {
    pub slug: String,
    pub display_name: String,
    visibility: String,
}

pub(super) struct Authorization {
    listener: TcpListener,
    pub url: Url,
    redirect: Url,
    original: Option<Registration>,
    verifier: Zeroizing<String>,
    state: String,
    nonce: String,
}

impl Authorization {
    pub fn begin(host_id: &str, original: Option<Registration>, consent: bool) -> Result<Self> {
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| AuthError::Browser)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| AuthError::Browser)?;
        let port = listener
            .local_addr()
            .map_err(|_| AuthError::Browser)?
            .port();
        let redirect = Url::parse(&format!("http://127.0.0.1:{port}{CALLBACK_PATH}"))
            .expect("fixed loopback URL");
        let verifier = Zeroizing::new(random()?);
        let challenge =
            URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
        let state = random()?;
        let nonce = random()?;
        let mut url = Url::parse(AUTHORIZE).expect("fixed OpenAI authorization URL");
        let mut pairs = url.query_pairs_mut();
        pairs.extend_pairs([
            ("response_type", "code"),
            (
                "client_id",
                original.as_ref().map_or(DYNAMIC_CLIENT, |r| &r.client_id),
            ),
            ("redirect_uri", redirect.as_str()),
            ("ext_agent_host_id", host_id),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if original.is_none() {
            pairs.append_pair("agent_name_hint", "Auler");
        } else {
            if let Some(hint) = original
                .as_ref()
                .and_then(|registration| registration.login_hint.as_deref())
            {
                pairs.append_pair("login_hint", hint);
            }
            if consent {
                pairs.append_pair("prompt", "consent");
            }
        }
        drop(pairs);
        Ok(Self {
            listener,
            url,
            redirect,
            original,
            verifier,
            state,
            nonce,
        })
    }

    pub fn finish(self, api: &Api, cancel: &Cancellation) -> Result<(Registration, Credentials)> {
        let grant = self.wait(cancel)?;
        cancelled(cancel)?;
        let mut reply = api.token(&[
            ("grant_type", "authorization_code"),
            ("client_id", &grant.client_id),
            ("code", &grant.code.0),
            ("code_verifier", &self.verifier),
            ("redirect_uri", self.redirect.as_str()),
            ("resource", RESOURCE),
        ])?;
        let id_token = reply.id_token.take().ok_or(AuthError::Protocol)?;
        let id = api.verify(&id_token.0, &grant.client_id, &self.nonce)?;
        if self
            .original
            .as_ref()
            .is_some_and(|original| original.subject != id.sub)
        {
            return Err(AuthError::AccountMismatch);
        }
        let valid_name = |value: &String| {
            !value.is_empty()
                && value.chars().count() <= 254
                && !value.chars().any(char::is_control)
        };
        let login_hint = id.email.filter(valid_name);
        let name = login_hint
            .clone()
            .or_else(|| id.name.filter(valid_name))
            .unwrap_or_default();
        let registration = Registration {
            client_id: grant.client_id,
            subject: id.sub,
            name,
            login_hint,
        };
        let credentials = reply.into_credentials(None)?;
        if cancel.cancelled() {
            let _ = api.revoke(&registration, &credentials);
            return Err(AuthError::Cancelled);
        }
        Ok((registration, credentials))
    }

    fn wait(&self, cancel: &Cancellation) -> Result<Grant> {
        let deadline = Instant::now() + CALLBACK_TIMEOUT;
        while Instant::now() < deadline {
            cancelled(cancel)?;
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let grant = receive(&mut stream).and_then(|query| {
                        read_grant(
                            &query,
                            &self.state,
                            self.original.as_ref().map(|r| r.client_id.as_str()),
                        )
                    });
                    let valid = grant.is_ok() || matches!(grant, Err(AuthError::Declined));
                    let (status, message) = if valid {
                        ("200 OK", "Return to Auler to finish connecting.")
                    } else {
                        (
                            "400 Bad Request",
                            "This response does not match the current Auler connection.",
                        )
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
                        message.len()
                    );
                    if valid {
                        return grant;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return Err(AuthError::Browser),
            }
        }
        Err(AuthError::Timeout)
    }
}

fn receive(stream: &mut TcpStream) -> Result<Zeroizing<String>> {
    let io_timeout = Some(Duration::from_millis(700));
    stream
        .set_read_timeout(io_timeout)
        .map_err(|_| AuthError::Browser)?;
    stream
        .set_write_timeout(io_timeout)
        .map_err(|_| AuthError::Browser)?;
    let mut line = Zeroizing::new(String::new());
    BufReader::new(stream)
        .take(16 * 1024)
        .read_line(&mut line)
        .map_err(|_| AuthError::Browser)?;
    if !line.ends_with('\n') {
        return Err(AuthError::Protocol);
    }
    let mut parts = line.split_ascii_whitespace();
    if parts.next() != Some("GET") {
        return Err(AuthError::Protocol);
    }
    let (path, query) = parts
        .next()
        .and_then(|target| target.split_once('?'))
        .ok_or(AuthError::Protocol)?;
    if path != CALLBACK_PATH || !matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(AuthError::Protocol);
    }
    Ok(Zeroizing::new(query.to_owned()))
}

struct Grant {
    code: Secret,
    client_id: String,
}

fn read_grant(query: &str, state: &str, expected_client: Option<&str>) -> Result<Grant> {
    let mut values = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if values
            .insert(key, Zeroizing::new(value.into_owned()))
            .is_some()
        {
            return Err(AuthError::Protocol);
        }
    }
    if values.get("state").map(|value| value.as_str()) != Some(state) {
        return Err(AuthError::Protocol);
    }
    if let Some(error) = values.get("error") {
        return match error.as_str() {
            "access_denied" if !values.contains_key("code") => Err(AuthError::Declined),
            _ => Err(AuthError::Protocol),
        };
    }
    let client_id = match (values.get("client_id").map(|v| v.as_str()), expected_client) {
        (Some(actual), Some(expected)) if actual != expected => return Err(AuthError::Protocol),
        (Some(client), _) | (None, Some(client)) => client,
        (None, None) => return Err(AuthError::Protocol),
    };
    if client_id == DYNAMIC_CLIENT
        || client_id.is_empty()
        || client_id.len() > 256
        || !client_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(AuthError::Protocol);
    }
    let code = values
        .get("code")
        .filter(|value| !value.is_empty() && value.len() <= 8192)
        .ok_or(AuthError::Protocol)?;
    Ok(Grant {
        code: Secret(code.to_string()),
        client_id: client_id.to_owned(),
    })
}

fn random() -> Result<String> {
    let mut bytes = Zeroizing::new([0_u8; 32]);
    ring::rand::SystemRandom::new()
        .fill(&mut *bytes)
        .map_err(|_| AuthError::Protocol)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cancelled(flag: &Cancellation) -> Result<()> {
    if flag.cancelled() {
        Err(AuthError::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) struct Api {
    agent: ureq::Agent,
    responses: String,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(Duration::from_secs(8))
                .timeout_read(Duration::from_secs(25))
                .timeout_write(Duration::from_secs(15))
                .timeout(Duration::from_secs(180))
                .build(),
            responses: RESPONSES.into(),
        }
    }
}

impl Api {
    fn token(&self, form: &[(&str, &str)]) -> Result<TokenReply> {
        read_json(self.agent.post(TOKEN).send_form(form).map_err(http_error)?)
    }

    fn verify(&self, id_token: &str, audience: &str, nonce: &str) -> Result<Identity> {
        let jwks: KeySet = read_json(self.agent.get(JWKS).call().map_err(http_error)?)?;
        verify_identity(id_token, &jwks, audience, nonce, now())
    }

    pub fn renew(
        &self,
        registration: &Registration,
        credentials: &Credentials,
    ) -> Result<Credentials> {
        let refresh = credentials.refresh.as_ref().ok_or(AuthError::Expired)?;
        self.token(&[
            ("grant_type", "refresh_token"),
            ("client_id", &registration.client_id),
            ("refresh_token", &refresh.0),
            ("resource", RESOURCE),
        ])?
        .into_credentials(Some(credentials.scopes.as_str()))
    }

    pub fn revoke(&self, registration: &Registration, credentials: &Credentials) -> Result<()> {
        let Some(refresh) = &credentials.refresh else {
            return Ok(());
        };
        #[derive(Deserialize)]
        struct Discovery {
            issuer: String,
            revocation_endpoint: String,
        }
        let discovery: Discovery =
            read_json(self.agent.get(DISCOVERY).call().map_err(http_error)?)?;
        let endpoint =
            Url::parse(&discovery.revocation_endpoint).map_err(|_| AuthError::Protocol)?;
        if discovery.issuer != ISSUER
            || endpoint.origin().ascii_serialization() != ISSUER
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(AuthError::Protocol);
        }
        let response = self
            .agent
            .post(endpoint.as_str())
            .send_form(&[
                ("token", &refresh.0),
                ("token_type_hint", "refresh_token"),
                ("client_id", &registration.client_id),
            ])
            .map_err(http_error)?;
        if response.status() == 200 {
            Ok(())
        } else {
            Err(AuthError::Protocol)
        }
    }

    pub fn model_list(&self, credentials: &Credentials) -> Result<Vec<Model>> {
        #[derive(Deserialize)]
        struct Catalog {
            models: Vec<Model>,
        }
        let bearer = credentials.bearer()?;
        let catalog: Catalog = read_json(
            self.agent
                .get(MODELS)
                .set("Authorization", &bearer)
                .call()
                .map_err(http_error)?,
        )?;
        Ok(catalog
            .models
            .into_iter()
            .filter(|model| {
                model.visibility == "list"
                    && !model.slug.is_empty()
                    && !model.display_name.is_empty()
            })
            .collect())
    }

    pub fn respond(
        &self,
        credentials: &Credentials,
        model: &str,
        instructions: &str,
        input: Value,
        cancel: &Cancellation,
    ) -> Result<String> {
        cancelled(cancel)?;
        let bearer = credentials.bearer()?;
        // Use the same plan request fields for chat and the dedicated draft tasks.
        // The prompt and local parser define the draft format.
        let response = self
            .agent
            .post(&self.responses)
            .set("Authorization", &bearer)
            .send_json(json!({
                "model": model,
                "instructions": instructions,
                "input": input,
                "store": false,
                "stream": true,
            }))
            .map_err(responses_http_error)?;
        read_events(response.into_reader(), cancel)
    }
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: Secret,
    refresh_token: Option<Secret>,
    id_token: Option<Secret>,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
    earliest_refresh_at: Option<u64>,
}

impl TokenReply {
    fn into_credentials(self, previous_scopes: Option<&str>) -> Result<Credentials> {
        if !self.token_type.eq_ignore_ascii_case("bearer")
            || self.access_token.0.is_empty()
            || self.expires_in == 0
        {
            return Err(AuthError::Protocol);
        }
        let scopes = self
            .scope
            .or_else(|| previous_scopes.map(str::to_owned))
            .unwrap_or_default();
        if scopes
            .split_whitespace()
            .any(|scope| scope == "offline_access")
            && self
                .refresh_token
                .as_ref()
                .is_none_or(|token| token.0.is_empty())
        {
            return Err(AuthError::Protocol);
        }
        Ok(Credentials {
            access: self.access_token,
            refresh: self.refresh_token,
            scopes,
            expires_at: now().saturating_add(self.expires_in),
            refresh_at: self.earliest_refresh_at.unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<RsaKey>,
}

#[derive(Deserialize)]
struct RsaKey {
    kty: String,
    kid: String,
    n: String,
    e: String,
    alg: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    List(Vec<String>),
}

#[derive(Deserialize)]
struct Identity {
    iss: String,
    aud: Audience,
    azp: Option<String>,
    nonce: String,
    sub: String,
    exp: u64,
    iat: u64,
    nbf: Option<u64>,
    name: Option<String>,
    email: Option<String>,
}

fn verify_identity(
    token: &str,
    keys: &KeySet,
    audience: &str,
    nonce: &str,
    timestamp: u64,
) -> Result<Identity> {
    #[derive(Deserialize)]
    struct Header {
        alg: String,
        kid: String,
    }
    let (signed, signature) = token.rsplit_once('.').ok_or(AuthError::Protocol)?;
    let (header, claims) = signed.split_once('.').ok_or(AuthError::Protocol)?;
    let decode = |value| {
        URL_SAFE_NO_PAD
            .decode(value)
            .map_err(|_| AuthError::Protocol)
    };
    let header: Header =
        serde_json::from_slice(&decode(header)?).map_err(|_| AuthError::Protocol)?;
    if header.alg != "RS256" {
        return Err(AuthError::Protocol);
    }
    let key = keys
        .keys
        .iter()
        .find(|key| {
            key.kid == header.kid
                && key.kty == "RSA"
                && key.alg.as_deref().is_none_or(|alg| alg == "RS256")
        })
        .ok_or(AuthError::Protocol)?;
    let public_key = signature::RsaPublicKeyComponents {
        n: decode(key.n.as_str())?,
        e: decode(key.e.as_str())?,
    };
    public_key
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &decode(signature)?,
        )
        .map_err(|_| AuthError::Protocol)?;
    let claims_bytes = Zeroizing::new(decode(claims)?);
    let id: Identity = serde_json::from_slice(&claims_bytes).map_err(|_| AuthError::Protocol)?;
    let valid_audience = match &id.aud {
        Audience::One(value) => value == audience,
        Audience::List(values) => {
            values.iter().any(|value| value == audience)
                && (values.len() == 1 || id.azp.as_deref() == Some(audience))
        }
    };
    if id.iss != ISSUER
        || !valid_audience
        || id.azp.as_deref().is_some_and(|azp| azp != audience)
        || id.nonce != nonce
        || id.sub.is_empty()
        || id.exp <= timestamp
        || id.iat > timestamp.saturating_add(60)
        || id.nbf.is_some_and(|nbf| nbf > timestamp.saturating_add(60))
    {
        return Err(AuthError::Protocol);
    }
    Ok(id)
}

fn read_json<T: DeserializeOwned>(response: ureq::Response) -> Result<T> {
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .into_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AuthError::Network)?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(AuthError::Protocol);
    }
    serde_json::from_slice(&bytes).map_err(|_| AuthError::Protocol)
}

fn http_error(error: ureq::Error) -> AuthError {
    match error {
        ureq::Error::Status(status, response) => {
            let body = read_json::<Value>(response).unwrap_or_default();
            let code = body["error"]["code"]
                .as_str()
                .or_else(|| body["error"].as_str());
            service_error(code, status)
        }
        ureq::Error::Transport(_) => AuthError::Network,
    }
}

fn responses_http_error(error: ureq::Error) -> AuthError {
    let rejected = matches!(&error, ureq::Error::Status(400 | 422, _));
    match http_error(error) {
        AuthError::Protocol if rejected => AuthError::RequestRejected,
        error => error,
    }
}

fn service_error(code: Option<&str>, status: u16) -> AuthError {
    match code {
        Some("access_denied") => AuthError::Declined,
        Some(
            "subscription_sharing_user_not_eligible"
            | "chatpass_v2_scope_not_authorized"
            | "chatpass_v2_invalid_authorization_context",
        ) => AuthError::Ineligible,
        Some("subscription_sharing_usage_limit_exceeded") => AuthError::Limit,
        Some(
            "subscription_sharing_unsupported_capability"
            | "unsupported_parameter"
            | "unsupported_value"
            | "invalid_prompt",
        ) => AuthError::RequestRejected,
        Some(
            "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
            | "subscription_sharing_invalid_user",
        ) => AuthError::Expired,
        Some(
            "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable",
        ) => AuthError::Unavailable,
        _ => match status {
            401 => AuthError::Expired,
            403 => AuthError::Ineligible,
            429 => AuthError::Limit,
            500..=599 => AuthError::Unavailable,
            _ => AuthError::Protocol,
        },
    }
}

pub(crate) fn benchmark_stream() -> bool {
    const TEXT: &str = "Synthetic scheduling note for the fictional department. ";
    let delta = r#"data: {"type":"response.output_text.delta","delta":"Synthetic scheduling note for the fictional department. "}"#;
    let mut stream = format!("{delta}\n\n").repeat(256);
    stream.push_str("data: {\"type\":\"response.completed\"}\n\n");
    read_events(stream.as_bytes(), &Cancellation::default())
        .is_ok_and(|text| text == TEXT.repeat(256))
}

fn read_events(reader: impl Read, cancel: &Cancellation) -> Result<String> {
    let mut reader = BufReader::new(reader);
    let mut event = String::new();
    let mut text = String::new();
    let mut finalized = String::new();
    let mut refused = false;
    let mut line = String::new();
    loop {
        cancelled(cancel)?;
        line.clear();
        if (&mut reader)
            .take(MAX_BODY + 1)
            .read_line(&mut line)
            .map_err(|_| AuthError::Network)?
            == 0
        {
            return Err(AuthError::Unavailable);
        }
        if !line.ends_with('\n') || line.len() as u64 > MAX_BODY {
            return Err(AuthError::Protocol);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(data) = line.strip_prefix("data:") {
            let data = data.strip_prefix(' ').unwrap_or(data);
            if !event.is_empty() {
                event.push('\n');
            }
            event.push_str(data);
            if event.len() as u64 > MAX_BODY {
                return Err(AuthError::Protocol);
            }
        } else if line.is_empty() && !event.is_empty() {
            if event == "[DONE]" {
                return Err(AuthError::Unavailable);
            }
            let value: Value = serde_json::from_str(&event).map_err(|_| AuthError::Protocol)?;
            event.clear();
            match value["type"].as_str() {
                Some("response.output_text.delta") => {
                    append_text(
                        &mut text,
                        value["delta"].as_str().ok_or(AuthError::Protocol)?,
                    )?;
                }
                Some("response.output_text.done") => {
                    append_text(
                        &mut finalized,
                        value["text"].as_str().ok_or(AuthError::Protocol)?,
                    )?;
                }
                Some("response.refusal.delta" | "response.refusal.done") => refused = true,
                Some("response.completed") => {
                    if refused {
                        return Err(AuthError::Refused);
                    }
                    if let Some(output) = value["response"].get("output") {
                        return completed_text(output.as_array().ok_or(AuthError::Protocol)?);
                    }
                    if !finalized.trim().is_empty() {
                        return Ok(finalized);
                    }
                    return if text.trim().is_empty() {
                        Err(AuthError::EmptyReply)
                    } else {
                        Ok(text)
                    };
                }
                Some("response.failed" | "error") => {
                    let code = value["response"]["error"]["code"]
                        .as_str()
                        .or_else(|| value["error"]["code"].as_str())
                        .or_else(|| value["code"].as_str());
                    return Err(service_error(code, 0));
                }
                Some("response.incomplete") => return Err(AuthError::Incomplete),
                _ => {}
            }
        }
    }
}

fn completed_text(output: &[Value]) -> Result<String> {
    let mut text = String::new();
    let messages = output.iter().filter(|item| {
        item["type"] == "message" && item["role"] == "assistant" && item["phase"] != "commentary"
    });
    for message in messages {
        let parts = message["content"].as_array().ok_or(AuthError::Protocol)?;
        for part in parts {
            match part["type"].as_str() {
                Some("refusal") => return Err(AuthError::Refused),
                Some("output_text") => {
                    append_text(&mut text, part["text"].as_str().ok_or(AuthError::Protocol)?)?
                }
                _ => {}
            }
        }
    }
    if text.trim().is_empty() {
        return Err(AuthError::EmptyReply);
    }
    Ok(text)
}

fn append_text(text: &mut String, part: &str) -> Result<()> {
    if text.len() + part.len() > MAX_BODY as usize {
        return Err(AuthError::Protocol);
    }
    text.push_str(part);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_uses_loopback_state_and_pkce_and_rejects_unsolicited_callbacks() {
        let auth = Authorization::begin("urn:uuid:test-host", None, false).unwrap();
        let query: BTreeMap<_, _> = auth.url.query_pairs().collect();
        assert_eq!(query["client_id"], DYNAMIC_CLIENT);
        assert_eq!(query["redirect_uri"], auth.redirect.as_str());
        assert_eq!(auth.redirect.host_str(), Some("127.0.0.1"));
        assert_eq!(auth.redirect.path(), CALLBACK_PATH);
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(
            query["code_challenge"],
            URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, auth.verifier.as_bytes()))
        );
        assert!(
            read_grant(
                "state=wrong&code=code&client_id=oaiapp_test",
                &auth.state,
                None
            )
            .is_err()
        );
        assert!(
            read_grant(
                &format!(
                    "state={}&state=other&code=code&client_id=oaiapp_test",
                    auth.state
                ),
                &auth.state,
                None
            )
            .is_err()
        );
        assert!(
            read_grant(
                &format!("state={}&code=code&client_id=oaiapp_test", auth.state),
                &auth.state,
                Some("oaiapp_other")
            )
            .is_err()
        );
        assert_eq!(
            read_grant(
                &format!("state={}&code=code&client_id=oaiapp_test", auth.state),
                &auth.state,
                None
            )
            .unwrap()
            .client_id,
            "oaiapp_test"
        );
    }

    #[test]
    fn streaming_requires_completion_and_reports_early_or_late_plan_errors() {
        let cancel = Cancellation::default();
        let delta =
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"가상 결과\"}\r\n\r\n";
        assert_eq!(
            read_events(delta.as_bytes(), &cancel),
            Err(AuthError::Unavailable)
        );
        let completed = format!("{delta}data: {{\"type\":\"response.completed\"}}\n\n");
        assert_eq!(
            read_events(completed.as_bytes(), &cancel).unwrap(),
            "가상 결과"
        );
        let failed = format!(
            "{delta}data: {{\"type\":\"response.failed\",\"response\":{{\"error\":{{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}}}}\n\n"
        );
        assert_eq!(
            read_events(failed.as_bytes(), &cancel),
            Err(AuthError::Limit)
        );
        assert_eq!(
            service_error(Some("invalid_grant"), 400),
            AuthError::Expired
        );
    }

    #[test]
    fn final_text_requires_completion_and_refusals_or_empty_output_have_distinct_errors() {
        let cancel = Cancellation::default();
        let done = "data: {\"type\":\"response.output_text.done\",\"text\":\"Final text\"}\n\n";
        assert_eq!(
            read_events(done.as_bytes(), &cancel),
            Err(AuthError::Unavailable)
        );
        let complete = format!("{done}data: {{\"type\":\"response.completed\"}}\n\n");
        assert_eq!(
            read_events(complete.as_bytes(), &cancel).unwrap(),
            "Final text"
        );
        let incomplete = format!("{done}data: {{\"type\":\"response.incomplete\"}}\n\n");
        assert_eq!(
            read_events(incomplete.as_bytes(), &cancel),
            Err(AuthError::Incomplete)
        );
        let empty = format!(
            "{done}data: {{\"type\":\"response.completed\",\"response\":{{\"output\":[]}}}}\n\n"
        );
        assert_eq!(
            read_events(empty.as_bytes(), &cancel),
            Err(AuthError::EmptyReply)
        );
        let refusal = concat!(
            "data: {\"type\":\"response.refusal.done\",\"refusal\":\"Declined\"}\n\n",
            "data: {\"type\":\"response.completed\"}\n\n",
        );
        assert_eq!(
            read_events(refusal.as_bytes(), &cancel),
            Err(AuthError::Refused)
        );
    }

    #[test]
    fn plan_chat_request_uses_plain_transport_and_reads_the_completed_draft() {
        let reply = r#"{"kind":"draft","message":"Sample","document":{"schema":"auler.input.v1","term":{"year":2027,"season":"1"}}}"#;
        let event = json!({
            "type": "response.completed",
            "response": {"output": [
                {"type": "reasoning", "summary": []},
                {"type": "message", "role": "assistant", "phase": "commentary",
                    "content": [{"type": "output_text", "text": "Checking the calendar."}]},
                {"type": "message", "role": "assistant", "phase": "final_answer",
                    "content": [{"type": "output_text", "text": reply}]},
            ]},
        });
        let credentials = Credentials {
            access: Secret("fake-test-token".into()),
            refresh: None,
            scopes: format!("{PLAN_GRANT} resource.invoke"),
            expires_at: now() + 60,
            refresh_at: now() + 60,
        };
        let instructions = "Return a JSON proposal with kind, message and document.";
        let input = json!([{"role": "user", "content": [{"type": "input_text", "text": "Create a sample timetable."}]}]);
        let cancel = Cancellation::default();
        let (api, request) =
            fake_responses("200 OK", "text/event-stream", format!("data: {event}\n\n"));
        assert_eq!(
            api.respond(
                &credentials,
                "sample-model",
                instructions,
                input.clone(),
                &cancel
            )
            .unwrap(),
            reply,
        );
        assert_eq!(
            request.join().unwrap(),
            json!({
                "model": "sample-model", "instructions": instructions, "input": input,
                "store": false, "stream": true,
            })
        );

        let (api, request) = fake_responses(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"code":"subscription_sharing_unsupported_capability","param":"input"}}"#
                .into(),
        );
        assert_eq!(
            api.respond(&credentials, "sample-model", instructions, input, &cancel),
            Err(AuthError::RequestRejected),
        );
        request.join().unwrap();
    }

    fn fake_responses(
        status: &'static str,
        content_type: &'static str,
        body: String,
    ) -> (Api, std::thread::JoinHandle<Value>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let api = Api {
            responses: format!("http://{}/v1/responses", listener.local_addr().unwrap()),
            ..Api::default()
        };
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), "POST /v1/responses HTTP/1.1");
            let mut length = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line.trim_end().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut input = vec![0; length.unwrap()];
            reader.read_exact(&mut input).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            ).unwrap();
            serde_json::from_slice(&input).unwrap()
        });
        (api, worker)
    }

    #[test]
    fn the_local_listener_ignores_unmatched_state_and_accepts_one_grant() {
        let auth = Authorization::begin("urn:uuid:local-test", None, false).unwrap();
        let addr = auth.listener.local_addr().unwrap();
        let state = auth.state.clone();
        let worker = std::thread::spawn(move || {
            auth.wait(&Cancellation::default())
                .map(|grant| grant.client_id)
        });
        for (query, expected) in [
            (
                "state=wrong&code=demo&client_id=oaiapp_demo".to_owned(),
                "400 Bad Request",
            ),
            (
                format!("state={state}&code=demo&client_id=oaiapp_demo"),
                "200 OK",
            ),
        ] {
            let mut socket = TcpStream::connect(addr).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(
                socket,
                "GET {CALLBACK_PATH}?{query} HTTP/1.1\r\nHost: {addr}\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            std::io::BufReader::new(socket)
                .read_line(&mut response)
                .unwrap();
            assert!(response.starts_with(&format!("HTTP/1.1 {expected}")));
        }
        assert_eq!(worker.join().unwrap().unwrap(), "oaiapp_demo");
        let auth = Authorization::begin("urn:uuid:local-test", None, false).unwrap();
        let cancel = Cancellation::default();
        assert!(cancel.cancel());
        assert!(!cancel.begin_commit());
        assert!(matches!(auth.wait(&cancel), Err(AuthError::Cancelled)));
        let committed = Cancellation::default();
        assert!(committed.begin_commit());
        assert!(!committed.cancel());
    }

    #[test]
    fn signed_identity_checks_use_the_issuer_audience_nonce_and_expiry() {
        #[derive(Deserialize)]
        struct TestData {
            token: String,
            jwks: KeySet,
        }
        let test: TestData = serde_json::from_str(include_str!("identity-vector.json")).unwrap();
        let identity = verify_identity(
            &test.token,
            &test.jwks,
            "oaiapp_fictional",
            "synthetic-nonce",
            1_800_000_010,
        )
        .unwrap();
        assert_eq!(identity.sub, "synthetic-user");
        for (aud, nonce, time) in [
            ("wrong", "synthetic-nonce", 1_800_000_010),
            ("oaiapp_fictional", "wrong", 1_800_000_010),
            ("oaiapp_fictional", "synthetic-nonce", 1_800_000_180),
        ] {
            assert!(verify_identity(&test.token, &test.jwks, aud, nonce, time).is_err());
        }
        let (data, sig) = test.token.rsplit_once('.').unwrap();
        let mut corrupt = URL_SAFE_NO_PAD.decode(sig).unwrap();
        corrupt[0] ^= 1;
        let corrupt = format!("{data}.{}", URL_SAFE_NO_PAD.encode(corrupt));
        assert!(
            verify_identity(
                &corrupt,
                &test.jwks,
                "oaiapp_fictional",
                "synthetic-nonce",
                1_800_000_010
            )
            .is_err()
        );
    }
}
