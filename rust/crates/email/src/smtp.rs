//! Handing mail to the server that sends it (SMTP).

use std::{net::Ipv4Addr, time::Duration};

use estuary_base::api::email::EmailSecurity;
use lettre::{
    Address,
    transport::smtp::{
        Error,
        authentication::{Credentials, DEFAULT_MECHANISMS},
        client::{AsyncSmtpConnection, TlsParameters},
        commands::{Data, Mail, Rcpt},
        extension::{ClientId, Extension, MailBodyParameter, MailParameter},
    },
};
use tokio::time::timeout;

use crate::settings::{Failure, Login, check_security};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// For the mail itself, files included.
const SEND_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How handing over a mail went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotSent {
    /// The server won't take it, now or later.
    Rejected(String),
    /// Not now (no connection, a busy server, a password that changed): try again.
    Later(Failure),
    /// The connection ended after the mail was handed over and before the server said that it
    /// has it: it may have been sent.
    Unknown,
}

fn failure(error: &Error) -> Failure {
    // The library's text for an answer is "permanent error (535): …": only what the server said.
    let text =
        std::error::Error::source(error).map_or_else(|| error.to_string(), ToString::to_string);
    if error.status().is_some() {
        Failure::Refused(text)
    } else {
        Failure::Connection(text)
    }
}

async fn within<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Failure> {
    match timeout(limit, work).await {
        Ok(result) => result.map_err(|e| failure(&e)),
        Err(_) => Err(Failure::Connection(
            "the sending server doesn't answer".to_owned(),
        )),
    }
}

/// How this device introduces itself: never by its name.
fn hello() -> ClientId {
    ClientId::Ipv4(Ipv4Addr::LOCALHOST)
}

pub(crate) struct Smtp {
    connection: AsyncSmtpConnection,
}

impl Smtp {
    /// Connects and signs in.
    pub(crate) async fn open(login: &Login) -> Result<Self, Failure> {
        let server = &login.settings.outgoing;
        check_security(server)?;
        let host = server.host.trim_matches(['[', ']']);
        let tls = || {
            TlsParameters::builder(host.to_owned())
                .build_rustls()
                .map_err(|e| failure(&e))
        };
        let implicit = match server.security {
            EmailSecurity::Tls => Some(tls()?),
            _ => None,
        };
        let mut connection = within(
            CONNECT_TIMEOUT,
            AsyncSmtpConnection::connect_tokio1(
                (host, server.port),
                Some(CONNECT_TIMEOUT),
                &hello(),
                implicit,
                None,
            ),
        )
        .await?;
        if server.security == EmailSecurity::StartTls {
            if !connection.can_starttls() {
                return Err(Failure::Connection(format!(
                    "{host} doesn't offer a secure connection"
                )));
            }
            within(CONNECT_TIMEOUT, connection.starttls(tls()?, &hello())).await?;
        }
        let credentials = Credentials::new(
            login.settings.username.clone(),
            login.password.as_str().to_owned(),
        );
        // A server on this device may not ask for a password at all.
        if connection
            .server_info()
            .get_auth_mechanism(DEFAULT_MECHANISMS)
            .is_some()
            || server.security != EmailSecurity::None
        {
            timeout(
                ANSWER_TIMEOUT,
                connection.auth(DEFAULT_MECHANISMS, &credentials),
            )
            .await
            .map_err(|_| Failure::Connection("the sending server doesn't answer".to_owned()))?
            .map_err(|e| {
                let text = failure(&e).text().to_owned();
                // "Try again later" is no word against the password.
                if e.is_permanent() {
                    Failure::SignIn(text)
                } else {
                    Failure::Connection(text)
                }
            })?;
        }
        Ok(Self { connection })
    }

    /// Hands over `mail` from `from` to everyone in `to`.
    pub(crate) async fn send(
        &mut self,
        from: &Address,
        to: &[Address],
        mail: &[u8],
    ) -> Result<(), NotSent> {
        let rejected = |result: Result<_, Error>| match result {
            Ok(_) => Ok(()),
            Err(e) if e.is_permanent() => Err(NotSent::Rejected(failure(&e).text().to_owned())),
            Err(e) => Err(NotSent::Later(failure(&e))),
        };
        let silent = || {
            NotSent::Later(Failure::Connection(
                "the sending server doesn't answer".to_owned(),
            ))
        };
        let info = self.connection.server_info();
        let mut options = Vec::new();
        if !from.is_ascii_only() || to.iter().any(|address| !address.is_ascii_only()) {
            if !info.supports_feature(Extension::SmtpUtfEight) {
                return Err(NotSent::Rejected(
                    "the server can't send to an address with letters like these".to_owned(),
                ));
            }
            options.push(MailParameter::SmtpUtfEight);
        }
        if !mail.is_ascii() {
            // Never so: what's written here is encoded for the oldest servers.
            options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
        }
        let start = Mail::new(Some(from.clone()), options);
        rejected(
            timeout(ANSWER_TIMEOUT, self.connection.command(start))
                .await
                .map_err(|_| silent())?,
        )?;
        for address in to {
            let recipient = Rcpt::new(address.clone(), Vec::new());
            // One wrong address stops the mail: better than some getting it and some not.
            rejected(
                timeout(ANSWER_TIMEOUT, self.connection.command(recipient))
                    .await
                    .map_err(|_| silent())?,
            )
            .map_err(|e| match e {
                NotSent::Rejected(text) => NotSent::Rejected(format!("{address}: {text}")),
                other => other,
            })?;
        }
        rejected(
            timeout(ANSWER_TIMEOUT, self.connection.command(Data))
                .await
                .map_err(|_| silent())?,
        )?;
        match timeout(SEND_TIMEOUT, self.connection.message(mail)).await {
            Ok(result @ Err(_)) if matches!(&result, Err(e) if e.status().is_none()) => {
                Err(NotSent::Unknown)
            }
            Ok(result) => rejected(result),
            Err(_) => Err(NotSent::Unknown),
        }
    }

    pub(crate) async fn close(mut self) {
        let _ = timeout(Duration::from_secs(3), self.connection.quit()).await;
    }
}

trait AsciiOnly {
    fn is_ascii_only(&self) -> bool;
}

impl AsciiOnly for Address {
    fn is_ascii_only(&self) -> bool {
        AsRef::<str>::as_ref(self).is_ascii()
    }
}
