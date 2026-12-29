//! Microsoft's mail API (Graph), for Outlook.com, Hotmail and Microsoft 365: many of those
//! mailboxes no longer let mail apps in by IMAP and SMTP.
//!
//! Mails come as they were sent (MIME), so they are read by the same code as everyone else's. Only
//! big ones are read in part: their beginning, which has the text, and a list of their files.

use std::time::Duration;

use estuary_base::{
    api::email::EmailPerson,
    error::{CoreError, error_chain},
};
use reqwest::{
    Client, Method, Response, StatusCode, Url,
    header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RETRY_AFTER},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};
use tracing::debug;

use crate::{
    imap::{Folder, Folders, OwnFolder, Role},
    microsoft::{Session, address},
    outgoing::{self, File},
    parse::{self, Coding, Leaf, Mail},
    settings::{Failure, Login, Password},
    smtp::NotSent,
    store::Flags,
    sync::parsed,
};

/// What Microsoft allows for one mailbox at the same time.
const AT_ONCE: usize = 4;
/// How often something is asked again when Microsoft is busy.
const TRIES: u32 = 4;
/// The longest time to wait for that in one go.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// Mails in one answer.
const PAGE: usize = 50;
/// Mails up to this size are read whole.
const WHOLE: usize = 200 * 1024;
/// The biggest answer read to its end, apart from files.
const MOST: usize = 8 * 1024 * 1024;
/// The biggest file.
const BIGGEST_FILE: usize = 150 * 1024 * 1024;
/// The biggest mail that's sent in one go: a request may have 4 MB, and encoding adds a third.
const ONE_GO: usize = 2_900_000;
/// The biggest file that's attached in one go, by the same rule.
const FILE_ONE_GO: usize = 2_900_000;
/// Bigger ones go in pieces like this: under 4 MB, and a multiple of 320 KiB.
const PIECE: usize = 12 * 320 * 1024;
/// The most folders of the user's own that are read, as with other servers.
const MAX_OWN: usize = 100;
/// What is asked of each mail in a list.
const FIELDS: &str = "internetMessageId,isRead,flag,receivedDateTime,isDraft,parentFolderId";

/// Places of files that Microsoft names by an id, rather than by their place in the mail.
const FILE_ID: &str = "ms:";

/// How something went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// It isn't there (any more).
    Gone,
    /// It wasn't even considered: Microsoft wasn't reached, or has too much to do.
    NotNow(String),
    /// Microsoft no longer knows where reading a folder was: it has to begin again.
    StartOver,
    Other(Failure),
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        Self::Other(failure)
    }
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Gone => Self::Refused("the mail server no longer has this".to_owned()),
            Trouble::NotNow(reason) => Self::Connection(reason),
            Trouble::StartOver => Self::Refused("the folder has to be read again".to_owned()),
            Trouble::Other(failure) => failure,
        }
    }
}

impl From<Trouble> for CoreError {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Gone => Self::not_found("the mail server no longer has this"),
            other => Failure::from(other).into(),
        }
    }
}

/// A mail as lists have it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    pub(crate) id: String,
    /// It left the folder.
    #[serde(rename = "@removed")]
    removed: Option<Value>,
    internet_message_id: Option<String>,
    pub(crate) is_read: Option<bool>,
    flag: Option<Flag>,
    received_date_time: Option<String>,
    is_draft: Option<bool>,
    pub(crate) parent_folder_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Flag {
    flag_status: Option<String>,
}

impl Item {
    pub(crate) fn is_removed(&self) -> bool {
        self.removed.is_some()
    }

    pub(crate) fn is_draft(&self) -> bool {
        self.is_draft == Some(true)
    }

    pub(crate) fn is_flagged(&self) -> Option<bool> {
        let status = self.flag.as_ref()?.flag_status.as_deref()?;
        Some(status == "flagged")
    }

    pub(crate) fn flags(&self) -> Flags {
        Flags {
            seen: self.is_read.unwrap_or(false),
            flagged: self.is_flagged().unwrap_or(false),
        }
    }

    /// Its Message-ID, as [`parse::read_header`] gives it.
    pub(crate) fn message_id(&self) -> Option<&str> {
        let id = self.internet_message_id.as_deref()?.trim();
        let id = id.trim_matches(['<', '>']);
        (!id.is_empty() && id.len() < 1000).then_some(id)
    }

    pub(crate) fn received_ms(&self) -> Option<i64> {
        let time = chrono::DateTime::parse_from_rfc3339(self.received_date_time.as_deref()?);
        Some(time.ok()?.timestamp_millis())
    }
}

/// Part of a list.
#[derive(Debug, Deserialize)]
pub(crate) struct Page {
    #[serde(rename = "value")]
    pub(crate) items: Vec<Item>,
    /// Where the rest is.
    #[serde(rename = "@odata.nextLink")]
    pub(crate) next: Option<String>,
    /// Where to ask later for what has changed since.
    #[serde(rename = "@odata.deltaLink")]
    pub(crate) later: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedFolder {
    id: String,
    display_name: Option<String>,
    child_folder_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct FolderPage {
    value: Vec<ListedFolder>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedFile {
    #[serde(rename = "@odata.type")]
    kind: Option<String>,
    id: String,
    name: Option<String>,
    content_type: Option<String>,
    size: Option<u64>,
    is_inline: Option<bool>,
    content_id: Option<String>,
}

/// The folders that have a purpose: those read here, then those left out with all that's in them.
#[derive(Debug, Clone)]
struct KnownFolders {
    main: Vec<Folder>,
    aside: Vec<String>,
}

const MAIN: &[(Role, &str)] = &[
    (Role::Inbox, "inbox"),
    (Role::Sent, "sentitems"),
    (Role::Archive, "archive"),
    (Role::Trash, "deleteditems"),
];
const ASIDE: &[&str] = &[
    "drafts",
    "junkemail",
    "outbox",
    "conversationhistory",
    "syncissues",
];

/// The folder for archived mail, where there's none yet.
const ARCHIVE: &str = "Archive";

/// An answer, holding its place among those that may be asked at once.
struct Answer<'a> {
    response: Response,
    _permit: SemaphorePermit<'a>,
}

fn lost(error: reqwest::Error) -> Failure {
    // Without the address, which names a mail or folder.
    Failure::Connection(error_chain(&error.without_url()))
}

impl Answer<'_> {
    /// The answer up to `most` bytes, and whether that's all of it.
    async fn bytes(mut self, most: usize) -> Result<(Vec<u8>, bool), Failure> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.response.chunk().await.map_err(lost)? {
            let room = most - bytes.len();
            if chunk.len() > room {
                bytes.extend_from_slice(&chunk[..room]);
                return Ok((bytes, false));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, true))
    }

    async fn json<T: serde::de::DeserializeOwned>(self) -> Result<T, Failure> {
        let (bytes, _) = self.bytes(MOST).await?;
        serde_json::from_slice(&bytes).map_err(|e| {
            Failure::Connection(format!("the mail server's answer makes no sense: {e}"))
        })
    }
}

/// The way to one mailbox.
pub(crate) struct Graph {
    http: Client,
    base: Url,
    pub(crate) session: Session,
    limit: Semaphore,
    known: Mutex<Option<KnownFolders>>,
}

impl Graph {
    pub(crate) fn new(http: Client, login: &Login, session: Session) -> Result<Self, Failure> {
        Ok(Self {
            http,
            base: address(&login.settings.incoming, "v1.0/me/")?,
            session,
            limit: Semaphore::new(AT_ONCE),
            known: Mutex::default(),
        })
    }

    /// The address of something in the mailbox, of its parts' names.
    fn at(&self, path: &[&str]) -> Url {
        let mut url = self.base.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty().extend(path);
        }
        url
    }

    /// An address the server gave. The token isn't sent anywhere else.
    fn given(&self, url: &str) -> Result<Url, Failure> {
        Url::parse(url)
            .ok()
            .filter(|url| url.origin() == self.base.origin())
            .ok_or_else(|| {
                Failure::Connection("the mail server's answer makes no sense".to_owned())
            })
    }

    async fn get(&self, url: Url) -> Result<Answer<'_>, Trouble> {
        self.ask(Method::GET, url, None).await
    }

    async fn tell(&self, method: Method, url: Url, what: &Value) -> Result<Answer<'_>, Trouble> {
        let body = ("application/json", what.to_string());
        self.ask(method, url, Some(body)).await
    }

    /// Asks, and again when Microsoft is too busy or the token has run out.
    async fn ask(
        &self,
        method: Method,
        url: Url,
        body: Option<(&'static str, String)>,
    ) -> Result<Answer<'_>, Trouble> {
        let mut refused: Option<Password> = None;
        for attempt in 1.. {
            let token = match self.session.token(refused.as_ref()).await {
                Err(Failure::Connection(reason)) => return Err(Trouble::NotNow(reason)),
                token => token?,
            };
            let permit = self
                .limit
                .acquire()
                .await
                .map_err(|_| Failure::Connection("the mailbox was closed".to_owned()))?;
            let mut request = self
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(token.as_str())
                // Ids that stay the same when a mail is moved.
                .header("Prefer", "IdType=\"ImmutableId\"")
                .header("Prefer", format!("odata.maxpagesize={PAGE}"));
            if let Some((kind, body)) = &body {
                request = request.header(CONTENT_TYPE, *kind).body(body.clone());
            } else if method == Method::POST {
                request = request.header(CONTENT_LENGTH, 0);
            }
            let response = match request.send().await {
                Err(error) if error.is_connect() => {
                    return Err(Trouble::NotNow(error_chain(&error.without_url())));
                }
                response => response.map_err(lost)?,
            };
            let status = response.status();
            if status.is_success() {
                return Ok(Answer {
                    response,
                    _permit: permit,
                });
            }
            if status == StatusCode::UNAUTHORIZED && refused.is_none() {
                refused = Some(token);
                continue;
            }
            let pause = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|after| after.to_str().ok()?.trim().parse().ok())
                .map_or(Duration::from_secs(1 << attempt), Duration::from_secs);
            let answer = Answer {
                response,
                _permit: permit,
            };
            let (text, _) = answer.bytes(64 * 1024).await?;
            // After any other trouble on their side, something may have been done already: sending
            // it again could send a mail twice.
            let busy = status == StatusCode::TOO_MANY_REQUESTS
                || (method == Method::GET && status == StatusCode::SERVICE_UNAVAILABLE);
            if busy && attempt < TRIES && pause <= LONGEST_PAUSE {
                debug!("Microsoft asks for a pause of {pause:?}");
                tokio::time::sleep(pause).await;
                continue;
            }
            return Err(trouble(status, &text));
        }
        Err(Trouble::Gone)
    }

    // --- Folders -------------------------------------------------------------------------------

    async fn known_folders(&self) -> Result<KnownFolders, Failure> {
        use futures_util::{StreamExt, TryStreamExt, stream};
        let mut known = self.known.lock().await;
        if let Some(known) = &*known {
            return Ok(known.clone());
        }
        let names: Vec<&str> = MAIN
            .iter()
            .map(|(_, name)| *name)
            .chain(ASIDE.iter().copied())
            .collect();
        let asking: Vec<_> = names
            .into_iter()
            .map(|name| async move {
                let mut url = self.at(&["mailFolders", name]);
                url.query_pairs_mut().append_pair("$select", "id");
                match self.get(url).await {
                    Ok(answer) => Ok(Some(answer.json::<ListedFolder>().await?.id)),
                    // Not every mailbox has them all.
                    Err(Trouble::Gone) => Ok(None),
                    Err(other) => Err(Failure::from(other)),
                }
            })
            .collect();
        let ids: Vec<Option<String>> = stream::iter(asking).buffered(AT_ONCE).try_collect().await?;
        let mut ids = ids.into_iter();
        let main = MAIN
            .iter()
            .filter_map(|(role, _)| {
                let name = ids.next()??;
                Some(Folder { name, role: *role })
            })
            .collect();
        let found = KnownFolders {
            main,
            aside: ids.flatten().collect(),
        };
        // One that's missing may be made any time.
        if found.main.len() == MAIN.len() {
            *known = Some(found.clone());
        }
        Ok(found)
    }

    /// The mailbox's folders, each named by its id.
    pub(crate) async fn folders(&self) -> Result<Folders, Failure> {
        let mut known = self.known_folders().await?;
        let has_archive = known.main.iter().any(|main| main.role == Role::Archive);
        let mut own = Vec::new();
        // The folders in a folder, and where that is.
        let mut left: Vec<(Url, Vec<String>)> = vec![(self.at(&["mailFolders"]), Vec::new())];
        while let Some((mut url, path)) = left.pop() {
            url.query_pairs_mut()
                .append_pair("$select", "id,displayName,childFolderCount")
                .append_pair("$top", "100");
            let mut next = Some(url);
            while let Some(url) = next.take() {
                let page: FolderPage = match self.get(url).await {
                    Ok(answer) => answer.json().await?,
                    Err(Trouble::Gone) => break,
                    Err(other) => return Err(other.into()),
                };
                next = page.next.map(|url| self.given(&url)).transpose()?;
                for folder in page.value {
                    let name = folder.display_name.unwrap_or_default();
                    if !has_archive && path.is_empty() && name == ARCHIVE {
                        // The one made here.
                        known.main.push(Folder {
                            name: folder.id.clone(),
                            role: Role::Archive,
                        });
                    }
                    let role = known
                        .main
                        .iter()
                        .find(|main| main.name == folder.id)
                        .map(|main| main.role);
                    if known.aside.contains(&folder.id) || role == Some(Role::Trash) {
                        continue;
                    }
                    let mut path = path.clone();
                    // As with other servers: what's in the inbox stands on its own.
                    if role != Some(Role::Inbox) {
                        path.push(name);
                    }
                    if folder.child_folder_count.unwrap_or(0) > 0 {
                        left.push((
                            self.at(&["mailFolders", &folder.id, "childFolders"]),
                            path.clone(),
                        ));
                    }
                    if role.is_none() && own.len() < MAX_OWN {
                        own.push(OwnFolder {
                            name: folder.id,
                            path,
                        });
                    }
                }
                if own.len() >= MAX_OWN {
                    left.clear();
                    break;
                }
            }
        }
        Ok(Folders {
            main: known.main,
            own,
        })
    }

    /// For a mailbox without a folder for archived mail.
    pub(crate) async fn create_archive(&self) -> Result<(), Trouble> {
        self.tell(
            Method::POST,
            self.at(&["mailFolders"]),
            &json!({ "displayName": ARCHIVE }),
        )
        .await
        .map(drop)
    }

    // --- Reading -------------------------------------------------------------------------------

    /// Where reading folder `id` begins: all its mails since `since_ms` (0: ever), the newest
    /// first, and after that what has changed.
    pub(crate) fn first_page(&self, id: &str, since_ms: i64) -> String {
        let mut url = self.at(&["mailFolders", id, "messages", "delta"]);
        url.query_pairs_mut().append_pair("$select", FIELDS);
        if since_ms > 0 {
            url.query_pairs_mut()
                .append_pair(
                    "$filter",
                    &format!("receivedDateTime ge {}", time(since_ms)),
                )
                .append_pair("$orderby", "receivedDateTime desc");
        }
        url.into()
    }

    /// The mails in folder `id` from `since_ms` on and, with `before_ms`, up to then; the newest
    /// first.
    pub(crate) fn between(&self, id: &str, since_ms: i64, before_ms: Option<i64>) -> String {
        let mut filter = format!("receivedDateTime ge {}", time(since_ms));
        if let Some(before) = before_ms {
            filter.push_str(&format!(" and receivedDateTime le {}", time(before)));
        }
        let mut url = self.at(&["mailFolders", id, "messages"]);
        url.query_pairs_mut()
            .append_pair("$select", FIELDS)
            .append_pair("$filter", &filter)
            .append_pair("$orderby", "receivedDateTime desc")
            .append_pair("$top", &PAGE.to_string());
        url.into()
    }

    pub(crate) async fn page(&self, url: &str) -> Result<Page, Trouble> {
        Ok(self.get(self.given(url)?).await?.json().await?)
    }

    /// The mails with this Message-ID, wherever they are.
    pub(crate) async fn find(&self, message_id: &str) -> Result<Vec<Item>, Trouble> {
        let mut url = self.at(&["messages"]);
        let id = message_id.replace('\'', "''");
        url.query_pairs_mut()
            .append_pair("$select", FIELDS)
            .append_pair("$filter", &format!("internetMessageId eq '<{id}>'"));
        Ok(self.get(url).await?.json::<Page>().await?.items)
    }

    /// A mail as it was sent, up to `most` bytes, and whether that's all of it.
    pub(crate) async fn mime(&self, id: &str, most: usize) -> Result<(Vec<u8>, bool), Trouble> {
        let answer = self.get(self.at(&["messages", id, "$value"])).await?;
        Ok(answer.bytes(most).await?)
    }

    /// What a mail says and has.
    pub(crate) async fn mail(&self, id: &str) -> Result<Option<Mail>, Trouble> {
        let (raw, is_whole) = self.mime(id, WHOLE).await?;
        let files = if is_whole {
            None
        } else {
            Some(self.files(id).await?)
        };
        Ok(parsed(move || parse::read(&raw, files.as_deref())).await?)
    }

    /// The files of a mail.
    pub(crate) async fn files(&self, id: &str) -> Result<Vec<Leaf>, Trouble> {
        #[derive(Deserialize)]
        struct List {
            value: Vec<ListedFile>,
        }
        const PLAIN: &str = "id,name,contentType,size,isInline";
        let list = |fields: String| {
            let mut url = self.at(&["messages", id, "attachments"]);
            url.query_pairs_mut().append_pair("$select", &fields);
            async move { Ok::<_, Trouble>(self.get(url).await?.json::<List>().await?.value) }
        };
        // Which pictures the text shows is only said of files, not of mails in the mail.
        let named = format!("{PLAIN},microsoft.graph.fileAttachment/contentId");
        let listed = match list(named).await {
            Err(Trouble::Other(Failure::Refused(_))) => list(PLAIN.to_owned()).await?,
            other => other?,
        };
        Ok(listed.into_iter().filter_map(ListedFile::leaf).collect())
    }

    /// What [`Self::files`] listed as `section`, if it did.
    pub(crate) fn file_id(section: &str) -> Option<&str> {
        section.strip_prefix(FILE_ID)
    }

    pub(crate) async fn file(&self, mail: &str, file: &str) -> Result<Vec<u8>, Trouble> {
        let url = self.at(&["messages", mail, "attachments", file, "$value"]);
        let (data, _) = self.get(url).await?.bytes(BIGGEST_FILE).await?;
        Ok(data)
    }

    // --- Changing ------------------------------------------------------------------------------

    pub(crate) async fn set_read(&self, id: &str, on: bool) -> Result<(), Trouble> {
        self.update(id, &json!({ "isRead": on })).await
    }

    pub(crate) async fn set_flagged(&self, id: &str, on: bool) -> Result<(), Trouble> {
        let status = if on { "flagged" } else { "notFlagged" };
        self.update(id, &json!({ "flag": { "flagStatus": status } }))
            .await
    }

    async fn update(&self, id: &str, what: &Value) -> Result<(), Trouble> {
        self.tell(Method::PATCH, self.at(&["messages", id]), what)
            .await
            .map(drop)
    }

    /// Moves a mail to the folder with the id `to`. Returns the mail's id there.
    pub(crate) async fn move_to(&self, id: &str, to: &str) -> Result<String, Trouble> {
        #[derive(Deserialize)]
        struct Moved {
            id: String,
        }
        let url = self.at(&["messages", id, "move"]);
        let answer = self
            .tell(Method::POST, url, &json!({ "destinationId": to }))
            .await?;
        Ok(answer.json::<Moved>().await?.id)
    }

    // --- Sending -------------------------------------------------------------------------------

    /// Sends a mail, which Microsoft then puts in Sent. `bcc`: who gets it without the others
    /// knowing, which the mail itself doesn't say.
    pub(crate) async fn send(
        &self,
        raw: Vec<u8>,
        message_id: &str,
        bcc: &[EmailPerson],
    ) -> Result<(), NotSent> {
        if raw.len() <= ONE_GO && bcc.is_empty() {
            let body = ("text/plain", parse::base64(&raw));
            return self.hand_over(self.at(&["sendMail"]), Some(body)).await;
        }
        // Anything else is prepared among the drafts first.
        let draft = self.draft(raw, message_id, bcc).await.map_err(not_sent)?;
        let sent = self
            .hand_over(self.at(&["messages", &draft, "send"]), None)
            .await;
        if matches!(sent, Err(NotSent::Rejected(_) | NotSent::Later(_))) {
            self.delete(&draft).await;
        }
        sent
    }

    /// The step that sends.
    async fn hand_over(
        &self,
        url: Url,
        body: Option<(&'static str, String)>,
    ) -> Result<(), NotSent> {
        match self.ask(Method::POST, url, body).await {
            Ok(_) => Ok(()),
            // It took the mail, and then something went wrong.
            Err(Trouble::Other(Failure::Connection(_))) => Err(NotSent::Unknown),
            Err(trouble) => Err(not_sent(trouble)),
        }
    }

    /// Deletes a draft made here.
    pub(crate) async fn delete(&self, id: &str) {
        if let Err(trouble) = self
            .ask(Method::DELETE, self.at(&["messages", id]), None)
            .await
        {
            debug!("a draft stays behind: {trouble:?}");
        }
    }

    /// Puts a mail among the drafts with its files, whatever their size. Returns its id.
    async fn draft(
        &self,
        raw: Vec<u8>,
        message_id: &str,
        bcc: &[EmailPerson],
    ) -> Result<String, Trouble> {
        let (text, files) = if raw.len() <= ONE_GO {
            (raw, Vec::new())
        } else {
            parsed(move || outgoing::without_files(&raw))
                .await?
                .ok_or_else(|| Failure::Refused("the mail can't be read".to_owned()))?
        };
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Draft {
            id: String,
            internet_message_id: Option<String>,
        }
        let body = ("text/plain", parse::base64(&text));
        let answer = self
            .ask(Method::POST, self.at(&["messages"]), Some(body))
            .await?;
        let draft: Draft = answer.json().await?;
        let ready = self.complete_draft(
            &draft.id,
            draft.internet_message_id.as_deref(),
            message_id,
            bcc,
            files,
        );
        if let Err(trouble) = ready.await {
            self.delete(&draft.id).await;
            return Err(trouble);
        }
        Ok(draft.id)
    }

    async fn complete_draft(
        &self,
        id: &str,
        has_id: Option<&str>,
        message_id: &str,
        bcc: &[EmailPerson],
        files: Vec<File>,
    ) -> Result<(), Trouble> {
        // Answers name the mail by this.
        let message_id = format!("<{message_id}>");
        if has_id != Some(message_id.as_str()) {
            let what = json!({ "internetMessageId": message_id });
            match self.update(id, &what).await {
                // Better sent under another name than not at all.
                Err(Trouble::Other(Failure::Refused(reason))) => {
                    debug!("a mail can't keep its id: {reason}");
                }
                result => result?,
            }
        }
        if !bcc.is_empty() {
            let people: Vec<Value> = bcc
                .iter()
                .map(|person| {
                    let name = person.name.as_deref().unwrap_or(&person.address);
                    json!({ "emailAddress": { "address": person.address, "name": name } })
                })
                .collect();
            self.update(id, &json!({ "bccRecipients": people })).await?;
        }
        for file in files {
            self.attach(id, file).await?;
        }
        Ok(())
    }

    async fn attach(&self, draft: &str, file: File) -> Result<(), Trouble> {
        if file.data.len() <= FILE_ONE_GO {
            let what = json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": file.name,
                "contentType": file.mimetype,
                "contentBytes": parse::base64(&file.data),
            });
            let url = self.at(&["messages", draft, "attachments"]);
            return self.tell(Method::POST, url, &what).await.map(drop);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Upload {
            upload_url: String,
        }
        let what = json!({ "AttachmentItem": {
            "attachmentType": "file",
            "name": file.name,
            "contentType": file.mimetype,
            "size": file.data.len(),
        } });
        let url = self.at(&["messages", draft, "attachments", "createUploadSession"]);
        let upload: Upload = self.tell(Method::POST, url, &what).await?.json().await?;
        let total = file.data.len();
        let mut start = 0;
        for piece in file.data.chunks(PIECE) {
            let end = start + piece.len();
            // This address lets anyone upload who knows it: no token goes with it.
            let response = self
                .http
                .put(&upload.upload_url)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(CONTENT_RANGE, format!("bytes {start}-{}/{total}", end - 1))
                .body(piece.to_vec())
                .send()
                .await
                .map_err(lost)?;
            if !response.status().is_success() {
                let why = format!("a file couldn't be uploaded ({})", response.status());
                return Err(Failure::Connection(why).into());
            }
            start = end;
        }
        Ok(())
    }
}

/// For what goes wrong before a mail is handed over.
fn not_sent(trouble: Trouble) -> NotSent {
    match Failure::from(trouble) {
        Failure::Refused(reason) => NotSent::Rejected(reason),
        failure => NotSent::Later(failure),
    }
}

/// `ms` as the API writes times.
fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// What an answer other than "yes" means.
fn trouble(status: StatusCode, body: &[u8]) -> Trouble {
    #[derive(Deserialize)]
    struct Body {
        error: Problem,
    }
    #[derive(Deserialize)]
    struct Problem {
        code: Option<String>,
        message: Option<String>,
    }
    let (code, message) = serde_json::from_slice::<Body>(body).map_or_else(
        |_| (String::new(), None),
        |body| (body.error.code.unwrap_or_default(), body.error.message),
    );
    let lower = code.to_lowercase();
    if status == StatusCode::GONE
        || lower.contains("syncstate")
        || lower.contains("resync")
        || lower.contains("deltatoken")
    {
        return Trouble::StartOver;
    }
    if lower == "mailboxnotenabledforrestapi" || lower == "mailboxnotsupportedforrestapi" {
        return Trouble::Other(Failure::Refused(
            "Microsoft says that this account has no mailbox that apps can open.".to_owned(),
        ));
    }
    if status == StatusCode::NOT_FOUND || lower == "erroritemnotfound" {
        return Trouble::Gone;
    }
    let text = match message.filter(|message| !message.is_empty()) {
        Some(message) => message,
        None => format!("{status} {code}").trim().to_owned(),
    };
    Trouble::Other(match status {
        StatusCode::UNAUTHORIZED => Failure::SignIn(text),
        StatusCode::TOO_MANY_REQUESTS => return Trouble::NotNow(text),
        _ if status.is_server_error() => Failure::Connection(text),
        _ => Failure::Refused(text),
    })
}

impl ListedFile {
    fn leaf(self) -> Option<Leaf> {
        let kind = self.kind.as_deref().unwrap_or_default();
        // A link to a file somewhere else: the text has it too.
        if kind.ends_with("referenceAttachment") {
            return None;
        }
        let is_mail = kind.ends_with("itemAttachment");
        let is_inline = self.is_inline == Some(true);
        // A picture in the text, though nothing says where.
        if is_inline && self.content_id.is_none() && !is_mail {
            return None;
        }
        let name = self.name.filter(|name| !name.is_empty());
        Some(Leaf {
            section: format!("{FILE_ID}{}", self.id),
            mimetype: if is_mail {
                "message/rfc822".to_owned()
            } else {
                self.content_type
                    .as_deref()
                    .and_then(|kind| kind.split(';').next())
                    .unwrap_or("application/octet-stream")
                    .trim()
                    .to_lowercase()
            },
            charset: None,
            flowed: false,
            name: if is_mail {
                name.map(|name| format!("{name}.eml"))
            } else {
                name
            },
            coding: Coding::Plain,
            size: self.size.unwrap_or(0),
            attached: !is_inline,
            id: self
                .content_id
                .map(|id| id.trim_matches(['<', '>']).to_owned()),
            version_of: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_to_do_about_a_refusal() {
        let error = |status, code: &str| {
            let body = json!({ "error": { "code": code, "message": "Why" } }).to_string();
            trouble(StatusCode::from_u16(status).unwrap(), body.as_bytes())
        };
        assert_eq!(error(410, "SyncStateNotFound"), Trouble::StartOver);
        assert_eq!(error(400, "syncStateNotFound"), Trouble::StartOver);
        assert_eq!(error(404, "ErrorItemNotFound"), Trouble::Gone);
        assert_eq!(
            error(400, "ErrorInvalidRecipients"),
            Trouble::Other(Failure::Refused("Why".to_owned()))
        );
        assert!(matches!(
            error(401, "InvalidAuthenticationToken"),
            Trouble::Other(Failure::SignIn(_))
        ));
        assert!(matches!(
            error(504, "UnknownError"),
            Trouble::Other(Failure::Connection(_))
        ));
        assert!(matches!(
            error(404, "MailboxNotEnabledForRESTAPI"),
            Trouble::Other(Failure::Refused(_))
        ));
        let odd = trouble(StatusCode::BAD_GATEWAY, b"<html>");
        assert!(matches!(odd, Trouble::Other(Failure::Connection(_))));
    }

    #[test]
    fn reads_the_items_of_a_list() {
        let page: Page = serde_json::from_value(json!({
            "@odata.nextLink": "https://graph.microsoft.com/next",
            "value": [
                { "id": "A", "internetMessageId": "<one@x.org>", "isRead": false,
                  "flag": { "flagStatus": "flagged" }, "isDraft": false,
                  "receivedDateTime": "2026-12-29T10:00:00Z", "@odata.etag": "W/\"x\"" },
                { "id": "B", "@removed": { "reason": "deleted" } },
                { "id": "C", "isRead": true },
            ],
        }))
        .unwrap();
        let [first, gone, partly] = &page.items[..] else {
            panic!()
        };
        assert_eq!(first.message_id(), Some("one@x.org"));
        assert_eq!(first.is_flagged(), Some(true));
        assert_eq!(first.received_ms(), Some(1_798_538_400_000));
        assert!(gone.is_removed() && !first.is_removed());
        assert_eq!((partly.is_read, partly.is_flagged()), (Some(true), None));
        assert_eq!(time(1_798_538_400_123), "2026-12-29T10:00:00Z");
    }
}
