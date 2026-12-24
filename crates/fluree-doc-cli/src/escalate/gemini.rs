//! Gemini as the deep reader, on Vertex AI or on the Gemini API.
//!
//! Two ways in, each a credential a user can put on a machine and revoke
//! centrally, which is what a batch job wants; the interactive flows are for
//! a person at a terminal and would make every unattended run a login
//! prompt.
//!
//! - **Vertex AI**, with a service account's key: the documented JWT-bearer
//!   exchange — sign a short assertion with the key's private half, trade it
//!   for an access token, use the token until it expires.
//! - **The Gemini API** (Google AI Studio), with an API key, sent in the
//!   `x-goog-api-key` header and never in the URL, which is what lands in a
//!   proxy's or a server's logs.
//!
//! Both take the same `generateContent` body ([`request_body`]): the
//! Gemini API's reference and guides document the fields it sends
//! (`inlineData`, `generationConfig.responseMimeType` and the OpenAPI
//! `responseSchema` with `propertyOrdering`, `mediaResolution`,
//! `thinkingConfig`; checked 2026-12-18), as Vertex AI's do. Nothing here is
//! Google-specific beyond the endpoints, so a second provider is a second
//! module rather than a rework of this one.

use base64::Engine;
use std::time::{SystemTime, UNIX_EPOCH};

/// How long an assertion — and so the token it buys — is good for. An hour is
/// the maximum Google accepts, and a batch is minutes.
const TOKEN_TTL_SECS: u64 = 3600;

/// Refresh this long before expiry, so a request never carries a token that
/// dies in flight.
const REFRESH_MARGIN_SECS: u64 = 60;

/// Longest one request may take, its response read whole, before it is
/// given up and made again ([`with_retries`]). ureq sets no bound of its own,
/// so a connection the network left hanging waited for ever. The slowest
/// readings measured took about half a minute; four times that leaves a
/// slow reading its time and still bounds a hang.
const REQUEST_TIMEOUT_SECS: u64 = 120;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

/// The Gemini API's `generateContent`, for `{model}`.
const API_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

/// The header the Gemini API reads its key from.
const API_KEY_HEADER: &str = "x-goog-api-key";

/// Most of an error response read for its message: a service's error is a
/// few hundred bytes, and a proxy's page in its place is no message.
const ERROR_BODY_BYTES: u64 = 64 * 1024;

/// The fields this reads from a service-account key file.
struct ServiceAccount {
    client_email: String,
    private_key: String,
    project_id: String,
}

/// A Gemini API key. Never printed: its `Debug` says only that there is
/// one, and every message a request's failure makes is passed through
/// [`ApiKey::redact`] first.
struct ApiKey(String);

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(..)")
    }
}

impl ApiKey {
    /// A key as a file or the environment holds it, the space around it
    /// dropped; `from` names where, for the message, which never quotes
    /// what was read.
    fn parse(raw: &str, from: &str) -> Result<ApiKey, String> {
        let key = raw.trim();
        if key.is_empty() {
            return Err(format!("{from} holds no API key"));
        }
        // A header value: visible ASCII on one line. Anything else is not a
        // key, and sent it would fail as a request this cannot explain.
        if !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!("{from} does not hold an API key alone on one line"));
        }
        Ok(ApiKey(key.to_string()))
    }

    /// `text` with the key, wherever it appears, replaced.
    fn redact(&self, text: &str) -> String {
        text.replace(&self.0, "[redacted]")
    }
}

/// What makes the requests, each of at most `secs`. A redirect is not
/// followed: the API key's header would go along to wherever it leads, and
/// nothing asked here answers with one. It is a failure, as any status that
/// is no success.
fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(secs)))
        .max_redirects(0)
        .build()
        .into()
}

/// Which service a reader calls, and with what it signs in.
enum Service {
    /// Vertex AI, with a service account's key traded for access tokens.
    Vertex {
        account: ServiceAccount,
        project: String,
        /// `(token, unix expiry)`, minted on first use.
        token: std::sync::Mutex<Option<(String, u64)>>,
    },
    /// The Gemini API, with an API key.
    Api(ApiKey),
}

pub struct Reader {
    service: Service,
    model: String,
    agent: ureq::Agent,
    /// Where the Files API is ([`FILES_HOST`]), and how it is waited for.
    files_host: String,
    wait: fn(std::time::Duration),
    /// What the requests made so far were billed, as their answers say.
    usage: std::sync::Mutex<Usage>,
}

/// Tokens billed, as `usageMetadata` reports them, over the requests made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Requests answered.
    pub requests: u64,
    /// `promptTokenCount`: the media and the prompt.
    pub prompt: u64,
    /// `candidatesTokenCount`: the answer.
    pub response: u64,
    /// `thoughtsTokenCount`: the model's thinking, billed as output.
    pub thoughts: u64,
}

impl Usage {
    /// What one response says it was billed, or nothing where it says not.
    fn of(v: &serde_json::Value) -> Usage {
        let m = &v["usageMetadata"];
        let n = |k: &str| m.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
        Usage {
            requests: 1,
            prompt: n("promptTokenCount"),
            response: n("candidatesTokenCount"),
            thoughts: n("thoughtsTokenCount"),
        }
    }

    fn add(&mut self, other: Usage) {
        self.requests += other.requests;
        self.prompt += other.prompt;
        self.response += other.response;
        self.thoughts += other.thoughts;
    }
}

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} request(s): {} prompt tokens, {} response tokens, {} thinking tokens",
            self.requests, self.prompt, self.response, self.thoughts
        )
    }
}

impl Reader {
    /// Load a reader for the service `auth` names, reading its key.
    ///
    /// Fails here rather than at the first request: a batch that dies on
    /// document forty because the key was malformed has already spent forty
    /// documents' worth of someone's time.
    pub fn open(auth: &crate::config::GeminiAuth, model: &str) -> Result<Reader, String> {
        use crate::config::{GeminiAuth, API_KEY_ENV};
        let service = match auth {
            GeminiAuth::ServiceAccount {
                credentials,
                project,
            } => Self::vertex(credentials, project.as_deref())?,
            GeminiAuth::ApiKeyFile(path) => {
                let raw = std::fs::read_to_string(path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                Service::Api(ApiKey::parse(&raw, &path.display().to_string())?)
            }
            GeminiAuth::ApiKeyEnv => {
                let raw = std::env::var(API_KEY_ENV).map_err(|e| format!("{API_KEY_ENV}: {e}"))?;
                Service::Api(ApiKey::parse(&raw, API_KEY_ENV)?)
            }
        };
        Ok(Reader {
            service,
            model: model.to_string(),
            agent: agent(REQUEST_TIMEOUT_SECS),
            files_host: FILES_HOST.into(),
            wait: std::thread::sleep,
            usage: std::sync::Mutex::new(Usage::default()),
        })
    }

    /// What the requests made so far were billed.
    pub fn usage(&self) -> Usage {
        self.usage.lock().map(|u| *u).unwrap_or_default()
    }

    /// Vertex AI, from a service-account key.
    fn vertex(credentials: &std::path::Path, project: Option<&str>) -> Result<Service, String> {
        let text = std::fs::read_to_string(credentials)
            .map_err(|e| format!("{}: {e}", credentials.display()))?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", credentials.display()))?;
        let field = |k: &str| -> Result<String, String> {
            v.get(k)
                .and_then(serde_json::Value::as_str)
                .map(String::from)
                .ok_or_else(|| format!("{}: no {k}", credentials.display()))
        };
        let account = ServiceAccount {
            client_email: field("client_email")?,
            private_key: field("private_key")?,
            project_id: field("project_id")?,
        };
        let project = project.unwrap_or(&account.project_id).to_string();
        Ok(Service::Vertex {
            account,
            project,
            token: std::sync::Mutex::new(None),
        })
    }

    /// A valid access token, minting one if the held token is gone or nearly.
    fn token(
        &self,
        account: &ServiceAccount,
        token: &std::sync::Mutex<Option<(String, u64)>>,
    ) -> Result<String, Failure> {
        let now = unix_now();
        let mut held = token
            .lock()
            .map_err(|_| Failure::Fatal("token lock poisoned".into()))?;
        if let Some((t, expiry)) = held.as_ref() {
            if *expiry > now + REFRESH_MARGIN_SECS {
                return Ok(t.clone());
            }
        }
        let assertion = assertion(account, now).map_err(Failure::Fatal)?;
        let body =
            format!("grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion={assertion}");
        let request = |e| Failure::Request("token request", e);
        let v: serde_json::Value = self
            .agent
            .post(TOKEN_URL)
            .content_type("application/x-www-form-urlencoded")
            .send(&body)
            .map_err(request)?
            .body_mut()
            .read_json()
            .map_err(request)?;
        let token = v
            .get("access_token")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Failure::Fatal(format!("token response had no access_token: {v}")))?
            .to_string();
        *held = Some((token.clone(), now + TOKEN_TTL_SECS));
        Ok(token)
    }

    /// The header that signs a request in: the key itself for the Gemini
    /// API, a token for Vertex AI, minted when there is none or it is old.
    fn credential(&self) -> Result<(&'static str, String), Failure> {
        match &self.service {
            Service::Api(key) => Ok((API_KEY_HEADER, key.0.clone())),
            Service::Vertex { account, token, .. } => Ok((
                "Authorization",
                format!("Bearer {}", self.token(account, token)?),
            )),
        }
    }
}

/// Where `generateContent` is for `model` on `service`. The key is never
/// in it: a URL is what logs keep.
fn endpoint(service: &Service, model: &str) -> String {
    match service {
        Service::Vertex { project, .. } => format!(
            "https://aiplatform.googleapis.com/v1/projects/{project}/locations/global\
             /publishers/google/models/{model}:generateContent"
        ),
        Service::Api(_) => format!("{API_URL}/{model}:generateContent"),
    }
}

/// The signed JWT that buys a token.
fn assertion(account: &ServiceAccount, now: u64) -> Result<String, String> {
    use rsa::pkcs1v15::SigningKey;
    use rsa::pkcs8::DecodePrivateKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::RsaPrivateKey;

    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let header = b64.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = serde_json::json!({
        "iss": account.client_email,
        "scope": SCOPE,
        "aud": TOKEN_URL,
        "iat": now,
        "exp": now + TOKEN_TTL_SECS,
    });
    let claims = b64.encode(serde_json::to_vec(&claims).map_err(|e| e.to_string())?);
    let signing_input = format!("{header}.{claims}");

    let key = RsaPrivateKey::from_pkcs8_pem(&account.private_key)
        .map_err(|e| format!("private_key is not a PKCS#8 RSA key: {e}"))?;
    let signature = SigningKey::<sha2::Sha256>::new(key).sign(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        b64.encode(signature.to_bytes())
    ))
}

impl Reader {
    /// Read one crop rendered by us, which is always a PNG.
    pub fn read(&self, png: &[u8], prompt: &str) -> Result<Option<String>, String> {
        self.read_typed(png, "image/png", prompt)
    }

    /// Send one image of a stated media type with a prompt, and give back
    /// what the model wrote: a transcription asked for by escalation, a
    /// description asked for by `--describe-images` ([`Describer`]).
    ///
    /// Separate from [`Reader::read`] because a source image is passed through
    /// as it arrived: re-encoding a JPEG to PNG to fit one code path would
    /// spend a decode and could only lose detail the reader might have used.
    /// Returns the model's text, or `None` where it returned nothing — a real
    /// answer for an image with nothing printed on it.
    pub fn read_typed(
        &self,
        bytes: &[u8],
        mime: &str,
        prompt: &str,
    ) -> Result<Option<String>, String> {
        self.generate(&Ask {
            media: bytes,
            mime,
            prompt,
            ..Ask::default()
        })
    }

    /// Send one media part and a prompt, as [`Ask`] says, and return the
    /// model's text, or `None` where it returned nothing.
    pub fn generate(&self, ask: &Ask<'_>) -> Result<Option<String>, String> {
        let url = endpoint(&self.service, &self.model);
        let body = request_body(&self.model, ask);
        let failed = |e| read_failure(e, ask);
        let v = with_retries(
            || {
                let (header, value) = self.credential()?;
                let mut resp = self
                    .agent
                    .post(&url)
                    .config()
                    .timeout_global(Some(ask.timeout))
                    // An error status is read for the service's own
                    // message, which says which field it refused.
                    .http_status_as_error(false)
                    .build()
                    .header(header, &value)
                    .content_type("application/json")
                    .send_json(&body)
                    .map_err(failed)?;
                let status = resp.status().as_u16();
                if !(200..300).contains(&status) {
                    let text = resp
                        .body_mut()
                        .with_config()
                        .limit(ERROR_BODY_BYTES)
                        .read_to_string()
                        .unwrap_or_default();
                    return Err(Failure::Status("read", status, error_message(&text)));
                }
                resp.body_mut()
                    .read_json::<serde_json::Value>()
                    .map_err(failed)
            },
            std::thread::sleep,
        )
        .map_err(|e| self.redact(&e))?;
        if let Ok(mut u) = self.usage.lock() {
            u.add(Usage::of(&v));
        }
        // A reading that stopped early is not a short reading, it is half of
        // one — and it looks exactly like a complete reading of a shorter
        // page. Nothing downstream can tell the difference, and a page
        // reading replaces a whole page, so this has to fail rather than
        // truncate.
        if let Some(reason) = incomplete(&v) {
            return Err(format!("reading stopped early: {reason}"));
        }
        Ok(text_of(&v))
    }

    /// `text` with this reader's key, if it has one, replaced: a message
    /// a request's failure makes is printed, and a service or a proxy may
    /// quote what it was sent.
    fn redact(&self, text: &str) -> String {
        match &self.service {
            Service::Api(key) => key.redact(text),
            Service::Vertex { .. } => text.to_string(),
        }
    }
}

/// The Gemini API's Files API: where a file is uploaded, and where an
/// uploaded file is read and deleted (`{FILES_HOST}/v1beta/{name}`, `name` being
/// `files/<id>`). Checked 2026-12-18 on the "Prompting with media" page
/// (the resumable upload, its headers, the `x-goog-upload-url` answered)
/// and the API reference for files (the `File` resource, its `state`).
const FILES_HOST: &str = "https://generativelanguage.googleapis.com";

/// The largest file the Files API takes: "2 GB per file" (checked
/// 2026-12-18), read as decimal gigabytes, the smaller.
pub const MAX_UPLOAD_BYTES: u64 = 2_000_000_000;

/// How often an uploaded file's state is asked while it is processed, and
/// for how long at most: the provider's own examples wait 5 seconds
/// between checks; a video of an hour is processed in a minute or two.
const POLL_SECS: u64 = 5;
const POLL_LIMIT_SECS: u64 = 900;

/// A file uploaded through the Files API: its resource name, to read its
/// state and delete it, and its URI, to refer to it in a request. The
/// provider keeps it 48 hours unless it is deleted first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub name: String,
    pub uri: String,
}

/// A `File` resource's name, URI and state, as an upload or a read
/// answers it (the upload wraps it in `file`).
fn file_of(v: &serde_json::Value) -> Option<(Uploaded, String)> {
    let f = v.get("file").unwrap_or(v);
    let field = |k: &str| {
        f.get(k)
            .and_then(serde_json::Value::as_str)
            .map(String::from)
    };
    let name = field("name").filter(|n| {
        n.strip_prefix("files/").is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    })?;
    Some((
        Uploaded {
            name,
            uri: field("uri")?,
        },
        field("state").unwrap_or_else(|| "STATE_UNSPECIFIED".into()),
    ))
}

impl Reader {
    /// Upload `bytes`, of type `mime`, through the Files API's resumable
    /// protocol (a start request answered with the URL to send the bytes
    /// to, then the bytes, finalized), and wait until the file is
    /// `ACTIVE`: a video is processed before it can be read. The file is
    /// named by no more than `display`, never by the file's own name.
    ///
    /// Uploaded and then not to be read, it is deleted here. Beside the
    /// file, or why there is none: why one may be left at the provider, if
    /// one may.
    pub fn upload(
        &self,
        bytes: &[u8],
        mime: &str,
        display: &str,
    ) -> (Result<Uploaded, String>, Option<String>) {
        // A file sent whole whose answer was lost is there under a name
        // never learnt.
        let lost = std::cell::Cell::new(false);
        let left = || {
            lost.get().then(|| {
                "the answer to an upload was lost, and the file's name with it".to_string()
            })
        };
        let (file, state) = match self.send(bytes, mime, display, &lost) {
            Ok(sent) => sent,
            Err(why) => return (Err(why), left()),
        };
        self.hold(&file);
        match self.active(&file, state) {
            Ok(()) => (Ok(file), left()),
            Err(why) => (Err(why), self.delete(&file).err().or_else(left)),
        }
    }

    /// Wait until `file`, in `state`, can be read.
    fn active(&self, file: &Uploaded, mut state: String) -> Result<(), String> {
        let mut waited = 0;
        while state != "ACTIVE" {
            if state == "FAILED" {
                return Err("the provider could not process the file uploaded".into());
            }
            if waited >= POLL_LIMIT_SECS {
                return Err(format!(
                    "the file uploaded was still {state} after {POLL_LIMIT_SECS} s"
                ));
            }
            (self.wait)(std::time::Duration::from_secs(POLL_SECS));
            waited += POLL_SECS;
            state = self.state(file)?;
        }
        Ok(())
    }

    /// Whether the key may be sent to `url`, which the service answered as
    /// where to send the file: an address of Google's.
    fn is_google_s(&self, url: &str) -> bool {
        let host = |u: &str| -> Option<String> {
            let authority = u.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
            (!authority.contains(['@', '\\'])).then(|| {
                let host = authority.split(':').next().unwrap_or_default();
                host.to_ascii_lowercase()
            })
        };
        url.starts_with(&format!("{}/", self.files_host))
            || host(url).is_some_and(|h| h.ends_with(".googleapis.com"))
    }

    /// Send `bytes` as a file: what it is there, and its state. `lost` is
    /// set where one may have arrived whole and its answer did not.
    fn send(
        &self,
        bytes: &[u8],
        mime: &str,
        display: &str,
        lost: &std::cell::Cell<bool>,
    ) -> Result<(Uploaded, String), String> {
        let Service::Api(key) = &self.service else {
            return Err("Vertex AI has no Files API here; a recording past one inline request is read in segments".into());
        };
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(format!(
                "{:.1} GB is past the {:.0} GB a file the Files API takes",
                bytes.len() as f64 / 1e9,
                MAX_UPLOAD_BYTES as f64 / 1e9
            ));
        }
        // A minute, and a second for each half megabyte sent.
        let timeout =
            std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS + bytes.len() as u64 / 500_000);
        let v = with_retries(
            || {
                let start = self
                    .agent
                    .post(&format!("{}/upload/v1beta/files", self.files_host))
                    .config()
                    .http_status_as_error(false)
                    .build()
                    .header(API_KEY_HEADER, &key.0)
                    .header("X-Goog-Upload-Protocol", "resumable")
                    .header("X-Goog-Upload-Command", "start")
                    .header(
                        "X-Goog-Upload-Header-Content-Length",
                        &bytes.len().to_string(),
                    )
                    .header("X-Goog-Upload-Header-Content-Type", mime)
                    .content_type("application/json")
                    .send_json(serde_json::json!({ "file": { "display_name": display } }))
                    .map_err(|e| Failure::Request("upload", e))?;
                let status = start.status().as_u16();
                if !(200..300).contains(&status) {
                    return Err(status_failure("upload", start));
                }
                let url = start
                    .headers()
                    .get("x-goog-upload-url")
                    .and_then(|u| u.to_str().ok())
                    .filter(|u| self.is_google_s(u))
                    .ok_or_else(|| {
                        Failure::Fatal(
                            "the upload was answered with no URL of Google's to send the file to"
                                .into(),
                        )
                    })?
                    .to_string();
                let mut sent = self
                    .agent
                    .post(&url)
                    .config()
                    .timeout_global(Some(timeout))
                    .http_status_as_error(false)
                    .build()
                    .header(API_KEY_HEADER, &key.0)
                    .header("X-Goog-Upload-Offset", "0")
                    .header("X-Goog-Upload-Command", "upload, finalize")
                    .send(bytes)
                    .map_err(|e| {
                        lost.set(true);
                        Failure::Request("upload", e)
                    })?;
                let status = sent.status().as_u16();
                if !(200..300).contains(&status) {
                    return Err(status_failure("upload", sent));
                }
                sent.body_mut()
                    .read_json::<serde_json::Value>()
                    .map_err(|e| {
                        lost.set(true);
                        Failure::Request("upload", e)
                    })
            },
            self.wait,
        )
        .map_err(|e| key.redact(&e))?;
        file_of(&v).ok_or_else(|| {
            lost.set(true);
            "the upload was answered with no file".to_string()
        })
    }

    /// An uploaded file's state (`PROCESSING`, `ACTIVE`, `FAILED`).
    fn state(&self, file: &Uploaded) -> Result<String, String> {
        let Service::Api(key) = &self.service else {
            return Err("no Files API".into());
        };
        let url = format!("{}/v1beta/{}", self.files_host, file.name);
        let v = with_retries(
            || {
                let mut r = self
                    .agent
                    .get(&url)
                    .config()
                    .http_status_as_error(false)
                    .build()
                    .header(API_KEY_HEADER, &key.0)
                    .call()
                    .map_err(|e| Failure::Request("file state", e))?;
                if !(200..300).contains(&r.status().as_u16()) {
                    return Err(status_failure("file state", r));
                }
                r.body_mut()
                    .read_json::<serde_json::Value>()
                    .map_err(|e| Failure::Request("file state", e))
            },
            self.wait,
        )
        .map_err(|e| key.redact(&e))?;
        file_of(&v)
            .map(|(_, s)| s)
            .ok_or_else(|| "the file's state was answered with no file".into())
    }

    /// Delete an uploaded file, rather than leave it the 48 hours the
    /// provider keeps it.
    pub fn delete(&self, file: &Uploaded) -> Result<(), String> {
        let Service::Api(key) = &self.service else {
            return Err("no Files API".into());
        };
        let url = format!("{}/v1beta/{}", self.files_host, file.name);
        let deleted = with_retries(|| delete_file(&self.agent, &url, key), self.wait)
            .map_err(|e| key.redact(&e));
        if let Ok(mut held) = HELD.lock() {
            held.retain(|h| h.url != url);
        }
        deleted
    }

    /// Have `file` deleted if this process is interrupted before it is
    /// ([`Reader::delete`]).
    fn hold(&self, file: &Uploaded) {
        let Service::Api(key) = &self.service else {
            return;
        };
        if let Ok(mut held) = HELD.lock() {
            held.push(Held {
                url: format!("{}/v1beta/{}", self.files_host, file.name),
                key: ApiKey(key.0.clone()),
            });
        }
        // Set once, where something is uploaded: no other run's way of
        // being interrupted changes. One that cannot be set leaves the file
        // the 48 hours, as a kill does.
        static SET: std::sync::Once = std::sync::Once::new();
        SET.call_once(|| {
            let ignored = Ignored::now();
            let _ = ctrlc::set_handler(interrupted);
            ignored.restore();
        });
    }
}

/// A file uploaded and not deleted yet: what deletes it.
struct Held {
    url: String,
    key: ApiKey,
}

static HELD: std::sync::Mutex<Vec<Held>> = std::sync::Mutex::new(Vec::new());

/// How long an interrupted run stays to delete a file.
const LAST_DELETE_SECS: u64 = 10;

/// What a program its user interrupted exits with, as a shell reports it.
const INTERRUPTED: i32 = 130;

/// The run is interrupted: what is uploaded is deleted, then it ends. Again,
/// and it ends at once.
fn interrupted() {
    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ONCE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(INTERRUPTED);
    }
    // Beside the thread that is told of signals, which hears the second.
    let deleting = std::thread::Builder::new().spawn(|| {
        let _none_held = delete_held();
        std::process::exit(INTERRUPTED);
    });
    if deleting.is_err() {
        std::process::exit(INTERRUPTED);
    }
}

/// Delete what is uploaded, every file at once and asked once, and say what
/// is left. Files other documents upload meanwhile are deleted too; none is
/// held any more while what this returns is.
fn delete_held() -> std::sync::MutexGuard<'static, Vec<Held>> {
    let mut said = false;
    loop {
        // Poisoned by a thread that panicked: its files are there all the same.
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_empty() {
            return held;
        }
        let files = std::mem::take(&mut *held);
        drop(held);
        if !said {
            say!("interrupted: deleting what was uploaded (again to leave it there)");
            said = true;
        }
        let agent = agent(LAST_DELETE_SECS);
        std::thread::scope(|s| {
            for h in &files {
                s.spawn(|| {
                    if delete_file(&agent, &h.url, &h.key).is_err() {
                        say!(
                            "warning: interrupted: the file uploaded could not be deleted; the \
                             provider deletes it after 48 hours"
                        );
                    }
                });
            }
        });
    }
}

/// The signals this process was started to ignore, as `nohup` has it ignore
/// the end of its terminal: they stay ignored, whatever handler is set.
#[cfg(unix)]
struct Ignored(Vec<libc::c_int>);

#[cfg(unix)]
impl Ignored {
    fn now() -> Ignored {
        let ignored = |&signal: &libc::c_int| {
            // SAFETY: a null action changes nothing, and what is set is
            // written to `old`, a plain C structure zero is a value of.
            unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                libc::sigaction(signal, std::ptr::null(), &mut old) == 0
                    && old.sa_sigaction == libc::SIG_IGN
            }
        };
        let handled = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
        Ignored(handled.into_iter().filter(ignored).collect())
    }

    fn restore(self) {
        for signal in self.0 {
            // SAFETY: ignoring a signal runs no code of ours.
            unsafe { libc::signal(signal, libc::SIG_IGN) };
        }
    }
}

/// Windows has no signal to ignore.
#[cfg(not(unix))]
struct Ignored;

#[cfg(not(unix))]
impl Ignored {
    fn now() -> Ignored {
        Ignored
    }

    fn restore(self) {}
}

/// One request to delete the file at `url`. One that is not there is deleted:
/// an answer lost is asked for again.
fn delete_file(agent: &ureq::Agent, url: &str, key: &ApiKey) -> Result<(), Failure> {
    let r = agent
        .delete(url)
        .config()
        .http_status_as_error(false)
        .build()
        .header(API_KEY_HEADER, &key.0)
        .call()
        .map_err(|e| Failure::Request("delete", e))?;
    match r.status().as_u16() {
        200..300 | 404 => Ok(()),
        _ => Err(status_failure("delete", r)),
    }
}

/// A response's error status, with what the service said.
fn status_failure(what: &'static str, mut resp: ureq::http::Response<ureq::Body>) -> Failure {
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(ERROR_BODY_BYTES)
        .read_to_string()
        .unwrap_or_default();
    Failure::Status(what, status, error_message(&text))
}

/// What an error response says went wrong: the `error.status` and
/// `error.message` Google's services answer with, else the start of the
/// body as it came.
fn error_message(body: &str) -> String {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let e = parsed.as_ref().map(|v| &v["error"]);
    let field = |k: &str| e.and_then(|e| e.get(k)).and_then(serde_json::Value::as_str);
    match (field("status"), field("message")) {
        (Some(s), Some(m)) => format!("{s}: {m}"),
        (None, Some(m)) => m.to_string(),
        _ => body.trim().chars().take(300).collect(),
    }
}

/// The body of a `generateContent` request for `ask` to `model`.
///
/// With a schema, the answer is asked as JSON that follows it, through
/// `responseMimeType` and `responseSchema`, the OpenAPI subset Vertex AI's
/// structured output takes with `propertyOrdering` (checked 2026-12-18 on
/// its "Structured output" page; its API reference marks both fields
/// deprecated in favour of a newer `responseFormat`, which its guide does
/// not yet document for Gemini 2.5, so the documented pair is kept).
fn request_body(model: &str, ask: &Ask<'_>) -> serde_json::Value {
    let mut config = serde_json::json!({
        // Transcription, not composition: the same pixels should give
        // the same reading every time.
        "temperature": 0,
        "maxOutputTokens": ask.max_output_tokens,
        // Thinking is capped deliberately. Measured across reasoning
        // levels, more of it makes transcription *worse* -- the model
        // starts reconciling what it reads with what it expects a
        // document to say -- as well as several times slower.
        "thinkingConfig": if takes_thinking_level(model) {
            serde_json::json!({ "thinkingLevel": ask.thinking_level(model) })
        } else {
            serde_json::json!({ "thinkingBudget": 0 })
        },
    });
    // Structured output: the answer is JSON that follows the schema.
    if let Some(schema) = ask.schema {
        config["responseMimeType"] = "application/json".into();
        config["responseSchema"] = schema.clone();
    }
    // One media part a request: the global setting is that part's.
    if let Some(r) = ask.resolution.filter(|_| takes_media_resolution(model)) {
        config["mediaResolution"] = r.into();
    }
    let media = match ask.file_uri {
        Some(uri) => serde_json::json!({ "fileData": { "mimeType": ask.mime, "fileUri": uri } }),
        None => serde_json::json!({ "inlineData": { "mimeType": ask.mime,
            "data": base64::engine::general_purpose::STANDARD.encode(ask.media) } }),
    };
    serde_json::json!({
        "contents": [{
            "role": "user",
            "parts": [media, { "text": ask.prompt }],
        }],
        "generationConfig": config,
    })
}

/// One request [`Reader::generate`] sends: a media part, a prompt after
/// it, and what the answer may be.
pub struct Ask<'a> {
    pub media: &'a [u8],
    /// The media type declared for it.
    pub mime: &'a str,
    /// The media uploaded through the Files API ([`Reader::upload`]),
    /// referred to by its URI as `fileData` in place of `media` inline.
    pub file_uri: Option<&'a str>,
    pub prompt: &'a str,
    /// The schema the answer follows, asked as JSON; `None` for text.
    pub schema: Option<&'a serde_json::Value>,
    pub max_output_tokens: u32,
    /// How long the request may take, its response read whole, before it
    /// is given up.
    pub timeout: std::time::Duration,
    /// The media resolution asked for, where the model takes one
    /// ([`takes_media_resolution`]); `None` for the model's default.
    pub resolution: Option<&'a str>,
    /// The thinking level asked for, where the model takes it
    /// ([`takes_minimal_thinking`] for `MINIMAL`); `None` for `LOW`, a
    /// transcription's.
    pub thinking: Option<&'a str>,
    /// Make the request again when it was sent and not answered in time.
    /// The service may bill the one given up, so this is for a request
    /// that costs little.
    pub resend_late: bool,
}

impl Ask<'_> {
    /// The `thinkingLevel` a `model` that takes one
    /// ([`takes_thinking_level`]) is sent: [`Ask::thinking`]
    /// where it takes it, else `LOW`.
    fn thinking_level(&self, model: &str) -> &str {
        match self.thinking {
            Some("MINIMAL") if !takes_minimal_thinking(model) => "LOW",
            Some(level) => level,
            None => "LOW",
        }
    }
}

impl Default for Ask<'_> {
    /// An image's reading: text, at most 8,000 tokens, in
    /// [`REQUEST_TIMEOUT_SECS`].
    fn default() -> Self {
        Ask {
            media: &[],
            mime: "",
            file_uri: None,
            prompt: "",
            schema: None,
            max_output_tokens: 8000,
            timeout: std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS),
            resolution: None,
            thinking: None,
            resend_late: true,
        }
    }
}

/// The media resolution a picture is sent to be described at, on a model
/// that takes one per image (Gemini 3 and later): the lowest, at most 280 tokens an
/// image where the default is 1,120 (the provider's documentation, Dec
/// 2026, which calls it "sufficient for most tasks" and keeps `high` for
/// reading fine detail). A description says what kind of picture it is,
/// what it shows and a chart's trend, and is told not to transcribe its
/// labels: what a higher resolution adds is the small text it must not
/// read. A transcription (escalation) keeps the model's default.
pub const DESCRIBE_MEDIA_RESOLUTION: &str = "MEDIA_RESOLUTION_LOW";

/// Whether `model` bills an image by the media resolution asked for
/// (`generationConfig.mediaResolution`): Gemini 3 and later, as for the
/// thinking level ([`takes_thinking_level`]). Gemini 2.x bills an image by its tiles, 258 tokens for one of the
/// 768 pixels a description sends, and reads its `LOW` as 64 tokens, too
/// few to tell a chart's trend; it is sent nothing.
fn takes_media_resolution(model: &str) -> bool {
    takes_thinking_level(model)
}

/// Whether `model` is asked to think by `thinkingConfig.thinkingLevel`:
/// a Gemini model of generation 3 or later (`gemini-3-flash-preview`,
/// `gemini-3.1-pro-preview`, `gemini-4-neon`). The provider's thinking page
/// (Dec 2026) has Gemini 4 and Gemini 3 take a level, and Gemini 2.5 a
/// `thinkingBudget` only, which it calls deprecated on Gemini 4: there it
/// is mapped to the nearest level with a warning, and a budget of none
/// does not turn off a thinking Gemini 4 cannot be without. Any other id
/// (Gemini 2.x, an alias such as `gemini-flash-latest`) is sent a budget
/// of none, as before.
fn takes_thinking_level(model: &str) -> bool {
    let Some(rest) = model.strip_prefix("gemini-") else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let follows = rest.as_bytes().get(digits);
    digits > 0
        && matches!(follows, None | Some(b'.' | b'-'))
        && rest[..digits].parse::<u32>().is_ok_and(|major| major >= 3)
}

/// The thinking level a picture is asked to be described at, on a Gemini 3
/// model that takes it ([`takes_minimal_thinking`]; `LOW` on one that does
/// not): the lowest, which the provider calls near-off. At `LOW`, a
/// description thought 407 to 1,155 tokens for an answer of 57 to 89, and
/// thinking was 80 to 90 % of its cost; at `MINIMAL` the same eight
/// pictures thought none, and were described as well, cost about a fifth
/// (measured on Gemini 3 Flash, `docs/design/image-description.md`). A
/// transcription keeps `LOW`.
pub const DESCRIBE_THINKING_LEVEL: &str = "MINIMAL";

/// The Gemini 3 models the provider lists as taking the `MINIMAL` thinking
/// level, by the start of their id (its thinking page, Dec 2026): Gemini 3
/// Flash, 3.1 and 3.5 Flash-Lite, 3.6 Flash. Not every Flash does
/// (`gemini-3.8-flash` takes `LOW` at least), nor any Pro (3 Pro takes
/// `LOW` and `HIGH`, 3.1 Pro `LOW` to `HIGH`), nor any Gemini 4 (Carbon,
/// Neon, Hydrogen: `LOW` and up).
const MINIMAL_THINKING_MODELS: [&str; 4] = [
    "gemini-3-flash",
    "gemini-3.1-flash-lite",
    "gemini-3.5-flash-lite",
    "gemini-3.6-flash",
];

/// Whether `model` takes the `MINIMAL` thinking level
/// ([`MINIMAL_THINKING_MODELS`]). A model not listed, a Pro, a later
/// Flash, a Gemini 4, one released since, is sent `LOW`, which every
/// Gemini 3 and 4 model that reads text takes: it thinks more than it need, but it is not
/// refused a level it does not have.
fn takes_minimal_thinking(model: &str) -> bool {
    MINIMAL_THINKING_MODELS.iter().any(|m| {
        model
            .strip_prefix(m)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// A description is asked of the model as a transcription is, the same
/// request with the engine's prompt
/// ([`fluree_doc_image::describe::prompt`]): at temperature 0, so the same
/// pixels are described alike in every run, and at the lowest media
/// resolution where the model takes one ([`DESCRIBE_MEDIA_RESOLUTION`]).
impl fluree_doc_image::describe::Describer for Reader {
    fn model(&self) -> Option<String> {
        Some(self.model.clone())
    }

    fn describe(
        &self,
        image: &fluree_doc_image::describe::Image,
        prompt: &str,
    ) -> fluree_doc_image::describe::Answer {
        self.generate(&Ask {
            media: &image.bytes,
            mime: image.mime,
            prompt,
            resolution: Some(DESCRIBE_MEDIA_RESOLUTION),
            thinking: Some(DESCRIBE_THINKING_LEVEL),
            ..Ask::default()
        })
    }
}

/// Why an attempt at a request failed.
enum Failure {
    /// A request failed on the wire or at the service, the reading's own or
    /// the token exchange before it (named here, for the message): made
    /// again when [`retryable`].
    Request(&'static str, ureq::Error),
    /// The service answered a request (named) with an error status, and
    /// said why: made again when [`retryable_status`].
    Status(&'static str, u16, String),
    /// Nothing a retry can fix: a key that cannot sign, a token response
    /// without a token.
    Fatal(String),
}

/// The failure `e` of the request for `ask`: one a retry cannot help where
/// the request may have reached the service, was not answered in time, and
/// is not to be sent twice ([`Ask::resend_late`]). A name that did not
/// resolve or a connection never made sent nothing, and is tried again.
fn read_failure(e: ureq::Error, ask: &Ask<'_>) -> Failure {
    use ureq::Timeout::{Connect, Resolve};
    match e {
        ureq::Error::Timeout(t) if !ask.resend_late && !matches!(t, Resolve | Connect) => {
            Failure::Fatal(format!(
                "read failed: no answer within {} seconds; not sent again, as the request \
                 given up may be billed",
                ask.timeout.as_secs()
            ))
        }
        e => Failure::Request("read", e),
    }
}

/// Make a request until it is answered: `attempt` makes it once, and is
/// made again after a failure a retry can fix ([`retryable`]), the token
/// exchange's as well as the reading's, `wait`ing longer each time,
/// [`RETRIES`] times at most. A [`Failure::Fatal`] is returned at once.
fn with_retries<T>(
    mut attempt: impl FnMut() -> Result<T, Failure>,
    wait: impl Fn(std::time::Duration),
) -> Result<T, String> {
    let mut last = String::new();
    for n in 0..RETRIES {
        match attempt() {
            Ok(v) => return Ok(v),
            Err(Failure::Fatal(why)) => return Err(why),
            Err(Failure::Request(what, e)) => {
                last = format!("{what} failed: {e}");
                if !retryable(&e) || n + 1 == RETRIES {
                    break;
                }
                wait(std::time::Duration::from_secs(5 * (n as u64 + 1)));
            }
            Err(Failure::Status(what, code, why)) => {
                last = format!("{what} failed: http status {code}: {why}");
                if !retryable_status(code) || n + 1 == RETRIES {
                    break;
                }
                wait(std::time::Duration::from_secs(5 * (n as u64 + 1)));
            }
        }
    }
    Err(last)
}

/// Whether a failed request is worth making again. Rate limits and the
/// transient 5xx family are what a batch meets from the service. So is a
/// transport that fails under the request: a timeout or a dropped
/// connection, which says nothing about the request. ureq reports a socket
/// the network timed out as a timeout (`timeout: global`), as it does a
/// request that outlasts [`REQUEST_TIMEOUT_SECS`].
/// Anything else is a request a retry will not fix.
fn retryable(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::StatusCode(c) => retryable_status(*c),
        ureq::Error::Timeout(_) | ureq::Error::Io(_) | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

/// Whether an error status is worth a request made again: a rate limit or
/// the transient 5xx family.
fn retryable_status(code: u16) -> bool {
    matches!(code, 429 | 500 | 502 | 503 | 504)
}

/// Attempts per crop, including the first.
const RETRIES: u32 = 4;

/// Why a response is not a complete reading, if it is not one.
///
/// `STOP` is the finish this wants. `MAX_TOKENS` means the output budget ran
/// out mid-page; the safety and recitation finishes mean the candidate was
/// withheld. An absent `finishReason` on a candidate that carries text is
/// accepted — some responses omit it — but an absent *candidate* is not a
/// reading at all.
fn incomplete(v: &serde_json::Value) -> Option<String> {
    let candidates = v.get("candidates").and_then(serde_json::Value::as_array);
    let Some(first) = candidates.and_then(|c| c.first()) else {
        // A request that produced no candidate usually says why.
        let why = v
            .get("promptFeedback")
            .and_then(|f| f.get("blockReason"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("no candidate in the response");
        return Some(why.to_string());
    };
    match first
        .get("finishReason")
        .and_then(serde_json::Value::as_str)
    {
        None | Some("STOP") => None,
        Some(other) => Some(other.to_string()),
    }
}

/// The transcription out of a generateContent response.
///
/// A part carrying `thought` is the model reasoning about the image, not a
/// reading of it, and concatenating the two puts commentary into a document.
fn text_of(v: &serde_json::Value) -> Option<String> {
    let parts = v
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;
    let joined: String = parts
        .iter()
        .filter(|p| p.get("thought").and_then(serde_json::Value::as_bool) != Some(true))
        .filter_map(|p| p.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    let trimmed = joined.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `with_retries` over attempts answered in turn, the attempts counted
    /// and no time spent waiting.
    fn attempted(
        answers: Vec<Result<&'static str, Failure>>,
    ) -> (Result<&'static str, String>, usize, Vec<u64>) {
        let answers = std::cell::RefCell::new(answers.into_iter());
        let calls = std::cell::Cell::new(0);
        let waits = std::cell::RefCell::new(Vec::new());
        let got = with_retries(
            || {
                calls.set(calls.get() + 1);
                answers.borrow_mut().next().expect("an answer per attempt")
            },
            |d| waits.borrow_mut().push(d.as_secs()),
        );
        (got, calls.get(), waits.into_inner())
    }

    /// As [`attempted`], each failure the reading request's own.
    fn answering(
        answers: Vec<Result<&'static str, ureq::Error>>,
    ) -> (Result<&'static str, String>, usize, Vec<u64>) {
        attempted(
            answers
                .into_iter()
                .map(|a| a.map_err(|e| Failure::Request("read", e)))
                .collect(),
        )
    }

    /// A Files API on this machine, answering each request as `answer`
    /// says, by its method and path: a status and a body. What it was asked
    /// is sent on, a line each.
    fn files_api(
        answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", server.local_addr().unwrap());
        let (tell, asked) = std::sync::mpsc::channel();
        let here = host.clone();
        std::thread::spawn(move || {
            for c in server.incoming() {
                let mut c = BufReader::new(c.unwrap());
                let mut first = String::new();
                c.read_line(&mut first).unwrap();
                let (mut len, mut line) = (0u64, String::new());
                while c.read_line(&mut line).unwrap() > 2 {
                    let l = line.to_ascii_lowercase();
                    if let Some(n) = l.strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap();
                    }
                    line.clear();
                }
                std::io::copy(&mut c.by_ref().take(len), &mut std::io::sink()).unwrap();
                let mut words = first.split(' ');
                let (method, path) = (words.next().unwrap(), words.next().unwrap());
                let (status, body) = answer(method, path);
                let _ = tell.send(format!("{method} {path}"));
                // A redirect's body is where it leads.
                let (to, body) = match status {
                    300..400 => (body.as_str(), ""),
                    _ => ("", body.as_str()),
                };
                // Status 0: the connection is dropped with no answer.
                if status > 0 {
                    let _ = write!(
                        c.get_mut(),
                        "HTTP/1.1 {status} X\r\nx-goog-upload-url: {here}/send\r\n\
                         location: {to}\r\n\
                         connection: close\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                }
            }
        });
        (host, asked)
    }

    fn reader_of(host: &str) -> Reader {
        Reader {
            service: Service::Api(ApiKey("secret-key".into())),
            model: "m".into(),
            agent: agent(REQUEST_TIMEOUT_SECS),
            files_host: host.into(),
            wait: |_| {},
            usage: Default::default(),
        }
    }

    fn file(state: &str) -> String {
        serde_json::json!({ "file": { "name": "files/a", "uri": "u", "state": state } }).to_string()
    }

    #[test]
    fn a_file_uploaded_and_not_to_be_read_is_deleted_and_one_left_is_said() {
        // What its state is asked to be, and what its deletion is answered.
        for (state, delete, why, left) in [
            ((200, "FAILED"), 200, "could not process", false),
            ((200, "PROCESSING"), 200, "still PROCESSING", false),
            // Its state cannot be read: it is there all the same.
            ((403, ""), 200, "file state failed", false),
            ((500, ""), 404, "file state failed", false),
            ((403, ""), 403, "file state failed", true),
        ] {
            let (host, asked) = files_api(move |method, path| match (method, path) {
                ("POST", "/send") => (200, file("PROCESSING")),
                ("GET", _) => (state.0, file(state.1)),
                ("DELETE", _) => (delete, "{}".into()),
                _ => (200, "{}".into()),
            });
            let (got, undeleted) = reader_of(&host).upload(b"x", "video/mp4", "d");
            let e = got.unwrap_err();
            assert!(e.contains(why), "{e}");
            assert_eq!(undeleted.is_some(), left, "{undeleted:?}");
            let last = asked.try_iter().last();
            assert_eq!(last.as_deref(), Some("DELETE /v1beta/files/a"), "{state:?}");
        }
    }

    #[test]
    fn a_file_whose_answer_was_lost_is_said_to_be_left() {
        let first = std::sync::atomic::AtomicBool::new(true);
        let (host, _asked) = files_api(move |_, path| match path {
            "/send" if first.swap(false, std::sync::atomic::Ordering::SeqCst) => (0, String::new()),
            "/send" => (200, file("ACTIVE")),
            _ => (200, "{}".into()),
        });
        let reader = reader_of(&host);
        let (got, left) = reader.upload(b"x", "video/mp4", "d");
        let uploaded = got.unwrap();
        assert!(left.unwrap().contains("lost"));
        reader.delete(&uploaded).unwrap();
    }

    #[test]
    fn a_file_is_sent_with_the_key_to_google_alone() {
        let r = reader_of(FILES_HOST);
        for (url, google) in [
            (
                "https://generativelanguage.googleapis.com/upload?id=1",
                true,
            ),
            ("https://storage.GoogleAPIs.com:443/x", true),
            ("http://generativelanguage.googleapis.com/x", false),
            ("https://googleapis.com.example.org/x", false),
            ("https://evilgoogleapis.com/x", false),
            ("https://example.org/.googleapis.com", false),
            ("https://a.googleapis.com@example.org/", false),
            ("https://example.org#.googleapis.com", false),
        ] {
            assert_eq!(r.is_google_s(url), google, "{url}");
        }
    }

    /// Run again by the tests below, as a process of its own to interrupt.
    #[cfg(unix)]
    #[test]
    fn interrupted_with_files_uploaded() {
        if let Ok(host) = std::env::var("FDOC_TEST_INTERRUPTED") {
            // Two documents at once, and one after they are deleted.
            let reader = reader_of(&host);
            for _ in 0..2 {
                reader.upload(b"x", "video/mp4", "d").0.unwrap();
            }
            // Asks once more, to say it holds them.
            let _ = reader.state(&Uploaded {
                name: "files/held".into(),
                uri: String::new(),
            });
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }

    /// The test above as a process, its files uploaded to `host`, `asked`
    /// being what that is asked. Started through `sh` after `first`.
    #[cfg(unix)]
    fn holding(
        host: &str,
        asked: &std::sync::mpsc::Receiver<String>,
        first: &str,
    ) -> std::process::Child {
        let run = std::process::Command::new("sh")
            .args(["-c", &format!("{first} exec \"$0\" \"$@\"")])
            .arg(std::env::current_exe().unwrap())
            .args(["interrupted_with_files_uploaded", "--nocapture"])
            .env("FDOC_TEST_INTERRUPTED", host)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        while next(asked) != "GET /v1beta/files/held" {}
        run
    }

    #[cfg(unix)]
    fn next(asked: &std::sync::mpsc::Receiver<String>) -> String {
        asked
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
    }

    /// `SIGTERM` is sent where a user's Ctrl-C would be: a shell has what it
    /// runs in the background, these tests perhaps, ignore `SIGINT`.
    #[cfg(unix)]
    fn send(signal: &str, run: &std::process::Child) {
        let sent = std::process::Command::new("kill")
            .args([signal, &run.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    }

    #[cfg(unix)]
    #[test]
    fn an_interrupted_run_deletes_what_it_uploaded() {
        let (host, asked) = files_api(|_, _| (200, file("ACTIVE")));
        let mut run = holding(&host, &asked, "");
        send("-TERM", &run);
        assert_eq!(next(&asked), "DELETE /v1beta/files/a");
        assert_eq!(next(&asked), "DELETE /v1beta/files/a");
        assert_eq!(run.wait().unwrap().code(), Some(130));
    }

    #[cfg(unix)]
    #[test]
    fn a_run_interrupted_again_ends_at_once() {
        let (host, asked) = files_api(|method, _| {
            if method == "DELETE" {
                // Not answered before the run gives up by itself.
                std::thread::sleep(std::time::Duration::from_secs(2 * LAST_DELETE_SECS));
            }
            (200, file("ACTIVE"))
        });
        let mut run = holding(&host, &asked, "");
        let start = std::time::Instant::now();
        send("-TERM", &run);
        // Signals pending together are one: the second is sent until heard.
        let code = loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            match run.try_wait().unwrap() {
                Some(code) => break code,
                None => send("-TERM", &run),
            }
        };
        assert_eq!(code.code(), Some(130));
        let took = start.elapsed().as_secs();
        assert!(took < LAST_DELETE_SECS / 2, "{took} s");
    }

    #[cfg(unix)]
    #[test]
    fn a_signal_a_run_is_started_to_ignore_does_not_end_it() {
        let (host, asked) = files_api(|_, _| (200, file("ACTIVE")));
        let mut run = holding(&host, &asked, "trap '' HUP;");
        send("-HUP", &run);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(run.try_wait().unwrap().is_none());
        assert!(asked.try_recv().is_err());
        send("-TERM", &run);
        assert_eq!(run.wait().unwrap().code(), Some(130));
    }

    #[test]
    fn the_key_follows_no_redirect() {
        let (elsewhere, asked) = files_api(|_, _| (200, file("ACTIVE")));
        let (host, _) = files_api(move |_, _| (307, format!("{elsewhere}/x")));
        let reader = reader_of(&host);
        let uploaded = Uploaded {
            name: "files/a".into(),
            uri: String::new(),
        };
        assert!(reader.upload(b"x", "video/mp4", "d").0.is_err());
        assert!(reader.state(&uploaded).is_err());
        assert!(reader.delete(&uploaded).is_err());
        assert_eq!(asked.try_iter().count(), 0);
    }

    #[test]
    fn a_recording_is_sent_inline_with_its_schema_as_structured_output() {
        let schema = serde_json::json!({ "type": "OBJECT", "properties": {} });
        let ask = Ask {
            media: b"RIFF",
            mime: "audio/wav",
            prompt: "Transcribe this recording.",
            schema: Some(&schema),
            max_output_tokens: 65_536,
            ..Ask::default()
        };
        let body = request_body("gemini-2.5-flash", &ask);
        let parts = &body["contents"][0]["parts"];
        assert_eq!(parts[0]["inlineData"]["mimeType"], "audio/wav");
        assert_eq!(parts[0]["inlineData"]["data"], "UklGRg==");
        assert_eq!(parts[1]["text"], "Transcribe this recording.");
        let config = &body["generationConfig"];
        assert_eq!(config["responseMimeType"], "application/json");
        assert_eq!(config["responseSchema"], schema);
        assert_eq!(config["maxOutputTokens"], 65_536);
        assert!(config.get("responseJsonSchema").is_none());
        // An image's reading asks for text: no schema, no JSON.
        let image = request_body("gemini-2.5-flash", &Ask::default());
        assert!(image["generationConfig"].get("responseSchema").is_none());
        assert_eq!(image["generationConfig"]["maxOutputTokens"], 8000);
    }

    #[test]
    fn an_uploaded_recording_is_referred_to_by_its_uri_not_sent_inline() {
        let ask = Ask {
            media: b"ignored",
            mime: "video/mp4",
            file_uri: Some("https://generativelanguage.googleapis.com/v1beta/files/abc-1"),
            prompt: "p",
            ..Ask::default()
        };
        let body = request_body("gemini-3-flash-preview", &ask);
        let part = &body["contents"][0]["parts"][0];
        assert!(part.get("inlineData").is_none(), "{part}");
        assert_eq!(part["fileData"]["mimeType"], "video/mp4");
        assert_eq!(
            part["fileData"]["fileUri"],
            "https://generativelanguage.googleapis.com/v1beta/files/abc-1"
        );
    }

    #[test]
    fn a_file_is_read_from_an_upload_s_answer_and_its_name_is_held_to_files_id() {
        let up = serde_json::json!({ "file": {
            "name": "files/abc-1", "uri": "https://x/files/abc-1", "state": "PROCESSING" } });
        let (f, state) = file_of(&up).unwrap();
        assert_eq!(
            (f.name.as_str(), f.uri.as_str(), state.as_str()),
            ("files/abc-1", "https://x/files/abc-1", "PROCESSING")
        );
        // A read answers the resource bare.
        let got = serde_json::json!({ "name": "files/abc-1", "uri": "u", "state": "ACTIVE" });
        assert_eq!(file_of(&got).unwrap().1, "ACTIVE");
        // A name that would reach another path is no file of ours.
        for bad in ["files/../models", "files/", "abc", "files/a?key=1"] {
            let v = serde_json::json!({ "name": bad, "uri": "u" });
            assert!(file_of(&v).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_recording_not_answered_in_time_is_not_sent_again() {
        let recording = Ask {
            timeout: std::time::Duration::from_secs(600),
            resend_late: false,
            ..Ask::default()
        };
        let late = || ureq::Error::Timeout(ureq::Timeout::Global);
        let (got, calls, waits) = attempted(vec![Err(read_failure(late(), &recording))]);
        assert!(
            got.as_ref().is_err_and(|e| e.contains("600 seconds")),
            "{got:?}"
        );
        assert_eq!((calls, waits), (1, vec![]));
        // What sent nothing, and what the service turned away, are tried
        // again.
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        let (got, calls, _) = attempted(vec![
            Err(read_failure(
                ureq::Error::Timeout(ureq::Timeout::Connect),
                &recording,
            )),
            Err(read_failure(ureq::Error::Io(refused), &recording)),
            Err(Failure::Status("read", 503, String::new())),
            Ok("heard"),
        ]);
        assert_eq!((got, calls), (Ok("heard"), 4));
        // An image is, late or not: it costs little.
        let (got, calls, _) =
            attempted(vec![Err(read_failure(late(), &Ask::default())), Ok("read")]);
        assert_eq!((got, calls), (Ok("read"), 2));
    }

    #[test]
    fn the_gemini_api_is_sent_its_key_in_a_header_never_in_the_url() {
        let api = Service::Api(ApiKey("k3y-under-test".into()));
        let url = endpoint(&api, "gemini-3-flash-preview");
        assert_eq!(
            url,
            "https://generativelanguage.googleapis.com/v1beta/models\
             /gemini-3-flash-preview:generateContent"
        );
        assert!(!url.contains("k3y") && !url.contains("key="), "{url}");
        let reader = Reader {
            service: api,
            model: "m".into(),
            agent: agent(REQUEST_TIMEOUT_SECS),
            files_host: FILES_HOST.into(),
            wait: std::thread::sleep,
            usage: Default::default(),
        };
        let (header, value) = reader.credential().ok().unwrap();
        assert_eq!(
            (header, value.as_str()),
            ("x-goog-api-key", "k3y-under-test")
        );
        // Vertex AI keeps its project's endpoint.
        let vertex = Service::Vertex {
            account: ServiceAccount {
                client_email: String::new(),
                private_key: String::new(),
                project_id: String::new(),
            },
            project: "p".into(),
            token: Default::default(),
        };
        assert_eq!(
            endpoint(&vertex, "gemini-2.5-flash"),
            "https://aiplatform.googleapis.com/v1/projects/p/locations/global\
             /publishers/google/models/gemini-2.5-flash:generateContent"
        );
    }

    #[test]
    fn a_key_is_never_quoted_by_what_reports_it() {
        let key = ApiKey("k3y-under-test".into());
        assert_eq!(format!("{key:?}"), "ApiKey(..)");
        assert_eq!(
            key.redact("400: API key k3y-under-test not valid"),
            "400: API key [redacted] not valid"
        );
        // What is not a key alone on one line is refused, and the message
        // names where it was read, not what.
        assert_eq!(
            ApiKey::parse("  k3y-under-test\n", "f").unwrap().0,
            "k3y-under-test"
        );
        for raw in ["", " \n", "k3y under-test", "k3y\nunder-test", "clé"] {
            let why = ApiKey::parse(raw, "/k").unwrap_err();
            assert!(why.starts_with("/k "), "{why}");
            assert!(!why.contains("k3y") && !why.contains("clé"), "{why}");
        }
    }

    #[test]
    fn a_refused_request_says_what_the_service_said() {
        let body = r#"{"error":{"code":400,"message":"Invalid JSON payload received.",
                       "status":"INVALID_ARGUMENT"}}"#;
        assert_eq!(
            error_message(body),
            "INVALID_ARGUMENT: Invalid JSON payload received."
        );
        assert_eq!(
            error_message("<html>bad gateway</html>"),
            "<html>bad gateway</html>"
        );
        // Its status decides a retry as a transport's does.
        let (got, calls, _) = attempted(vec![Err(Failure::Status(
            "read",
            400,
            "INVALID_ARGUMENT: x".into(),
        ))]);
        assert_eq!(calls, 1);
        assert_eq!(
            got.unwrap_err(),
            "read failed: http status 400: INVALID_ARGUMENT: x"
        );
        let (got, calls, _) = attempted(vec![
            Err(Failure::Status("read", 429, "RESOURCE_EXHAUSTED".into())),
            Ok("read"),
        ]);
        assert_eq!((got, calls), (Ok("read"), 2));
    }

    #[test]
    fn both_services_are_sent_one_body_each_documents() {
        // The Gemini API's reference and guides document every field this
        // sends, as Vertex AI's do (checked 2026-12-18), so the body does
        // not depend on the service. The schema goes as `responseSchema`,
        // the OpenAPI subset the media schema is written in (upper-case
        // types, `propertyOrdering`), which the Gemini API's audio guide
        // still sends in its REST example, rather than the JSON Schema
        // `responseJsonSchema` its newer guides show.
        let schema = serde_json::json!({
            "type": "OBJECT",
            "properties": { "a": { "type": "STRING" } },
            "propertyOrdering": ["a"],
        });
        let ask = Ask {
            media: b"x",
            mime: "audio/mp3",
            prompt: "p",
            schema: Some(&schema),
            ..Ask::default()
        };
        let body = request_body("gemini-3-flash-preview", &ask);
        let config = body["generationConfig"].as_object().unwrap();
        let mut keys: Vec<&str> = config.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "maxOutputTokens",
                "responseMimeType",
                "responseSchema",
                "temperature",
                "thinkingConfig"
            ]
        );
        assert_eq!(config["thinkingConfig"]["thinkingLevel"], "LOW");
        assert_eq!(config["responseSchema"]["propertyOrdering"][0], "a");
        let part = &body["contents"][0]["parts"][0]["inlineData"];
        assert_eq!(
            (part["mimeType"].as_str(), part["data"].as_str()),
            (Some("audio/mp3"), Some("eA=="))
        );
    }

    #[test]
    fn what_a_response_was_billed_is_added_up() {
        let mut u = Usage::default();
        u.add(Usage::of(&serde_json::json!({ "usageMetadata": {
            "promptTokenCount": 4416, "candidatesTokenCount": 900,
            "thoughtsTokenCount": 120, "totalTokenCount": 5436 } })));
        // A response that says nothing is still a request.
        u.add(Usage::of(&serde_json::json!({})));
        assert_eq!(
            u,
            Usage {
                requests: 2,
                prompt: 4416,
                response: 900,
                thoughts: 120
            }
        );
        assert_eq!(
            u.to_string(),
            "2 request(s): 4416 prompt tokens, 900 response tokens, 120 thinking tokens"
        );
    }

    #[test]
    fn a_description_is_asked_at_the_lowest_media_resolution_a_transcription_at_the_default() {
        let config = |b: serde_json::Value| b["generationConfig"].clone();
        let describe = |model| {
            request_body(
                model,
                &Ask {
                    media: b"x",
                    mime: "image/jpeg",
                    prompt: "Describe",
                    resolution: Some(DESCRIBE_MEDIA_RESOLUTION),
                    thinking: Some(DESCRIBE_THINKING_LEVEL),
                    ..Ask::default()
                },
            )
        };
        let described = describe("gemini-3-flash-preview");
        assert_eq!(
            config(described.clone())["mediaResolution"],
            "MEDIA_RESOLUTION_LOW"
        );
        // Thought at the lowest level where the model takes it; Gemini 3
        // Pro takes LOW at least, and Gemini 2.x a budget of none.
        assert_eq!(
            config(described)["thinkingConfig"]["thinkingLevel"],
            "MINIMAL"
        );
        assert_eq!(
            config(describe("gemini-3-pro-preview"))["thinkingConfig"]["thinkingLevel"],
            "LOW"
        );
        // Only the models listed as taking MINIMAL are sent it: a Flash
        // that does not take it, a Pro, a model this build does not know,
        // are sent LOW.
        let level = |model| config(describe(model))["thinkingConfig"]["thinkingLevel"].clone();
        for model in [
            "gemini-3-flash",
            "gemini-3.1-flash-lite",
            "gemini-3.5-flash-lite-preview",
            "gemini-3.6-flash",
        ] {
            assert_eq!(level(model), "MINIMAL", "{model}");
        }
        for model in [
            "gemini-3.8-flash",
            "gemini-3.1-pro-preview",
            "gemini-3.1-flash-image",
            "gemini-3.65-flash",
            "gemini-3.9-flash-lite",
            // A listed id followed by more than a "-" suffix is another
            // model: matched on the start alone, it was sent MINIMAL.
            "gemini-3.6-flash8b",
            "gemini-3-flashx",
        ] {
            assert_eq!(level(model), "LOW", "{model}");
        }
        assert_eq!(
            config(describe("gemini-2.5-flash"))["thinkingConfig"]["thinkingBudget"],
            0
        );
        let read = request_body(
            "gemini-3-flash-preview",
            &Ask {
                media: b"x",
                mime: "image/png",
                prompt: "Read",
                ..Ask::default()
            },
        );
        assert!(config(read.clone()).get("mediaResolution").is_none());
        assert_eq!(
            config(read.clone())["thinkingConfig"]["thinkingLevel"],
            "LOW"
        );
        assert_eq!(
            read["contents"][0]["parts"][0]["inlineData"]["data"],
            "eA=="
        );
        // Gemini 2.x bills by tiles, and reads LOW as too few tokens.
        assert!(config(describe("gemini-2.5-flash"))
            .get("mediaResolution")
            .is_none());
    }

    #[test]
    fn gemini_3_and_later_are_asked_a_thinking_level_earlier_models_a_budget() {
        let config = |model, ask: &Ask<'_>| request_body(model, ask)["generationConfig"].clone();
        let described = Ask {
            resolution: Some(DESCRIBE_MEDIA_RESOLUTION),
            thinking: Some(DESCRIBE_THINKING_LEVEL),
            ..Ask::default()
        };
        // Gemini 4 takes a level, LOW and up, not MINIMAL, and a media
        // resolution; a budget is deprecated on it, and none cannot turn
        // its thinking off.
        for model in ["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"] {
            let described = config(model, &described);
            assert_eq!(
                described["thinkingConfig"]["thinkingLevel"], "LOW",
                "{model}"
            );
            assert!(described["thinkingConfig"].get("thinkingBudget").is_none());
            assert_eq!(
                described["mediaResolution"], "MEDIA_RESOLUTION_LOW",
                "{model}"
            );
            let read = config(model, &Ask::default());
            assert_eq!(read["thinkingConfig"]["thinkingLevel"], "LOW", "{model}");
            assert!(read.get("mediaResolution").is_none(), "{model}");
        }
        for model in [
            "gemini-3-flash-preview",
            "gemini-3.1-pro-preview",
            "gemini-10-x",
        ] {
            assert!(takes_thinking_level(model), "{model}");
        }
        // Gemini 2.x, an alias, a family the id does not number, and ids
        // whose number is not a generation are sent a budget of none.
        for model in [
            "gemini-2.5-flash",
            "gemini-2.0-flash",
            "gemini-flash-latest",
            "gemini-nano-banana-3",
            "gemini-30b",
            "gemini-",
            "gemma-3-27b",
        ] {
            assert!(!takes_thinking_level(model), "{model}");
            let described = config(model, &described);
            assert_eq!(described["thinkingConfig"]["thinkingBudget"], 0, "{model}");
            assert!(described.get("mediaResolution").is_none(), "{model}");
        }
    }

    #[test]
    fn a_request_the_network_dropped_is_made_again() {
        // Timed out on the first attempt, answered on the second.
        let (got, calls, waits) = answering(vec![
            Err(ureq::Error::Timeout(ureq::Timeout::Global)),
            Ok("read"),
        ]);
        assert_eq!(got, Ok("read"));
        assert_eq!((calls, waits), (2, vec![5]));
        // A connection reset under the request, and the service's own
        // transient failures, likewise.
        let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        let (got, calls, _) = answering(vec![
            Err(ureq::Error::Io(reset)),
            Err(ureq::Error::StatusCode(503)),
            Ok("read"),
        ]);
        assert_eq!((got, calls), (Ok("read"), 3));
    }

    #[test]
    fn a_request_a_retry_cannot_fix_fails_at_once() {
        let (got, calls, waits) = answering(vec![Err(ureq::Error::StatusCode(400))]);
        assert!(got.unwrap_err().contains("400"));
        assert_eq!((calls, waits.len()), (1, 0));
        // Dropped every time, it fails after the last attempt, as before.
        let (got, calls, waits) = answering(
            (0..RETRIES)
                .map(|_| Err(ureq::Error::Timeout(ureq::Timeout::Global)))
                .collect(),
        );
        assert!(got.unwrap_err().contains("timeout"));
        assert_eq!(calls, RETRIES as usize);
        assert_eq!(waits, vec![5, 10, 15]);
        // Nothing a retry can fix, a key that cannot sign, is no request to
        // make again.
        let (got, calls, _) = attempted(vec![Err(Failure::Fatal("not a PKCS#8 key".into()))]);
        assert_eq!((got, calls), (Err("not a PKCS#8 key".into()), 1));
    }

    #[test]
    fn a_token_exchange_the_network_dropped_is_made_again() {
        // The token request timed out, then the reading went through.
        let token = |e| Failure::Request("token request", e);
        let (got, calls, waits) = attempted(vec![
            Err(token(ureq::Error::Timeout(ureq::Timeout::Global))),
            Ok("read"),
        ]);
        assert_eq!((got, calls, waits), (Ok("read"), 2, vec![5]));
        // A connection refused on the token request, as when a network
        // drops, likewise.
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        let (got, calls, _) = attempted(vec![Err(token(ureq::Error::Io(refused))), Ok("read")]);
        assert_eq!((got, calls), (Ok("read"), 2));
        // A key the service refuses is not tried again, and the message
        // says it was the token request.
        let (got, calls, _) = attempted(vec![Err(token(ureq::Error::StatusCode(400)))]);
        assert_eq!(calls, 1);
        assert!(got.unwrap_err().starts_with("token request failed: "));
    }

    #[test]
    fn a_misconfigured_host_or_certificate_is_not_a_blip() {
        for e in [
            ureq::Error::HostNotFound,
            ureq::Error::Tls("unknown issuer"),
            ureq::Error::BadUri("no host".into()),
        ] {
            assert!(!retryable(&e), "{e}");
        }
    }

    #[test]
    fn a_reading_is_taken_from_the_first_candidate() {
        let v = serde_json::json!({
            "candidates": [{ "content": { "parts": [{ "text": "# Title\n\nbody" }] } }]
        });
        assert_eq!(text_of(&v).as_deref(), Some("# Title\n\nbody"));
    }

    #[test]
    fn a_thought_part_is_not_part_of_the_reading() {
        let v = serde_json::json!({
            "candidates": [{ "content": { "parts": [
                { "text": "Let me look at the layout…", "thought": true },
                { "text": "the actual reading" },
            ] } }]
        });
        assert_eq!(text_of(&v).as_deref(), Some("the actual reading"));
    }

    #[test]
    fn a_truncated_reading_is_refused_rather_than_taken_short() {
        let v = serde_json::json!({
            "candidates": [{
                "finishReason": "MAX_TOKENS",
                "content": { "parts": [{ "text": "# Half a page" }] }
            }]
        });
        assert_eq!(incomplete(&v).as_deref(), Some("MAX_TOKENS"));
    }

    #[test]
    fn a_normal_finish_and_a_missing_one_both_pass() {
        let stop = serde_json::json!({
            "candidates": [{ "finishReason": "STOP", "content": { "parts": [{ "text": "x" }] } }]
        });
        assert_eq!(incomplete(&stop), None);
        let absent = serde_json::json!({
            "candidates": [{ "content": { "parts": [{ "text": "x" }] } }]
        });
        assert_eq!(incomplete(&absent), None);
    }

    #[test]
    fn a_blocked_request_reports_why() {
        let v = serde_json::json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        assert_eq!(incomplete(&v).as_deref(), Some("SAFETY"));
        assert!(incomplete(&serde_json::json!({})).is_some());
    }

    #[test]
    fn an_empty_reading_is_none_rather_than_an_empty_element() {
        let v = serde_json::json!({
            "candidates": [{ "content": { "parts": [{ "text": "   " }] } }]
        });
        assert_eq!(text_of(&v), None);
        assert_eq!(text_of(&serde_json::json!({})), None);
    }
}
