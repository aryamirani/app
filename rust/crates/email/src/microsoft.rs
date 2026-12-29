//! Signing in with Microsoft: in the user's browser (OAuth 2.0 with PKCE, RFC 7636), so Estuary
//! never sees the password, and the tokens that come of it.
//!
//! The refresh token is sealed in the account's folder. Each use of it gives a new one.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use estuary_base::{
    api::email::{EmailPerson, EmailSecurity, EmailServer, EmailSettings},
    error::{CoreError, error_chain},
    secrets::StoreKeys,
};
use reqwest::{Client, Url, header::CONTENT_TYPE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{sync::Mutex, time::Instant};
use tracing::info;

use crate::{
    discover, parse,
    settings::{Failure, Password, check_security, load_sealed, save_sealed},
};

/// Estuary's registration with Microsoft (Entra). Not a secret: it's in the address of the sign-in
/// page, and an app on people's devices couldn't keep one.
const CLIENT_ID: &str = "b8dc48a9-3975-4f8c-b958-cd9047d930dc";
/// Reading and changing mail, sending it, staying signed in, and whose mailbox it is.
const SCOPES: &str = "https://graph.microsoft.com/Mail.ReadWrite \
     https://graph.microsoft.com/Mail.Send offline_access openid email profile";

/// Where mail is read and sent, and where people sign in.
pub(crate) const MAIL_HOST: &str = "graph.microsoft.com";
pub(crate) const SIGN_IN_HOST: &str = "login.microsoftonline.com";

const TOKEN_FILE: &str = "microsoft.sealed";
/// A token this close to its end isn't used any more.
const MARGIN: Duration = Duration::from_secs(5 * 60);

/// `path` on a server from an account's settings.
pub(crate) fn address(server: &EmailServer, path: &str) -> Result<Url, Failure> {
    check_security(server)?;
    let scheme = match server.security {
        EmailSecurity::None => "http",
        _ => "https",
    };
    Url::parse(&format!(
        "{scheme}://{}:{}/{path}",
        server.host, server.port
    ))
    .map_err(|_| Failure::Refused("that isn't a server's address".to_owned()))
}

pub(crate) fn client(settings: &EmailSettings) -> Result<Client, Failure> {
    let is_local = settings.incoming.security == EmailSecurity::None;
    Client::builder()
        .user_agent("Estuary")
        .https_only(!is_local)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        // Answers come from the addresses asked, and a token must go nowhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| Failure::Connection(e.to_string()))
}

/// Bytes as they are written in an address (RFC 4648, 5).
fn url_safe(bytes: &[u8]) -> String {
    parse::base64(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned()
}

fn random() -> Result<String, CoreError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| CoreError::storage(format!("no random numbers: {e}")))?;
    Ok(url_safe(&bytes))
}

/// A sign-in under way in the browser.
pub struct MicrosoftSignIn {
    pub(crate) settings: EmailSettings,
    redirect_uri: String,
    state: String,
    verifier: Password,
    url: String,
}

/// What signing in gives.
pub(crate) struct SignedIn {
    pub(crate) person: EmailPerson,
    pub(crate) tokens: Tokens,
}

pub(crate) struct Tokens {
    refresh: Password,
    access: Option<Access>,
}

struct Access {
    token: Password,
    until: Instant,
}

/// What the server for sign-ins answers.
#[derive(Deserialize)]
struct Answer {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

/// Who signed in, as far as it matters here.
#[derive(Deserialize)]
struct Claims {
    email: Option<String>,
    preferred_username: Option<String>,
    name: Option<String>,
}

impl MicrosoftSignIn {
    /// `address`: who will sign in, to save them typing it again. `redirect_uri`: where the browser
    /// returns to afterwards.
    pub(crate) fn start(
        settings: EmailSettings,
        address: Option<&str>,
        redirect_uri: &str,
    ) -> Result<Self, CoreError> {
        let (state, verifier) = (random()?, random()?);
        let challenge = url_safe(&Sha256::digest(verifier.as_bytes()));
        let mut url = self::address(&settings.outgoing, "common/oauth2/v2.0/authorize")?;
        url.query_pairs_mut()
            .append_pair("client_id", CLIENT_ID)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_mode", "query")
            .append_pair("scope", SCOPES)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if let Some(address) = address {
            url.query_pairs_mut().append_pair("login_hint", address);
        }
        Ok(Self {
            settings,
            redirect_uri: redirect_uri.to_owned(),
            state,
            verifier: Password::new(&verifier),
            url: url.into(),
        })
    }

    /// The page to open in the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `callback`: the address the browser returned to.
    pub(crate) async fn finish(&self, callback: &str) -> Result<SignedIn, CoreError> {
        let code = self.code(callback)?;
        let answer = ask_for_tokens(
            &client(&self.settings)?,
            &self.settings.outgoing,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &self.redirect_uri),
                ("code_verifier", self.verifier.as_str()),
            ],
        )
        .await?;
        let person = answer
            .id_token
            .as_deref()
            .and_then(person_of)
            .ok_or_else(|| {
                CoreError::authentication("Microsoft didn't say which mailbox this is")
            })?;
        let refresh = answer.refresh_token.as_deref().map(Password::new);
        Ok(SignedIn {
            person,
            tokens: Tokens {
                refresh: refresh.ok_or_else(|| {
                    CoreError::authentication("Microsoft didn't let Estuary stay signed in")
                })?,
                access: Access::of(&answer),
            },
        })
    }

    fn code(&self, callback: &str) -> Result<String, CoreError> {
        let url = Url::parse(callback)
            .map_err(|_| CoreError::authentication("the browser came back without an answer"))?;
        let field = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if field("state").as_deref() != Some(&self.state) {
            return Err(CoreError::authentication(
                "that was the answer to another sign-in; please try again",
            ));
        }
        if let Some(error) = field("error") {
            let description = field("error_description").unwrap_or_default();
            return Err(CoreError::authentication(refusal(&error, &description)));
        }
        field("code")
            .ok_or_else(|| CoreError::authentication("the browser came back without an answer"))
    }
}

/// Why Microsoft let nobody in, in the user's words where it's known what it means.
fn refusal(error: &str, description: &str) -> String {
    // "AADSTS65004: User declined to consent to access the app. Trace ID: …"
    let code = description
        .split_once(':')
        .map(|(code, _)| code.trim())
        .filter(|code| code.starts_with("AADSTS"));
    match (code, error) {
        (Some("AADSTS65004"), _) | (None, "access_denied") => {
            "The sign-in was cancelled.".to_owned()
        }
        (
            Some(
                "AADSTS65001" | "AADSTS90093" | "AADSTS90094" | "AADSTS90095" | "AADSTS900941"
                | "AADSTS650056",
            ),
            _,
        )
        | (_, "consent_required") => {
            "Your organisation has to allow Estuary before you can sign in.".to_owned()
        }
        (Some("AADSTS50105"), _) => {
            "Your organisation allows Estuary only for some people, and you aren't one of them yet."
                .to_owned()
        }
        (Some(code), _) => format!("Microsoft refused the sign-in ({code})."),
        (None, error) => format!("Microsoft refused the sign-in ({error})."),
    }
}

/// Reads who signed in. The token comes from Microsoft itself over an encrypted connection, so its
/// signature says nothing more.
fn person_of(id_token: &str) -> Option<EmailPerson> {
    let body = id_token.split('.').nth(1)?;
    let mut body = body.replace('-', "+").replace('_', "/");
    while !body.len().is_multiple_of(4) {
        body.push('=');
    }
    let body = parse::decode(parse::Coding::Base64, body.as_bytes());
    let claims: Claims = serde_json::from_slice(&body).ok()?;
    // At work and school the second is how people sign in, which is mostly their address.
    let address = [claims.email, claims.preferred_username]
        .into_iter()
        .flatten()
        .find_map(|address| Some(discover::valid_address(&address).ok()?.0))?;
    let name = claims
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !name.contains('@'));
    Some(EmailPerson { address, name })
}

async fn ask_for_tokens(
    http: &Client,
    server: &EmailServer,
    fields: &[(&str, &str)],
) -> Result<Answer, Failure> {
    let url = address(server, "common/oauth2/v2.0/token")?;
    // Written the way an address's query is.
    let mut form = url.clone();
    form.query_pairs_mut()
        .append_pair("client_id", CLIENT_ID)
        .append_pair("scope", SCOPES)
        .extend_pairs(fields);
    let form = form.query().unwrap_or_default().to_owned();
    let unreachable = |e: reqwest::Error| Failure::Connection(error_chain(&e.without_url()));
    let response = http
        .post(url)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status();
    let body = response.bytes().await.map_err(unreachable)?;
    let answer: Answer = serde_json::from_slice(&body).map_err(|_| {
        Failure::Connection(format!("Microsoft's sign-in doesn't answer ({status})"))
    })?;
    match &answer.error {
        None => Ok(answer),
        Some(error) if status.is_server_error() || error == "temporarily_unavailable" => Err(
            Failure::Connection(format!("Microsoft's sign-in doesn't work now ({error})")),
        ),
        Some(error) => Err(Failure::SignIn(match error.as_str() {
            "invalid_grant" | "interaction_required" => {
                "Microsoft wants you to sign in again.".to_owned()
            }
            _ => refusal(
                error,
                answer.error_description.as_deref().unwrap_or_default(),
            ),
        })),
    }
}

impl Access {
    fn of(answer: &Answer) -> Option<Self> {
        let lasts = Duration::from_secs(answer.expires_in.unwrap_or(0));
        Some(Self {
            token: Password::new(answer.access_token.as_deref()?),
            until: Instant::now() + lasts.saturating_sub(MARGIN),
        })
    }
}

/// An account's tokens, renewed when they are needed.
pub(crate) struct Session {
    http: Client,
    server: EmailServer,
    dir: PathBuf,
    keys: Arc<StoreKeys>,
    /// Locked while renewing, so that's done once for everyone who waits.
    tokens: Mutex<Tokens>,
}

impl Session {
    pub(crate) fn new(
        http: Client,
        settings: &EmailSettings,
        dir: &Path,
        keys: Arc<StoreKeys>,
        tokens: Tokens,
    ) -> Self {
        Self {
            http,
            server: settings.outgoing.clone(),
            dir: dir.to_owned(),
            keys,
            tokens: Mutex::new(tokens),
        }
    }

    /// The token to show the mail server. `refused`: the one it didn't take just now.
    pub(crate) async fn token(&self, refused: Option<&Password>) -> Result<Password, Failure> {
        let mut tokens = self.tokens.lock().await;
        if let Some(access) = &tokens.access
            && access.until > Instant::now()
            && refused != Some(&access.token)
        {
            return Ok(access.token.clone());
        }
        let answer = ask_for_tokens(
            &self.http,
            &self.server,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", tokens.refresh.as_str()),
            ],
        )
        .await?;
        info!("renewed a Microsoft sign-in");
        let access = Access::of(&answer).ok_or_else(|| {
            Failure::Connection("Microsoft's sign-in answered without a token".to_owned())
        })?;
        let token = access.token.clone();
        tokens.access = Some(access);
        if let Some(refresh) = answer.refresh_token.as_deref().map(Password::new) {
            // The one before still works for a while, should this not be saved.
            save_sealed(
                &self.dir,
                TOKEN_FILE,
                &self.keys,
                refresh.as_str().as_bytes(),
            )
            .await?;
            tokens.refresh = refresh;
        }
        Ok(token)
    }

    /// The user signed in again.
    pub(crate) async fn replace(&self, tokens: Tokens) -> Result<(), CoreError> {
        let mut now = self.tokens.lock().await;
        tokens.save(&self.dir, &self.keys).await?;
        *now = tokens;
        Ok(())
    }
}

impl Tokens {
    pub(crate) async fn load(dir: &Path, keys: &StoreKeys) -> Result<Self, CoreError> {
        let plain = load_sealed(dir, TOKEN_FILE, keys).await?;
        let refresh = std::str::from_utf8(&plain)
            .map_err(|_| CoreError::storage("the Microsoft sign-in is malformed"))?;
        Ok(Self {
            refresh: Password::new(refresh),
            access: None,
        })
    }

    pub(crate) async fn save(&self, dir: &Path, keys: &StoreKeys) -> Result<(), CoreError> {
        save_sealed(dir, TOKEN_FILE, keys, self.refresh.as_str().as_bytes()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETURN: &str = "http://localhost:51234";

    fn start(address: Option<&str>) -> MicrosoftSignIn {
        let settings = discover::microsoft_settings("asha@example.org");
        MicrosoftSignIn::start(settings, address, RETURN).unwrap()
    }

    #[test]
    fn the_browser_opens_microsofts_page_with_a_challenge_and_no_secret() {
        let sign_in = start(Some("asha@example.org"));
        let url = Url::parse(sign_in.url()).unwrap();
        assert_eq!(url.host_str(), Some(SIGN_IN_HOST));
        assert_eq!(url.scheme(), "https");
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["redirect_uri"], RETURN);
        assert_eq!(query["login_hint"], "asha@example.org");
        assert_eq!(
            query["code_challenge"],
            url_safe(&Sha256::digest(sign_in.verifier.as_str().as_bytes()))
        );
        assert!(!sign_in.url().contains(sign_in.verifier.as_str()));
        assert!(!start(None).url().contains("login_hint"));
        assert_ne!(start(None).state, start(None).state);
    }

    #[test]
    fn a_challenge_is_written_as_the_standard_says() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            url_safe(&Sha256::digest(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn only_the_answer_to_this_sign_in_counts() {
        let sign_in = start(None);
        let back = |query: &str| sign_in.code(&format!("{RETURN}/?{query}"));
        let state = &sign_in.state;
        assert_eq!(back(&format!("code=abc&state={state}")).unwrap(), "abc");
        assert!(back("code=abc&state=other").is_err());
        assert!(back("code=abc").is_err());
        assert!(back(&format!("state={state}")).is_err());
        let said = |query: &str| {
            back(&format!("state={state}&{query}"))
                .unwrap_err()
                .to_string()
        };
        assert!(said("error=access_denied").contains("cancelled"));
        assert!(
            said("error=access_denied&error_description=AADSTS90094%3a+Needs+an+admin")
                .contains("organisation has to allow")
        );
        assert!(said("error=x&error_description=AADSTS700016%3a+No").contains("AADSTS700016"));
    }

    #[test]
    fn reads_whose_mailbox_it_is() {
        let token = |claims: &str| format!("e30.{}.x", url_safe(claims.as_bytes()));
        let person = person_of(&token(
            r#"{"preferred_username":"Asha@Students.Example.org","name":"Asha Rão"}"#,
        ))
        .unwrap();
        assert_eq!(person.address, "asha@students.example.org");
        assert_eq!(person.name.as_deref(), Some("Asha Rão"));
        let person = person_of(&token(
            r#"{"email":"a@x.org","preferred_username":"b@x.org","name":"a@x.org"}"#,
        ))
        .unwrap();
        assert_eq!((person.address.as_str(), person.name), ("a@x.org", None));
        assert!(person_of(&token(r#"{"preferred_username":"+91 1234"}"#)).is_none());
        assert!(person_of("nonsense").is_none());
    }
}
