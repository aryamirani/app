//! Finding out how to reach a mailbox from its address: well-known providers, then what the
//! address's domain says about itself, then Thunderbird's public list, then the usual names.
//!
//! Only the domain is ever sent anywhere, never the address.

use std::time::Duration;

use estuary_base::{
    api::email::{
        EmailPerson, EmailProvider, EmailRecipients, EmailSecurity, EmailServer, EmailSettings,
    },
    error::CoreError,
};
use futures_util::{FutureExt, future::join_all};
use tokio::time::timeout;

use crate::{
    imap,
    microsoft::{MAIL_HOST, SIGN_IN_HOST},
    settings::Failure,
};

/// No provider's description is near this big.
const MAX_BYTES: usize = 256 * 1024;

/// `address` in lowercase and without spaces around it, if it looks like an email address; then
/// its two halves.
pub(crate) fn valid_address(address: &str) -> Result<(String, String, String), CoreError> {
    let address = address.trim().to_lowercase();
    let parsed: Result<lettre::Address, _> = address.parse();
    let Ok(parsed) = parsed else {
        return Err(CoreError::invalid_argument("that isn't an email address"));
    };
    if !parsed.domain().contains('.') && !parsed.domain().eq_ignore_ascii_case("localhost") {
        return Err(CoreError::invalid_argument("that isn't an email address"));
    }
    let (local, domain) = (parsed.user().to_owned(), parsed.domain().to_owned());
    Ok((address, local, domain))
}

/// Who a new mail goes to, and what it's about.
#[derive(Debug, Default)]
pub(crate) struct MailLink {
    pub(crate) recipients: EmailRecipients,
    pub(crate) subject: String,
}

/// Reads an email address, or a `mailto:` link (RFC 6068).
pub(crate) fn mail_link(link: &str) -> Result<MailLink, CoreError> {
    fn people(list: &str) -> Vec<EmailPerson> {
        list.split(',')
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .map(|address| EmailPerson {
                address: address.to_owned(),
                name: None,
            })
            .collect()
    }
    let link = link.trim();
    let is_link = link
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"));
    if !is_link {
        return Ok(MailLink {
            recipients: EmailRecipients {
                to: people(link),
                ..EmailRecipients::default()
            },
            subject: String::new(),
        });
    }
    let (to, fields) = link[7..].split_once('?').unwrap_or((&link[7..], ""));
    // Everything as a query, which the URL library decodes; a "+" is just that here.
    let query = format!("mail:?to={to}&{fields}").replace('+', "%2B");
    let url = reqwest::Url::parse(&query)
        .map_err(|_| CoreError::invalid_argument("that isn't an email address"))?;
    let mut found = MailLink::default();
    for (name, value) in url.query_pairs() {
        match name.to_lowercase().as_str() {
            "to" => found.recipients.to.extend(people(&value)),
            "cc" => found.recipients.cc.extend(people(&value)),
            // The user sees them before anything is sent.
            "bcc" => found.recipients.bcc.extend(people(&value)),
            "subject" => found.subject = value.into_owned(),
            _ => {}
        }
    }
    Ok(found)
}

fn server(host: &str, port: u16, security: EmailSecurity) -> EmailServer {
    EmailServer {
        host: host.to_owned(),
        port,
        security,
    }
}

/// A mailbox at Microsoft, which is reached over their API: where that is, and where people sign
/// in (as the servers for reading and for sending).
pub(crate) fn microsoft_settings(address: &str) -> EmailSettings {
    EmailSettings {
        provider: EmailProvider::Microsoft,
        username: address.to_owned(),
        incoming: server(MAIL_HOST, 443, EmailSecurity::Tls),
        outgoing: server(SIGN_IN_HOST, 443, EmailSecurity::Tls),
    }
}

/// Schools whose mailboxes are at Microsoft without their domain saying so anywhere, with all
/// domains below theirs.
const AT_MICROSOFT: &[&str] = &["iiit.ac.in"];

/// The settings of providers that need a word of explanation in the app, and of a few big ones.
pub(crate) fn known(address: &str, domain: &str) -> Option<EmailSettings> {
    use EmailSecurity::Tls;
    let is_at = |school: &&str| {
        domain
            .strip_suffix(*school)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    if AT_MICROSOFT.iter().any(is_at) {
        return Some(microsoft_settings(address));
    }
    let provider = match domain {
        "gmail.com" | "googlemail.com" => EmailProvider::Google,
        "icloud.com" | "me.com" | "mac.com" => EmailProvider::Apple,
        "fastmail.com" | "fastmail.fm" => EmailProvider::Fastmail,
        "aol.com" | "ymail.com" | "rocketmail.com" => EmailProvider::Yahoo,
        "msn.com" => EmailProvider::Microsoft,
        _ => match domain.split('.').next() {
            Some("yahoo") => EmailProvider::Yahoo,
            Some("outlook" | "hotmail" | "live") => EmailProvider::Microsoft,
            _ => return None,
        },
    };
    provider_settings(provider, address).map(|mut settings| {
        if domain == "aol.com" {
            settings.incoming = server("imap.aol.com", 993, Tls);
            settings.outgoing = server("smtp.aol.com", 465, Tls);
        }
        settings
    })
}

/// The settings of `provider` for `address`, whatever its domain: many schools and companies have
/// their mail at Google.
pub(crate) fn provider_settings(provider: EmailProvider, address: &str) -> Option<EmailSettings> {
    use EmailSecurity::{StartTls, Tls};
    let (incoming, outgoing) = match provider {
        EmailProvider::Google => (
            server("imap.gmail.com", 993, Tls),
            server("smtp.gmail.com", 465, Tls),
        ),
        EmailProvider::Apple => (
            server("imap.mail.me.com", 993, Tls),
            server("smtp.mail.me.com", 587, StartTls),
        ),
        EmailProvider::Yahoo => (
            server("imap.mail.yahoo.com", 993, Tls),
            server("smtp.mail.yahoo.com", 465, Tls),
        ),
        EmailProvider::Fastmail => (
            server("imap.fastmail.com", 993, Tls),
            server("smtp.fastmail.com", 465, Tls),
        ),
        EmailProvider::Microsoft => return Some(microsoft_settings(address)),
        EmailProvider::Other => return None,
    };
    Some(EmailSettings {
        provider,
        username: address.to_owned(),
        incoming,
        outgoing,
    })
}

/// Who runs the servers, if it's someone the app has a word to say about.
fn provider_of(settings: &EmailSettings) -> EmailProvider {
    let host = settings.incoming.host.to_lowercase();
    let at = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if at("gmail.com") || at("googlemail.com") {
        EmailProvider::Google
    } else if at("mail.me.com") {
        EmailProvider::Apple
    } else if at("yahoo.com") || at("aol.com") {
        EmailProvider::Yahoo
    } else if at("fastmail.com") {
        EmailProvider::Fastmail
    } else if at("office365.com") || at("outlook.com") {
        EmailProvider::Microsoft
    } else {
        EmailProvider::Other
    }
}

/// The settings for `address`, or `None` when nothing is found and they have to be typed in.
pub(crate) async fn find(address: &str) -> Result<Option<EmailSettings>, CoreError> {
    let (address, local, domain) = valid_address(address)?;
    if let Some(settings) = known(&address, &domain) {
        return Ok(Some(settings));
    }
    let http = reqwest::Client::builder()
        .user_agent("Estuary")
        .https_only(true)
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    // Asked together, believed in this order.
    let places = [
        format!("https://autoconfig.{domain}/mail/config-v1.1.xml"),
        format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"),
        format!("https://autoconfig.thunderbird.net/v1.1/{domain}"),
    ];
    let answers = join_all(places.iter().map(|url| description(&http, url))).await;
    let described = answers
        .into_iter()
        .flatten()
        .find_map(|xml| parse_description(&xml, &address, &local, &domain));
    let found = match described {
        Some(settings) => Some(settings),
        None => guess(&address, &domain).await,
    };
    // Their servers for mail apps no longer take passwords.
    Ok(found.map(|settings| match settings.provider {
        EmailProvider::Microsoft => microsoft_settings(&address),
        _ => settings,
    }))
}

async fn description(http: &reqwest::Client, url: &str) -> Option<String> {
    let mut response = http.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return None;
        }
    }
    String::from_utf8(body).ok()
}

/// Reads a provider's description of itself (Mozilla's autoconfig format): its first encrypted
/// IMAP and SMTP servers that take a password.
fn parse_description(xml: &str, address: &str, local: &str, domain: &str) -> Option<EmailSettings> {
    let fill = |text: &str| {
        text.trim()
            .replace("%EMAILADDRESS%", address)
            .replace("%EMAILLOCALPART%", local)
            .replace("%EMAILDOMAIN%", domain)
    };
    let find = |tag: &str, kind: &str| {
        elements(xml, tag).into_iter().find_map(|(opening, inner)| {
            if !opening.contains(&format!("\"{kind}\"")) && !opening.contains(&format!("'{kind}'"))
            {
                return None;
            }
            let value = |name: &str| elements(inner, name).first().map(|(_, text)| fill(text));
            let security = match value("socketType")?.to_uppercase().as_str() {
                "SSL" | "TLS" => EmailSecurity::Tls,
                "STARTTLS" => EmailSecurity::StartTls,
                _ => return None,
            };
            let host = value("hostname")?;
            let sound = !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
            let port = value("port")?.parse().ok()?;
            let username = value("username").filter(|name| !name.is_empty());
            sound.then(|| (server(&host, port, security), username))
        })
    };
    let (incoming, username) = find("incomingServer", "imap")?;
    let (outgoing, _) = find("outgoingServer", "smtp")?;
    let mut settings = EmailSettings {
        provider: EmailProvider::Other,
        username: username.unwrap_or_else(|| address.to_owned()),
        incoming,
        outgoing,
    };
    settings.provider = provider_of(&settings);
    Some(settings)
}

/// The elements `tag` in `xml`: each one's opening tag and what's in it. Enough for a format
/// without elements of the same name inside each other.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find('>') else { break };
        let opening = &after[..end];
        let inner = &after[end + 1..];
        let whole = opening.is_empty() || opening.starts_with(char::is_whitespace);
        let Some(length) = inner.find(&close) else {
            break;
        };
        if whole {
            found.push((opening, &inner[..length]));
            rest = &inner[length + close.len()..];
        } else {
            rest = inner;
        }
    }
    found
}

/// Tries the names servers usually have. A server counts only with a certificate for its name.
async fn guess(address: &str, domain: &str) -> Option<EmailSettings> {
    use EmailSecurity::{StartTls, Tls};
    let incoming = [
        server(&format!("imap.{domain}"), 993, Tls),
        server(&format!("mail.{domain}"), 993, Tls),
        server(domain, 993, Tls),
    ];
    let outgoing = [
        server(&format!("smtp.{domain}"), 465, Tls),
        server(&format!("mail.{domain}"), 465, Tls),
        server(&format!("smtp.{domain}"), 587, StartTls),
        server(&format!("mail.{domain}"), 587, StartTls),
        server(domain, 465, Tls),
    ];
    let (incoming, outgoing) = tokio::join!(
        first_that_answers(&incoming, |s| imap::connect(s).map(|r| r.map(drop)).boxed()),
        first_that_answers(&outgoing, |s| answers(s).boxed()),
    );
    let mut settings = EmailSettings {
        provider: EmailProvider::Other,
        username: address.to_owned(),
        incoming: incoming?,
        outgoing: outgoing?,
    };
    settings.provider = provider_of(&settings);
    Some(settings)
}

async fn first_that_answers<'a>(
    servers: &'a [EmailServer],
    ask: impl Fn(&'a EmailServer) -> futures_util::future::BoxFuture<'a, Result<(), Failure>>,
) -> Option<EmailServer> {
    let asked = join_all(
        servers
            .iter()
            .map(|s| timeout(Duration::from_secs(8), ask(s))),
    )
    .await;
    servers
        .iter()
        .zip(asked)
        .find(|(_, answer)| matches!(answer, Ok(Ok(()))))
        .map(|(server, _)| server.clone())
}

/// Whether a sending server is there. Its certificate is checked when signing in.
async fn answers(server: &EmailServer) -> Result<(), Failure> {
    tokio::net::TcpStream::connect((server.host.as_str(), server.port))
        .await
        .map(drop)
        .map_err(|e| Failure::Connection(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links_to_write_to_someone() {
        let link = mail_link("mailto:asha+list@x.org,ravi%40y.org?Subject=Caf%C3%A9%20%26%20cake+tea&cc=zoe@x.org&bcc=mia@x.org&body=hi")
            .unwrap();
        let addresses: Vec<&str> = link
            .recipients
            .to
            .iter()
            .map(|p| p.address.as_str())
            .collect();
        assert_eq!(addresses, ["asha+list@x.org", "ravi@y.org"]);
        assert_eq!(link.recipients.cc[0].address, "zoe@x.org");
        assert_eq!(link.recipients.bcc[0].address, "mia@x.org");
        assert_eq!(link.subject, "Café & cake+tea");
        assert_eq!(
            mail_link(" asha@x.org ").unwrap().recipients.to[0].address,
            "asha@x.org"
        );
        assert!(mail_link("mailto:").unwrap().recipients.to.is_empty());
    }

    #[test]
    fn knows_the_big_providers() {
        let provider = |address: &str| {
            let (address, _, domain) = valid_address(address).unwrap();
            known(&address, &domain).map(|s| (s.provider, s.incoming.host))
        };
        assert_eq!(
            provider("asha@gmail.com"),
            Some((EmailProvider::Google, "imap.gmail.com".to_owned()))
        );
        assert_eq!(
            provider(" Asha@AOL.com "),
            Some((EmailProvider::Yahoo, "imap.aol.com".to_owned()))
        );
        assert_eq!(
            provider("asha@yahoo.co.in").map(|p| p.0),
            Some(EmailProvider::Yahoo)
        );
        assert_eq!(
            provider("asha@hotmail.co.uk").map(|p| p.0),
            Some(EmailProvider::Microsoft)
        );
        for address in [
            "asha@iiit.ac.in",
            "asha@students.iiit.ac.in",
            "asha@Research.IIIT.ac.in",
        ] {
            assert_eq!(
                provider(address),
                Some((EmailProvider::Microsoft, MAIL_HOST.to_owned())),
                "{address}"
            );
        }
        assert_eq!(provider("asha@notiiit.ac.in"), None);
        assert_eq!(provider("asha@iiit.ac.in.example.org"), None);
        assert_eq!(provider("asha@example.org"), None);
    }

    #[test]
    fn refuses_what_is_no_address() {
        for wrong in [
            "",
            "asha",
            "asha@",
            "@example.org",
            "asha@example",
            "a b@example.org",
        ] {
            assert!(valid_address(wrong).is_err(), "{wrong}");
        }
    }

    const DESCRIPTION: &str = r#"<?xml version="1.0"?>
      <clientConfig version="1.1"><emailProvider id="example.org">
        <domain>example.org</domain>
        <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port>
          <socketType>SSL</socketType><username>%EMAILADDRESS%</username></incomingServer>
        <incomingServer type="imap"><hostname>plain.example.org</hostname><port>143</port>
          <socketType>plain</socketType><username>%EMAILADDRESS%</username></incomingServer>
        <incomingServer type="imap"><hostname>mx.%EMAILDOMAIN%</hostname><port>993</port>
          <socketType>SSL</socketType><username>%EMAILLOCALPART%</username></incomingServer>
        <outgoingServer type="smtp"><hostname>out.example.org</hostname><port>587</port>
          <socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>
      </emailProvider></clientConfig>"#;

    #[test]
    fn reads_a_providers_description() {
        let read = |xml: &str| parse_description(xml, "asha@example.org", "asha", "example.org");
        let settings = read(DESCRIPTION).unwrap();
        assert_eq!(settings.username, "asha");
        assert_eq!(
            settings.incoming,
            server("mx.example.org", 993, EmailSecurity::Tls)
        );
        assert_eq!(
            settings.outgoing,
            server("out.example.org", 587, EmailSecurity::StartTls)
        );
        assert_eq!(settings.provider, EmailProvider::Other);
        assert_eq!(read("<html>not found</html>"), None);
        assert_eq!(
            read(&DESCRIPTION.replace("mx.%EMAILDOMAIN%", "evil/?x=")),
            None
        );
        let google = DESCRIPTION.replace("mx.%EMAILDOMAIN%", "imap.gmail.com");
        assert_eq!(read(&google).unwrap().provider, EmailProvider::Google);
    }
}
