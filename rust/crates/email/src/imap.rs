//! One connection to the server mail is read from (IMAP), with a time limit on everything: a
//! phone that changes networks leaves connections that never answer again.
//!
//! After a [`Failure::Connection`] the connection must be dropped; after a [`Failure::Refused`]
//! it goes on.

use std::{
    collections::BTreeSet,
    fmt::{self, Debug, Write as _},
    future::Future,
    sync::{Arc, OnceLock},
    time::Duration,
};

use async_imap::{
    error::Error,
    extensions::idle::IdleResponse,
    types::{Capabilities, Fetch, Mailbox, NameAttribute},
};
use estuary_base::api::email::{EmailSecurity, EmailServer};
use futures_util::StreamExt;
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};

use crate::settings::{Failure, Login, check_security};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// For an answer, or the next part of a long one.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// For one big file.
const FILE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send + Sync + Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync + Debug> Io for T {}

type Stream = Box<dyn Io>;
type Session = async_imap::Session<Stream>;
type Client = async_imap::Client<Stream>;

/// What a folder is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Role {
    Inbox,
    Sent,
    /// Where archived mail goes; Gmail's "All Mail", which also has everything else.
    Archive,
    Trash,
    /// One the user made (or a Gmail label), by the number it's stored under.
    Own(u32),
}

impl Role {
    pub(crate) fn of(name: &str) -> Option<Self> {
        Some(match name {
            "inbox" => Self::Inbox,
            "sent" => Self::Sent,
            "archive" => Self::Archive,
            "trash" => Self::Trash,
            _ => Self::Own(name.strip_prefix("own")?.parse().ok()?),
        })
    }
}

/// As it's stored. Logs have this too: a folder's own name is the user's business.
impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inbox => f.write_str("inbox"),
            Self::Sent => f.write_str("sent"),
            Self::Archive => f.write_str("archive"),
            Self::Trash => f.write_str("trash"),
            Self::Own(number) => write!(f, "own{number}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folder {
    /// As the server spells it.
    pub(crate) name: String,
    pub(crate) role: Role,
}

/// A folder the user made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnFolder {
    /// As the server spells it.
    pub(crate) name: String,
    /// The folders it's in and itself, as people read them.
    pub(crate) path: Vec<String>,
}

/// A mailbox's folders, without those that don't matter here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Folders {
    /// One for each purpose, as far as there is one.
    pub(crate) main: Vec<Folder>,
    pub(crate) own: Vec<OwnFolder>,
}

impl Folders {
    /// The server's name of the folder for `role`.
    pub(crate) fn name(&self, role: Role) -> Option<&str> {
        self.main
            .iter()
            .find(|folder| folder.role == role)
            .map(|folder| folder.name.as_str())
    }
}

/// What the server can do, of what's used here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Abilities {
    pub(crate) idle: bool,
    pub(crate) mv: bool,
    pub(crate) uidplus: bool,
    pub(crate) condstore: bool,
    /// Gmail's own extensions: its folders are labels.
    pub(crate) gmail: bool,
}

impl Abilities {
    fn of(capabilities: &Capabilities) -> Self {
        Self {
            idle: capabilities.has_str("IDLE"),
            mv: capabilities.has_str("MOVE"),
            uidplus: capabilities.has_str("UIDPLUS"),
            condstore: capabilities.has_str("CONDSTORE") || capabilities.has_str("QRESYNC"),
            gmail: capabilities.has_str("X-GM-EXT-1"),
        }
    }
}

pub(crate) struct Imap {
    session: Session,
    pub(crate) can: Abilities,
    /// The folder open now.
    selected: Option<String>,
}

/// What waiting for news ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    News,
    Nothing,
}

fn failure(error: Error) -> Failure {
    match error {
        Error::No(text) | Error::Bad(text) => Failure::Refused(answer(&text)),
        // The library's own text would quote what the server sent.
        Error::Parse(_) => Failure::Connection("the mail server's answer can't be read".to_owned()),
        // It may still be waiting for the mail.
        Error::Append => Failure::Connection("the mail server didn't take the mail".to_owned()),
        Error::Validate(_) => {
            Failure::Refused("line breaks aren't possible in the address or password".to_owned())
        }
        other => Failure::Connection(other.to_string()),
    }
}

/// What the server said, of the library's "code: …, info: Some("…")".
fn answer(text: &str) -> String {
    let said = text
        .split_once("info: Some(\"")
        .and_then(|(_, rest)| rest.rsplit_once("\")"))
        .map_or(text, |(said, _)| said);
    said.trim().to_owned()
}

/// Whether a refused sign-in is for now, not about the password (codes of RFC 5530, and what
/// servers write without one).
fn is_busy(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "unavailable",
        "inuse",
        "[limit",
        "serverbug",
        "too many",
        "try again",
        "temporar",
        "timed out",
        "timeout",
        "internal error",
        "rate limit",
        "throttl",
    ]
    .iter()
    .any(|sign| text.contains(sign))
}

/// Gives `work` a time limit; `Err` in both cases ends the connection's use or not, as the kind
/// of failure says.
async fn within<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Failure> {
    match timeout(limit, work).await {
        Ok(result) => result.map_err(failure),
        Err(_) => Err(Failure::Connection(
            "the mail server doesn't answer".to_owned(),
        )),
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, Failure> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let failed = |e: rustls::Error| Failure::Connection(format!("cannot set up TLS: {e}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(failed)?
        // The system's own certificates and rules, as everywhere in the core.
        .with_platform_verifier()
        .map_err(failed)?
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

async fn encrypt(host: &str, stream: Stream) -> Result<Stream, Failure> {
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| Failure::Connection(format!("{host} isn't a server's name")))?;
    let connector = tokio_rustls::TlsConnector::from(tls_config()?);
    let encrypted = connector
        .connect(name, stream)
        .await
        .map_err(|e| Failure::Connection(format!("no secure connection to {host}: {e}")))?;
    Ok(Box::new(encrypted))
}

async fn greeting(client: &mut Client) -> Result<(), Failure> {
    client
        .read_response()
        .await
        .map_err(|e| Failure::Connection(e.to_string()))?
        .map(drop)
        .ok_or_else(|| Failure::Connection("the mail server hung up".to_owned()))
}

async fn connect_now(server: &EmailServer) -> Result<Client, Failure> {
    check_security(server)?;
    let host = server.host.trim_matches(['[', ']']);
    let tcp = TcpStream::connect((host, server.port))
        .await
        .map_err(|e| Failure::Connection(format!("cannot reach {host}: {e}")))?;
    let _ = tcp.set_nodelay(true);
    let stream: Stream = Box::new(tcp);
    if server.security == EmailSecurity::Tls {
        let mut client = Client::new(encrypt(host, stream).await?);
        greeting(&mut client).await?;
        return Ok(client);
    }
    let mut client = Client::new(stream);
    greeting(&mut client).await?;
    if server.security == EmailSecurity::StartTls {
        client
            .run_command_and_check_ok("STARTTLS", None)
            .await
            .map_err(|_| {
                Failure::Connection(format!("{host} doesn't offer a secure connection"))
            })?;
        // Anything received before TLS (someone in between could have added it) goes with the
        // old client.
        client = Client::new(encrypt(host, client.into_inner()).await?);
    }
    Ok(client)
}

/// Connects to `server` without signing in.
pub(crate) async fn connect(server: &EmailServer) -> Result<Client, Failure> {
    timeout(CONNECT_TIMEOUT, connect_now(server))
        .await
        .map_err(|_| Failure::Connection(format!("{} doesn't answer", server.host)))?
}

impl Imap {
    pub(crate) async fn open(login: &Login) -> Result<Self, Failure> {
        let client = connect(&login.settings.incoming).await?;
        let signed_in = timeout(
            ANSWER_TIMEOUT,
            client.login(&login.settings.username, login.password.as_str()),
        )
        .await
        .map_err(|_| Failure::Connection("the mail server doesn't answer".to_owned()))?;
        let mut session = signed_in.map_err(|(error, _)| match failure(error) {
            // "NO": wrong; a server that's only busy says so too.
            Failure::Refused(text) if is_busy(&text) => Failure::Connection(text),
            Failure::Refused(text) => Failure::SignIn(text),
            other => other,
        })?;
        let capabilities = within(ANSWER_TIMEOUT, session.capabilities()).await?;
        Ok(Self {
            can: Abilities::of(&capabilities),
            session,
            selected: None,
        })
    }

    pub(crate) async fn folders(&mut self) -> Result<Folders, Failure> {
        let listed = within(ANSWER_TIMEOUT, async {
            let mut names = self.session.list(None, Some("*")).await?;
            let mut listed = Vec::new();
            while let Some(name) = names.next().await {
                let name = name?;
                let attributes = name.attributes();
                if attributes.contains(&NameAttribute::NoSelect) {
                    continue;
                }
                listed.push(Listed::new(name.name(), name.delimiter(), attributes));
            }
            Ok(listed)
        })
        .await?;
        Ok(choose_folders(&listed, self.can.gmail))
    }

    pub(crate) async fn create(&mut self, name: &str) -> Result<(), Failure> {
        within(ANSWER_TIMEOUT, self.session.create(name)).await
    }

    /// Opens a folder and says how it is now (even if it's open already).
    pub(crate) async fn select(&mut self, name: &str) -> Result<Mailbox, Failure> {
        self.selected = None;
        let mailbox = if self.can.condstore {
            within(ANSWER_TIMEOUT, self.session.select_condstore(name)).await?
        } else {
            within(ANSWER_TIMEOUT, self.session.select(name)).await?
        };
        self.selected = Some(name.to_owned());
        Ok(mailbox)
    }

    /// Opens a folder unless it's the one open now.
    pub(crate) async fn go_to(&mut self, name: &str) -> Result<(), Failure> {
        if self.selected.as_deref() != Some(name) {
            self.select(name).await?;
        }
        Ok(())
    }

    /// The UIDs of the open folder's mails that `query` finds, oldest first.
    pub(crate) async fn search(&mut self, query: &str) -> Result<Vec<u32>, Failure> {
        let mut found: Vec<u32> = within(ANSWER_TIMEOUT, self.session.uid_search(query))
            .await?
            .into_iter()
            .collect();
        found.sort_unstable();
        Ok(found)
    }

    /// `items` of the open folder's mails `uids`.
    pub(crate) async fn fetch(&mut self, uids: &str, items: &str) -> Result<Vec<Fetch>, Failure> {
        let mut answers =
            Box::pin(within(ANSWER_TIMEOUT, self.session.uid_fetch(uids, items))).await?;
        let mut fetched = Vec::new();
        loop {
            match timeout(FILE_TIMEOUT.min(ANSWER_TIMEOUT * 3), answers.next()).await {
                Ok(Some(Ok(fetch))) => fetched.push(fetch),
                Ok(Some(Err(error))) => return Err(failure(error)),
                Ok(None) => return Ok(fetched),
                Err(_) => {
                    return Err(Failure::Connection(
                        "the mail server doesn't answer".to_owned(),
                    ));
                }
            }
        }
    }

    /// One mail's `item`, which can be big.
    pub(crate) async fn fetch_file(
        &mut self,
        uid: u32,
        item: &str,
    ) -> Result<Option<Fetch>, Failure> {
        within(FILE_TIMEOUT, async {
            let mut answers = self.session.uid_fetch(uid.to_string(), item).await?;
            let mut found = None;
            while let Some(fetch) = answers.next().await {
                let fetch = fetch?;
                if fetch.uid == Some(uid) {
                    found = Some(fetch);
                }
            }
            Ok(found)
        })
        .await
    }

    /// Adds (`+`) or takes away (`-`) a flag of the open folder's mails.
    pub(crate) async fn flag(&mut self, uids: &str, change: &str) -> Result<(), Failure> {
        within(ANSWER_TIMEOUT, async {
            let mut answers = self.session.uid_store(uids, change).await?;
            while let Some(answer) = answers.next().await {
                answer?;
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn copy(&mut self, uids: &str, to: &str) -> Result<(), Failure> {
        within(ANSWER_TIMEOUT, self.session.uid_copy(uids, to)).await
    }

    /// Moves the open folder's mails to folder `to`.
    pub(crate) async fn move_to(&mut self, uids: &str, to: &str) -> Result<(), Failure> {
        if self.can.mv {
            return within(ANSWER_TIMEOUT, self.session.uid_mv(uids, to)).await;
        }
        self.copy(uids, to).await?;
        self.flag(uids, "+FLAGS.SILENT (\\Deleted)").await?;
        if !self.can.uidplus {
            // A plain EXPUNGE would also erase what other apps marked: the server's next one,
            // whoever asks for it, takes these.
            return Ok(());
        }
        within(ANSWER_TIMEOUT, async {
            let mut answers = Box::pin(self.session.uid_expunge(uids).await?);
            while let Some(answer) = answers.next().await {
                answer?;
            }
            Ok(())
        })
        .await
    }

    /// Puts a mail in a folder, marked as read.
    pub(crate) async fn append(&mut self, folder: &str, mail: &[u8]) -> Result<(), Failure> {
        within(
            FILE_TIMEOUT,
            self.session.append(folder, Some("(\\Seen)"), None, mail),
        )
        .await
    }

    /// Waits for something to happen in the open folder, `longest` at most. `waiting` is called
    /// once nothing can be missed any more.
    pub(crate) async fn wait(
        self,
        longest: Duration,
        waiting: impl FnOnce(),
    ) -> Result<(Self, Waited), Failure> {
        let Self {
            session,
            can,
            selected,
        } = self;
        let mut idle = session.idle();
        within(ANSWER_TIMEOUT, idle.init()).await?;
        waiting();
        let waited = {
            // Dropping the stop source would end the waiting.
            let (news, _stop) = idle.wait_with_timeout(longest);
            match news.await.map_err(failure)? {
                IdleResponse::NewData(_) => Waited::News,
                IdleResponse::Timeout => Waited::Nothing,
                IdleResponse::ManualInterrupt => {
                    return Err(Failure::Connection("the mail server hung up".to_owned()));
                }
            }
        };
        let session = within(ANSWER_TIMEOUT, idle.done()).await?;
        Ok((
            Self {
                session,
                can,
                selected,
            },
            waited,
        ))
    }

    pub(crate) async fn close(mut self) {
        let _ = timeout(Duration::from_secs(3), self.session.logout()).await;
    }
}

struct Listed {
    name: String,
    /// See [`OwnFolder::path`].
    path: Vec<String>,
    marked: Option<Role>,
    all: bool,
    /// Spam, drafts, or a view of mail that's elsewhere (starred, important).
    aside: bool,
}

impl Listed {
    fn new(name: &str, delimiter: Option<&str>, attributes: &[NameAttribute<'_>]) -> Self {
        let mut path: Vec<String> = match delimiter.filter(|d| !d.is_empty()) {
            Some(delimiter) => name.split(delimiter).map(readable).collect(),
            None => vec![readable(name)],
        };
        // Some servers want every folder inside the inbox.
        if path.len() > 1 && path[0].eq_ignore_ascii_case("INBOX") {
            path.remove(0);
        }
        Self {
            name: name.to_owned(),
            path,
            marked: marked_role(attributes),
            all: attributes.contains(&NameAttribute::All),
            aside: attributes.iter().any(|attribute| match attribute {
                NameAttribute::Junk | NameAttribute::Drafts | NameAttribute::Flagged => true,
                NameAttribute::Extension(mark) => mark.eq_ignore_ascii_case("\\Important"),
                _ => false,
            }),
        }
    }

    /// Whether its own name, without the folders it's in, is one of `names`.
    fn is_called(&self, names: &[&str]) -> bool {
        self.path.last().is_some_and(|last| is_one_of(last, names))
    }
}

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names.contains(&name.to_lowercase().as_str())
}

/// A folder's name as people read it: IMAP writes "é" as "&AOk-" and "&" as "&-" (RFC 3501,
/// 5.1.3).
fn readable(name: &str) -> String {
    let mut text = String::with_capacity(name.len());
    let mut rest = name;
    while let Some((before, coded)) = rest.split_once('&') {
        text.push_str(before);
        rest = coded;
        let decoded = coded.split_once('-').and_then(|(coded, after)| {
            let decoded = if coded.is_empty() {
                "&".to_owned()
            } else {
                utf7(coded)?
            };
            Some((decoded, after))
        });
        match decoded {
            Some((decoded, after)) => {
                text.push_str(&decoded);
                rest = after;
            }
            None => text.push('&'),
        }
    }
    text.push_str(rest);
    text
}

/// Text written as UTF-16 in IMAP's kind of Base64.
fn utf7(coded: &str) -> Option<String> {
    let (mut bits, mut count) = (0_u32, 0_u32);
    let mut units = Vec::new();
    for byte in coded.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b',' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 16 {
            count -= 16;
            units.push(u16::try_from(bits >> count).ok()?);
            bits &= (1 << count) - 1;
        }
    }
    String::from_utf16(&units)
        .ok()
        .filter(|text| !text.is_empty())
}

fn marked_role(attributes: &[NameAttribute<'_>]) -> Option<Role> {
    attributes.iter().find_map(|attribute| match attribute {
        NameAttribute::Sent => Some(Role::Sent),
        NameAttribute::Archive => Some(Role::Archive),
        NameAttribute::Trash => Some(Role::Trash),
        _ => None,
    })
}

/// Names servers and mail apps give these folders, for servers that don't mark them.
const SENT_NAMES: &[&str] = &[
    "sent",
    "sent items",
    "sent messages",
    "sent mail",
    "sent-mail",
    "gesendet",
    "gesendete elemente",
    "gesendete objekte",
    "envoyés",
    "éléments envoyés",
    "enviados",
    "elementos enviados",
    "itens enviados",
    "posta inviata",
    "inviata",
    "verzonden",
    "verzonden items",
    "skickat",
    "sendt",
    "wysłane",
    "отправленные",
    "已发送",
    "送信済み",
];
const ARCHIVE_NAMES: &[&str] = &[
    "archive",
    "archives",
    "archived",
    "archiv",
    "archivo",
    "arquivo",
    "archivio",
    "archief",
    "arkiv",
    "archiwum",
    "архив",
    "归档",
    "アーカイブ",
];
const TRASH_NAMES: &[&str] = &[
    "trash",
    "deleted items",
    "deleted messages",
    "deleted",
    "bin",
    "papierkorb",
    "gelöschte elemente",
    "gelöschte objekte",
    "corbeille",
    "papelera",
    "lixeira",
    "cestino",
    "prullenbak",
    "papperskorgen",
    "papirkurv",
    "kosz",
    "корзина",
    "已删除",
    "ゴミ箱",
];

const JUNK_NAMES: &[&str] = &[
    "spam",
    "junk",
    "junk e-mail",
    "junk email",
    "junk mail",
    "bulk mail",
    "spamverdacht",
    "courrier indésirable",
    "correo no deseado",
    "lixo eletrônico",
    "posta indesiderata",
    "ongewenste e-mail",
    "skräppost",
    "спам",
    "垃圾邮件",
    "迷惑メール",
];
const DRAFT_NAMES: &[&str] = &[
    "drafts",
    "draft",
    "entwürfe",
    "brouillons",
    "borradores",
    "rascunhos",
    "bozze",
    "concepten",
    "utkast",
    "kladder",
    "szkice",
    "черновики",
    "草稿",
    "下書き",
];
/// Where mail apps and calendars keep things of their own.
const APP_NAMES: &[&str] = &[
    "outbox",
    "unsent messages",
    "templates",
    "notes",
    "calendar",
    "contacts",
    "suggested contacts",
    "tasks",
    "journal",
    "sync issues",
    "conversation history",
    "rss feeds",
    "rss subscriptions",
    "[gmail]",
    "[google mail]",
];
/// The most folders of the user's own that are read.
const MAX_OWN: usize = 100;

fn choose_folders(listed: &[Listed], gmail: bool) -> Folders {
    let main = main_folders(listed, gmail);
    let own = own_folders(listed, &main);
    Folders { main, own }
}

/// The folders the user made.
fn own_folders(listed: &[Listed], main: &[Folder]) -> Vec<OwnFolder> {
    // Neither these nor what's in them.
    let closed: Vec<&Listed> = listed
        .iter()
        .filter(|folder| {
            folder.aside
                || folder.marked == Some(Role::Trash)
                || main
                    .iter()
                    .any(|main| main.role == Role::Trash && main.name == folder.name)
        })
        .collect();
    let is_closed = |path: &[String]| {
        let by_name = path.first().is_some_and(|top| {
            [SENT_NAMES, TRASH_NAMES, JUNK_NAMES, DRAFT_NAMES, APP_NAMES]
                .iter()
                .any(|names| is_one_of(top, names))
        });
        by_name || closed.iter().any(|closed| path.starts_with(&closed.path))
    };
    listed
        .iter()
        .filter(|folder| {
            !folder.all
                && folder.marked.is_none()
                && !folder.name.eq_ignore_ascii_case("INBOX")
                && !main.iter().any(|main| main.name == folder.name)
                && !is_closed(&folder.path)
        })
        .take(MAX_OWN)
        .map(|folder| OwnFolder {
            name: folder.name.clone(),
            path: folder.path.clone(),
        })
        .collect()
}

fn main_folders(listed: &[Listed], gmail: bool) -> Vec<Folder> {
    let named = |names: &[&str]| {
        names.iter().find_map(|name| {
            listed.iter().find(|folder| {
                folder.marked.is_none() && folder.is_called(std::slice::from_ref(name))
            })
        })
    };
    let mut folders = Vec::new();
    for (role, names) in [
        (Role::Inbox, [].as_slice()),
        (Role::Sent, SENT_NAMES),
        (Role::Archive, ARCHIVE_NAMES),
        (Role::Trash, TRASH_NAMES),
    ] {
        let found = match role {
            Role::Inbox => listed.iter().find(|f| f.name.eq_ignore_ascii_case("INBOX")),
            // Everything that isn't in the bin or spam: archiving on Gmail is leaving the inbox.
            Role::Archive if gmail => listed.iter().find(|f| f.all),
            _ => listed
                .iter()
                .find(|f| f.marked == Some(role))
                .or_else(|| named(names)),
        };
        if let Some(found) = found {
            folders.push(Folder {
                name: found.name.clone(),
                role,
            });
        }
    }
    folders
}

/// UIDs as IMAP writes a set of them: "1:3,7".
pub(crate) fn uid_set(uids: impl IntoIterator<Item = u32>) -> String {
    let uids: BTreeSet<u32> = uids.into_iter().collect();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for uid in uids {
        match ranges.last_mut() {
            Some((_, end)) if end.checked_add(1) == Some(uid) => *end = uid,
            _ => ranges.push((uid, uid)),
        }
    }
    let mut set = String::new();
    for (start, end) in ranges {
        if !set.is_empty() {
            set.push(',');
        }
        let _ = if start == end {
            write!(set, "{start}")
        } else {
            write!(set, "{start}:{end}")
        };
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(name: &str, marks: &[NameAttribute<'_>]) -> Listed {
        let delimiter = if name.contains('/') { "/" } else { "." };
        Listed::new(name, Some(delimiter), marks)
    }

    fn chosen(listed: &[Listed], gmail: bool) -> Vec<(String, Role)> {
        main_folders(listed, gmail)
            .into_iter()
            .map(|f| (f.name, f.role))
            .collect()
    }

    /// The paths of the user's own folders.
    fn own(listed: &[Listed], gmail: bool) -> Vec<String> {
        choose_folders(listed, gmail)
            .own
            .into_iter()
            .map(|folder| folder.path.join(" > "))
            .collect()
    }

    #[test]
    fn writes_sets_of_uids() {
        assert_eq!(uid_set([3, 1, 2, 7, 9, 10]), "1:3,7,9:10");
        assert_eq!(uid_set([5]), "5");
        assert_eq!(uid_set([]), "");
    }

    #[test]
    fn finds_folders_by_mark_then_by_name() {
        let folders = [
            listed("INBOX", &[]),
            listed("INBOX.Sent", &[]),
            listed("INBOX.Verschickt", &[NameAttribute::Sent]),
            listed("INBOX.Archiv", &[]),
            listed("INBOX.Gel&APY-schte Objekte", &[]),
        ];
        assert_eq!(
            chosen(&folders, false),
            [
                ("INBOX".to_owned(), Role::Inbox),
                ("INBOX.Verschickt".to_owned(), Role::Sent),
                ("INBOX.Archiv".to_owned(), Role::Archive),
                ("INBOX.Gel&APY-schte Objekte".to_owned(), Role::Trash),
            ]
        );
    }

    #[test]
    fn gmail_archives_to_all_mail() {
        let folders = [
            listed("INBOX", &[]),
            listed("[Gmail]/All Mail", &[NameAttribute::All]),
            listed("Archive", &[]),
            listed("[Gmail]/Sent Mail", &[NameAttribute::Sent]),
        ];
        assert!(chosen(&folders, true).contains(&("[Gmail]/All Mail".to_owned(), Role::Archive)));
        // Elsewhere "all mail" is a view that nothing can be moved to.
        assert!(chosen(&folders, false).contains(&("Archive".to_owned(), Role::Archive)));
    }

    #[test]
    fn folder_names_are_readable() {
        for (written, meant) in [
            ("Work", "Work"),
            ("Caf&AOk-", "Café"),
            ("R&-D", "R&D"),
            ("~peter/mail/&U,BTFw-/&ZeVnLIqe-", "~peter/mail/台北/日本語"),
            ("&2DzfSw- done", "🍋 done"),
            // Not written as it should be: shown as it is.
            ("Q&A", "Q&A"),
            ("Q&A-Z", "Q&A-Z"),
            ("été", "été"),
        ] {
            assert_eq!(readable(written), meant);
        }
    }

    #[test]
    fn finds_the_folders_the_user_made() {
        let folders = [
            listed("INBOX", &[]),
            listed("INBOX.Work", &[]),
            listed("INBOX.Work.Caf&AOk-", &[]),
            listed("INBOX.Sent", &[NameAttribute::Sent]),
            listed("INBOX.Sent Items", &[]),
            listed("INBOX.Archive", &[]),
            listed("INBOX.Archive.2025", &[]),
            listed("INBOX.Drafts", &[]),
            listed("INBOX.Weg damit", &[NameAttribute::Junk]),
            listed("INBOX.Weg damit.Alt", &[]),
            listed("INBOX.Trash", &[NameAttribute::Trash]),
            listed("INBOX.Trash.Old plans", &[]),
            listed("INBOX.Notes", &[]),
            listed("INBOX.Work.Notes", &[]),
        ];
        assert_eq!(
            own(&folders, false),
            ["Work", "Work > Café", "Archive > 2025", "Work > Notes"]
        );

        let labels = [
            listed("INBOX", &[]),
            listed("Trips/Goa", &[]),
            listed("[Gmail]/All Mail", &[NameAttribute::All]),
            listed(
                "[Gmail]/Important",
                &[NameAttribute::Extension("\\Important".into())],
            ),
            listed("[Gmail]/Starred", &[NameAttribute::Flagged]),
            listed("[Gmail]/Something new", &[]),
            listed("[Gmail]/Trash", &[NameAttribute::Trash]),
        ];
        assert_eq!(own(&labels, true), ["Trips > Goa"]);
    }

    #[test]
    fn a_busy_server_isnt_a_wrong_password() {
        assert!(is_busy(
            "[ALERT] Too many simultaneous connections. (Failure)"
        ));
        assert!(is_busy("[UNAVAILABLE] Temporary authentication failure"));
        assert!(!is_busy(
            "[AUTHENTICATIONFAILED] Invalid credentials (Failure)"
        ));
        assert!(!is_busy("[ALERT] Application-specific password required"));
    }

    #[test]
    fn repeats_only_what_the_server_said() {
        let text = "code: Some(Alert), info: Some(\"Application-specific password required\")";
        assert_eq!(answer(text), "Application-specific password required");
        assert_eq!(answer("something else"), "something else");
    }
}
