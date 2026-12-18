//! Google Vertex AI as the deep reader.
//!
//! Service-account credentials only. A key file is a thing a user can put on
//! a machine and revoke centrally, which is what a batch job wants; the
//! interactive flows are for a person at a terminal and would make every
//! unattended run a login prompt.
//!
//! Auth is the documented JWT-bearer exchange: sign a short assertion with
//! the key's private half, trade it for an access token, use the token until
//! it expires. Nothing here is Google-specific beyond the endpoints, so a
//! second provider is a second module rather than a rework of this one.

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

/// The fields this reads from a service-account key file.
struct ServiceAccount {
    client_email: String,
    private_key: String,
    project_id: String,
}

pub struct Reader {
    account: ServiceAccount,
    project: String,
    model: String,
    agent: ureq::Agent,
    /// `(token, unix expiry)`, minted on first use.
    token: std::sync::Mutex<Option<(String, u64)>>,
}

impl Reader {
    /// Load a reader from a service-account key.
    ///
    /// Fails here rather than at the first request: a batch that dies on
    /// document forty because the key was malformed has already spent forty
    /// documents' worth of someone's time.
    pub fn open(
        credentials: &std::path::Path,
        project: Option<&str>,
        model: &str,
    ) -> Result<Reader, String> {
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
        Ok(Reader {
            account,
            project,
            model: model.to_string(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS)))
                .build()
                .into(),
            token: std::sync::Mutex::new(None),
        })
    }

    /// A valid access token, minting one if the held token is gone or nearly.
    fn token(&self) -> Result<String, Failure> {
        let now = unix_now();
        let mut held = self
            .token
            .lock()
            .map_err(|_| Failure::Fatal("token lock poisoned".into()))?;
        if let Some((t, expiry)) = held.as_ref() {
            if *expiry > now + REFRESH_MARGIN_SECS {
                return Ok(t.clone());
            }
        }
        let assertion = self.assertion(now).map_err(Failure::Fatal)?;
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

    /// The signed JWT that buys a token.
    fn assertion(&self, now: u64) -> Result<String, String> {
        use rsa::pkcs1v15::SigningKey;
        use rsa::pkcs8::DecodePrivateKey;
        use rsa::signature::{SignatureEncoding, Signer};
        use rsa::RsaPrivateKey;

        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = b64.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({
            "iss": self.account.client_email,
            "scope": SCOPE,
            "aud": TOKEN_URL,
            "iat": now,
            "exp": now + TOKEN_TTL_SECS,
        });
        let claims = b64.encode(serde_json::to_vec(&claims).map_err(|e| e.to_string())?);
        let signing_input = format!("{header}.{claims}");

        let key = RsaPrivateKey::from_pkcs8_pem(&self.account.private_key)
            .map_err(|e| format!("private_key is not a PKCS#8 RSA key: {e}"))?;
        let signature = SigningKey::<sha2::Sha256>::new(key).sign(signing_input.as_bytes());
        Ok(format!(
            "{signing_input}.{}",
            b64.encode(signature.to_bytes())
        ))
    }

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
        self.generate(&request_body(&self.model, bytes, mime, prompt, None))
    }

    /// Send `body` to the model and give back what it wrote.
    fn generate(&self, body: &serde_json::Value) -> Result<Option<String>, String> {
        let url = format!(
            "https://aiplatform.googleapis.com/v1/projects/{}/locations/global\
             /publishers/google/models/{}:generateContent",
            self.project, self.model
        );
        let v = with_retries(
            || {
                let token = self.token()?;
                self.agent
                    .post(&url)
                    .header("Authorization", &format!("Bearer {token}"))
                    .content_type("application/json")
                    .send_json(body)
                    .and_then(|mut resp| resp.body_mut().read_json::<serde_json::Value>())
                    .map_err(|e| Failure::Request("read", e))
            },
            std::thread::sleep,
        )?;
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
}

/// The media resolution a picture is sent to be described at, on a model
/// that takes one per image (Gemini 3): the lowest, at most 280 tokens an
/// image where the default is 1,120 (the provider's documentation, Dec
/// 2026, which calls it "sufficient for most tasks" and keeps `high` for
/// reading fine detail). A description says what kind of picture it is,
/// what it shows and a chart's trend, and is told not to transcribe its
/// labels: what a higher resolution adds is the small text it must not
/// read. A transcription (escalation) keeps the model's default.
pub const DESCRIBE_MEDIA_RESOLUTION: &str = "MEDIA_RESOLUTION_LOW";

/// Whether `model` bills an image by the media resolution asked for
/// (`generationConfig.mediaResolution`): Gemini 3, as for its thinking
/// level. Gemini 2.x bills an image by its tiles, 258 tokens for one of the
/// 768 pixels a description sends, and reads its `LOW` as 64 tokens, too
/// few to tell a chart's trend; it is sent nothing.
fn takes_media_resolution(model: &str) -> bool {
    model.starts_with("gemini-3")
}

/// The body of a `generateContent` request for one image of `mime` and a
/// prompt, at `resolution` where one is given and the model takes it
/// ([`takes_media_resolution`]). One image a request: the global setting is
/// that image's.
fn request_body(
    model: &str,
    bytes: &[u8],
    mime: &str,
    prompt: &str,
    resolution: Option<&str>,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "contents": [{
            "role": "user",
            "parts": [
                { "inlineData": { "mimeType": mime,
                                  "data": base64::engine::general_purpose::STANDARD.encode(bytes) } },
                { "text": prompt },
            ],
        }],
        "generationConfig": {
            // Transcription, not composition: the same pixels should give
            // the same reading every time.
            "temperature": 0,
            "maxOutputTokens": 8000,
            // Thinking is capped deliberately. Measured across reasoning
            // levels, more of it makes transcription *worse* -- the model
            // starts reconciling what it reads with what it expects a
            // document to say -- as well as several times slower.
            "thinkingConfig": if model.starts_with("gemini-3") {
                serde_json::json!({ "thinkingLevel": "LOW" })
            } else {
                serde_json::json!({ "thinkingBudget": 0 })
            },
        },
    });
    if let Some(r) = resolution.filter(|_| takes_media_resolution(model)) {
        body["generationConfig"]["mediaResolution"] = serde_json::Value::from(r);
    }
    body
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
        self.generate(&request_body(
            &self.model,
            &image.bytes,
            image.mime,
            prompt,
            Some(DESCRIBE_MEDIA_RESOLUTION),
        ))
    }
}

/// Why an attempt at a request failed.
enum Failure {
    /// A request failed on the wire or at the service, the reading's own or
    /// the token exchange before it (named here, for the message): made
    /// again when [`retryable`].
    Request(&'static str, ureq::Error),
    /// Nothing a retry can fix: a key that cannot sign, a token response
    /// without a token.
    Fatal(String),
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
        ureq::Error::StatusCode(c) => matches!(c, 429 | 500 | 502 | 503 | 504),
        ureq::Error::Timeout(_) | ureq::Error::Io(_) | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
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

    #[test]
    fn a_description_is_asked_at_the_lowest_media_resolution_a_transcription_at_the_default() {
        let config = |b: serde_json::Value| b["generationConfig"].clone();
        let described = request_body(
            "gemini-3-flash-preview",
            b"x",
            "image/jpeg",
            "Describe",
            Some(DESCRIBE_MEDIA_RESOLUTION),
        );
        assert_eq!(config(described)["mediaResolution"], "MEDIA_RESOLUTION_LOW");
        let read = request_body("gemini-3-flash-preview", b"x", "image/png", "Read", None);
        assert!(config(read.clone()).get("mediaResolution").is_none());
        assert_eq!(
            read["contents"][0]["parts"][0]["inlineData"]["data"],
            "eA=="
        );
        // Gemini 2.x bills by tiles, and reads LOW as too few tokens.
        let older = request_body(
            "gemini-2.5-flash",
            b"x",
            "image/jpeg",
            "Describe",
            Some(DESCRIBE_MEDIA_RESOLUTION),
        );
        assert!(config(older).get("mediaResolution").is_none());
    }
}
