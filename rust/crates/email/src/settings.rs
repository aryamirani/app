//! An account's sign-in, kept as a sealed file in its folder (as the Matrix session is), and what
//! can go wrong on the way to a mail server.

use std::path::Path;

use estuary_base::{
    api::email::{EmailSecurity, EmailServer, EmailSettings},
    error::CoreError,
    secrets::StoreKeys,
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const LOGIN_FILE: &str = "login.sealed";

/// How far back mail is fetched at first, in days.
pub(crate) const DEFAULT_DAYS: u32 = 90;

/// A password: wiped from memory when dropped, never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Password(String);

impl Password {
    /// Google and Apple show app passwords in groups ("abcd efgh ijkl mnop"): the spaces aren't
    /// part of them.
    pub(crate) fn new(typed: &str) -> Self {
        let trimmed = typed.trim();
        let groups: Vec<&str> = trimmed.split([' ', '\u{a0}']).collect();
        let grouped = groups.len() == 4
            && groups
                .iter()
                .all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_lowercase()));
        Self(if grouped {
            groups.concat()
        } else {
            trimmed.to_owned()
        })
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

/// Everything needed to reach a mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Login {
    pub(crate) address: String,
    pub(crate) sender_name: Option<String>,
    pub(crate) password: Password,
    pub(crate) settings: EmailSettings,
    /// How far back mail is kept here; `None`: all of it.
    pub(crate) days: Option<u32>,
    /// Signed in with Microsoft in the browser (`microsoft.rs`), so there's no password.
    #[serde(default)]
    pub(crate) microsoft: bool,
}

impl Login {
    pub(crate) async fn load(dir: &Path, keys: &StoreKeys) -> Result<Self, CoreError> {
        serde_json::from_slice(&load_sealed(dir, LOGIN_FILE, keys).await?)
            .map_err(|e| CoreError::storage(format!("the email sign-in is malformed: {e}")))
    }

    pub(crate) async fn save(&self, dir: &Path, keys: &StoreKeys) -> Result<(), CoreError> {
        let mut plain = serde_json::to_vec(self).map_err(|e| CoreError::storage(e.to_string()))?;
        let saved = save_sealed(dir, LOGIN_FILE, keys, &plain).await;
        plain.zeroize();
        saved
    }
}

/// Reads a secret from the account's folder.
pub(crate) async fn load_sealed(
    dir: &Path,
    name: &str,
    keys: &StoreKeys,
) -> Result<Zeroizing<Vec<u8>>, CoreError> {
    let sealed = tokio::fs::read(dir.join(name))
        .await
        .map_err(|e| CoreError::storage(format!("cannot read the email sign-in: {e}")))?;
    keys.open(&sealed)
}

/// Puts a secret in the account's folder, unreadable to others.
pub(crate) async fn save_sealed(
    dir: &Path,
    name: &str,
    keys: &StoreKeys,
    plain: &[u8],
) -> Result<(), CoreError> {
    let failed =
        |e: std::io::Error| CoreError::storage(format!("cannot save the email sign-in: {e}"));
    let sealed = keys.seal(plain)?;
    // Whole or not at all: a half-written sign-in would lose the account.
    let new = dir.join(format!("{name}.new"));
    tokio::fs::write(&new, sealed).await.map_err(failed)?;
    tokio::fs::rename(&new, dir.join(name))
        .await
        .map_err(failed)
}

/// Why something with a mail server didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The address or password isn't accepted.
    SignIn(String),
    /// The server understood and said no; the connection is fine.
    Refused(String),
    /// The server can't be reached, or stopped making sense: the connection is of no more use.
    Connection(String),
}

impl Failure {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::SignIn(text) | Self::Refused(text) | Self::Connection(text) => text,
        }
    }
}

impl From<Failure> for CoreError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::SignIn(reason) => Self::authentication(reason),
            Failure::Refused(reason) | Failure::Connection(reason) => Self::network(reason),
        }
    }
}

/// Storage trouble while syncing: nothing to do but try again later, like a lost connection.
impl From<CoreError> for Failure {
    fn from(error: CoreError) -> Self {
        Self::Connection(error.to_string())
    }
}

/// Passwords only travel encrypted, except to a server on this very device (a mail bridge such
/// as Proton's).
pub(crate) fn check_security(server: &EmailServer) -> Result<(), Failure> {
    let host = server.host.trim_matches(['[', ']']);
    let local = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if server.security == EmailSecurity::None && !local {
        return Err(Failure::Refused(format!(
            "{} was set up without encryption, which would show your password to others on the way",
            server.host
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use estuary_base::api::email::EmailProvider;

    use super::*;

    #[test]
    fn app_passwords_lose_only_their_grouping() {
        assert_eq!(
            Password::new(" abcd efgh ijkl mnop ").as_str(),
            "abcdefghijklmnop"
        );
        assert_eq!(
            Password::new("correct horse battery staple").as_str(),
            "correct horse battery staple"
        );
        assert_eq!(Password::new("two words").as_str(), "two words");
        assert_eq!(format!("{:?}", Password::new("secret")), "Password(…)");
    }

    #[tokio::test]
    async fn the_sign_in_is_sealed_on_disk() {
        let dir = std::env::temp_dir().join(format!("estuary-email-login-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let keys = StoreKeys::derive(&[3u8; 32]).unwrap();
        let server = |host: &str, port| EmailServer {
            host: host.to_owned(),
            port,
            security: EmailSecurity::Tls,
        };
        let login = Login {
            address: "asha@example.org".to_owned(),
            sender_name: None,
            password: Password::new("very-secret"),
            settings: EmailSettings {
                provider: EmailProvider::Other,
                username: "asha@example.org".to_owned(),
                incoming: server("imap.example.org", 993),
                outgoing: server("smtp.example.org", 465),
            },
            days: Some(90),
            microsoft: false,
        };
        login.save(&dir, &keys).await.unwrap();
        let bytes = std::fs::read(dir.join(LOGIN_FILE)).unwrap();
        for secret in ["very-secret", "asha"] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
        assert_eq!(Login::load(&dir, &keys).await.unwrap(), login);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_connections_only_stay_on_the_device() {
        let server = |host: &str, security| EmailServer {
            host: host.to_owned(),
            port: 143,
            security,
        };
        assert!(check_security(&server("127.0.0.1", EmailSecurity::None)).is_ok());
        assert!(check_security(&server("localhost", EmailSecurity::None)).is_ok());
        assert!(check_security(&server("[::1]", EmailSecurity::None)).is_ok());
        assert!(check_security(&server("192.168.1.5", EmailSecurity::None)).is_err());
        assert!(check_security(&server("localhost.example.org", EmailSecurity::None)).is_err());
        assert!(check_security(&server("mail.example.org", EmailSecurity::StartTls)).is_ok());
    }
}
