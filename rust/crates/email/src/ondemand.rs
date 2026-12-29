//! What is fetched only when the user asks for it: files, a mail as it was sent, and older mails
//! of a thread.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_imap::types::Fetch;
use estuary_base::{
    api::email::{EmailColors, EmailOriginal},
    error::CoreError,
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::Instant,
};

use crate::{
    dark::Theme,
    graph::{Graph, Trouble},
    html,
    imap::{Imap, Role, uid_set},
    outgoing,
    parse::{self, Attachment, Coding},
    settings::Failure,
    store::{self, MessageRow},
    sync::{self, Found, Mailbox, parsed, section_path},
    view::{self, FileRef},
};

/// Files fetched at the same time.
const CONNECTIONS: usize = 3;
/// How long a connection is kept for the next file.
const KEEP: Duration = Duration::from_secs(60);
/// Mails up to this size are fetched whole to be shown as they were sent.
const WHOLE: u32 = 3 * 1024 * 1024;
/// The most of one part fetched for that when they are bigger.
const PART: u32 = 2 * 1024 * 1024;
/// The biggest mail read whole for one of its files.
const BIGGEST: usize = 64 * 1024 * 1024;
/// Older mails of a thread fetched at a time.
const OLDER: usize = 10;

/// How long the mail that was last shown as it was sent is kept.
const KEEP_ORIGINAL: Duration = Duration::from_secs(5 * 60);

/// A mail for [`parse::original`], and pictures that aren't in it.
type Original = (Vec<u8>, Vec<(String, String)>);

/// Connections for what the user is waiting for, besides the ones that sync.
pub(crate) struct OnDemand {
    mailbox: Arc<Mailbox>,
    free: Mutex<Vec<(Imap, Instant)>>,
    limit: Semaphore,
    /// The mail last shown as it was sent: also shown in other colours or with its pictures.
    original: Mutex<Option<(i64, Arc<Original>)>>,
}

struct Lease<'a> {
    imap: Imap,
    /// It was used before, and may have died since.
    was_open: bool,
    _permit: SemaphorePermit<'a>,
}

impl Lease<'_> {
    /// `result` only says that this connection was dead.
    fn was_dead<T>(&self, result: &Result<T, Failure>) -> bool {
        self.was_open && matches!(result, Err(Failure::Connection(_)))
    }
}

/// `item` of the mail at the first of `places` that still has it.
async fn fetch_at(
    imap: &mut Imap,
    places: &[(String, u32)],
    item: &str,
) -> Result<Option<Fetch>, Failure> {
    for (folder, uid) in places {
        // A place can be from before the folder was numbered anew. Syncing finds that out.
        imap.go_to(folder).await?;
        if let Some(fetch) = imap.fetch_file(*uid, item).await? {
            return Ok(Some(fetch));
        }
    }
    Ok(None)
}

/// The mails with the ids `wanted`, from the first of `folders` that has them.
async fn find_mails(
    imap: &mut Imap,
    mailbox: &Mailbox,
    folders: &[(Role, String)],
    wanted: &[String],
) -> Result<Vec<(Role, Found)>, Failure> {
    let mut found = Vec::new();
    let mut left = wanted.to_vec();
    for (role, folder) in folders {
        if left.is_empty() {
            break;
        }
        imap.go_to(folder).await?;
        let mut here = Vec::new();
        for id in std::mem::take(&mut left) {
            let query = format!("HEADER Message-ID \"<{id}>\"");
            match imap.search(&query).await?.first() {
                Some(uid) => here.push(*uid),
                None => left.push(id),
            }
        }
        if here.is_empty() {
            continue;
        }
        let answers = imap.fetch(&uid_set(here), &sync::head_items()).await?;
        for (head, _) in answers.iter().filter_map(sync::Head::read) {
            if let Some(mail) = sync::fetch_mail(imap, mailbox, *role, &head).await? {
                found.push((*role, head.found(mail)));
            }
        }
    }
    Ok(found)
}

/// The mails with the ids `wanted` in a Microsoft mailbox, from the folders read here.
async fn find_at_microsoft(
    graph: &Graph,
    mailbox: &Mailbox,
    folders: &[(Role, String)],
    wanted: &[String],
) -> Result<Vec<(Role, Found)>, Failure> {
    let mut found = Vec::new();
    for id in wanted {
        let copies = match graph.find(id).await {
            Ok(copies) => copies,
            // Not an id it can look for.
            Err(Trouble::Gone | Trouble::Other(Failure::Refused(_))) => continue,
            Err(other) => return Err(other.into()),
        };
        let here = copies.into_iter().find_map(|item| {
            let parent = item.parent_folder_id.as_ref()?;
            let (role, _) = folders.iter().find(|(_, name)| name == parent)?;
            (!item.is_draft()).then_some((*role, item))
        });
        let Some((role, item)) = here else { continue };
        let mail = match graph.mail(&item.id).await {
            Ok(Some(mail)) => mail,
            Ok(None) | Err(Trouble::Gone | Trouble::Other(Failure::Refused(_))) => continue,
            Err(other) => return Err(other.into()),
        };
        let remote = item.id.clone();
        let uid = mailbox
            .store
            .write(move |conn| store::number_of(conn, &remote))
            .await?;
        let found_here = Found {
            uid,
            flags: item.flags(),
            arrived_ms: item.received_ms(),
            is_news: false,
            mail,
        };
        found.push((role, found_here));
    }
    Ok(found)
}

fn missing() -> CoreError {
    CoreError::not_found("the mail server no longer has this")
}

impl OnDemand {
    pub(crate) fn new(mailbox: Arc<Mailbox>) -> Arc<Self> {
        Arc::new(Self {
            mailbox,
            free: Mutex::default(),
            limit: Semaphore::new(CONNECTIONS),
            original: Mutex::default(),
        })
    }

    fn free(&self) -> std::sync::MutexGuard<'_, Vec<(Imap, Instant)>> {
        self.free.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Closes all connections (the network or the password changed).
    pub(crate) fn drop_connections(&self) {
        self.free().clear();
    }

    /// A connection to use: one that's open (unless it has to be `new`), or a new one.
    async fn lease(&self, new: bool) -> Result<Lease<'_>, CoreError> {
        let permit = self
            .limit
            .acquire()
            .await
            .map_err(|_| CoreError::not_signed_in("this email account was removed"))?;
        let open = {
            let mut free = self.free();
            free.retain(|(_, used)| used.elapsed() < KEEP);
            if new { None } else { free.pop() }
        };
        if let Some((imap, _)) = open {
            return Ok(Lease {
                imap,
                was_open: true,
                _permit: permit,
            });
        }
        let login = self.mailbox.login.borrow().clone();
        Ok(Lease {
            imap: Imap::open(&login).await?,
            was_open: false,
            _permit: permit,
        })
    }

    /// Takes a connection back, if it still works.
    fn done<T>(self: &Arc<Self>, lease: Lease<'_>, result: &Result<T, Failure>) {
        if !matches!(result, Err(Failure::Connection(_))) {
            self.keep(lease.imap);
        }
    }

    fn keep(self: &Arc<Self>, imap: Imap) {
        self.free().push((imap, Instant::now()));
        let this = Arc::downgrade(self);
        estuary_base::runtime::handle().spawn(async move {
            tokio::time::sleep(KEEP).await;
            if let Some(this) = this.upgrade() {
                this.free().retain(|(_, used)| used.elapsed() < KEEP);
            }
        });
    }

    /// `item` of a mail, from the first folder that still has it.
    async fn fetch(self: &Arc<Self>, message: i64, item: &str) -> Result<Fetch, CoreError> {
        let places = self
            .mailbox
            .store
            .read(move |conn| store::places(conn, message))
            .await?;
        let mut lease = self.lease(false).await?;
        let mut result = fetch_at(&mut lease.imap, &places, item).await;
        if lease.was_dead(&result) {
            drop(lease);
            lease = self.lease(true).await?;
            result = fetch_at(&mut lease.imap, &places, item).await;
        }
        self.done(lease, &result);
        result?.ok_or_else(missing)
    }

    /// A mail in a Microsoft mailbox as it was sent, up to `most` bytes, whether that's all of it,
    /// and the id it was found under.
    async fn mime(
        &self,
        graph: &Graph,
        message: i64,
        most: usize,
    ) -> Result<(Vec<u8>, bool, String), CoreError> {
        for id in self.ids(message).await? {
            match graph.mime(&id, most).await {
                Err(Trouble::Gone) => {}
                result => {
                    let (raw, is_whole) = result?;
                    return Ok((raw, is_whole, id));
                }
            }
        }
        Err(missing())
    }

    /// What Microsoft calls a mail: each copy of it.
    async fn ids(&self, message: i64) -> Result<Vec<String>, CoreError> {
        self.mailbox
            .store
            .read(move |conn| store::remote_ids_of(conn, message))
            .await
    }

    /// A file of a mail in a Microsoft mailbox.
    async fn file_at_microsoft(
        &self,
        graph: &Graph,
        message: i64,
        file: Attachment,
    ) -> Result<Vec<u8>, CoreError> {
        if let Some(file) = Graph::file_id(&file.section) {
            for mail in self.ids(message).await? {
                match graph.file(&mail, file).await {
                    Err(Trouble::Gone) => {}
                    result => return Ok(result?),
                }
            }
            return Err(missing());
        }
        // Its place is from when the mail was read whole, or written here. Microsoft puts mails
        // together anew each time, so that place isn't certain.
        let (raw, ..) = self.mime(graph, message, BIGGEST).await?;
        parsed(move || {
            let mail = parse::read(&raw, None)?;
            let named = |other: &&Attachment| other.name == file.name;
            let same = mail
                .attachments
                .iter()
                .filter(named)
                .find(|other| other.section == file.section)
                .or_else(|| mail.attachments.iter().find(named))?;
            parse::file(&raw, &same.section)
        })
        .await?
        .ok_or_else(missing)
    }

    /// The file of a mail that isn't in Sent yet.
    async fn unsent(&self, message_id: &str) -> Option<Vec<u8>> {
        let file = outgoing::file_of(&self.mailbox.dir, message_id)?;
        tokio::fs::read(file).await.ok()
    }

    /// Downloads a file of a mail.
    pub(crate) async fn file(self: &Arc<Self>, source: &str) -> Result<Vec<u8>, CoreError> {
        let wanted: FileRef = serde_json::from_str(source)
            .map_err(|_| CoreError::invalid_argument("not a file of a mail"))?;
        let section = wanted.section.clone();
        if let Some(raw) = self.unsent(&wanted.mail).await {
            return parsed(move || parse::file(&raw, &section))
                .await?
                .ok_or_else(missing);
        }
        let row = self.mail(&wanted.mail).await?;
        let file = row
            .attachments
            .into_iter()
            .find(|file| file.section == section)
            .ok_or_else(missing)?;
        if let Some(graph) = &self.mailbox.graph {
            return self.file_at_microsoft(graph, row.id, file).await;
        }
        let coding = file.coding;
        let fetch = self
            .fetch(row.id, &format!("(UID BODY.PEEK[{section}])"))
            .await?;
        parsed(move || {
            let data = fetch.section(&section_path(&section))?;
            Some(parse::decode(coding, data))
        })
        .await?
        .ok_or_else(missing)
    }

    async fn mail(&self, event_id: &str) -> Result<MessageRow, CoreError> {
        let event_id = event_id.to_owned();
        self.mailbox
            .store
            .read(move |conn| view::mail_of(conn, &event_id))
            .await?
            .ok_or_else(|| CoreError::not_found("this mail is no longer here"))
    }

    /// The beginning of a mail as the server has it, header first.
    pub(crate) async fn source(self: &Arc<Self>, event_id: &str) -> Result<String, CoreError> {
        const MOST: usize = 256 * 1024;
        let row = self.mail(event_id).await?;
        let raw = match (self.unsent(&row.message_id).await, &self.mailbox.graph) {
            (Some(raw), _) => raw,
            (None, Some(graph)) => self.mime(graph, row.id, MOST).await?.0,
            (None, None) => {
                let item = format!("(UID BODY.PEEK[]<0.{MOST}>)");
                let fetch = self.fetch(row.id, &item).await?;
                fetch.body().ok_or_else(missing)?.to_vec()
            }
        };
        let raw = &raw[..raw.len().min(MOST)];
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    /// The mail `message` as it was sent, from memory if it was shown just now.
    async fn sent_as(
        self: &Arc<Self>,
        message: i64,
        message_id: &str,
    ) -> Result<Arc<Original>, CoreError> {
        let last = || self.original.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, original)) = last().as_ref().filter(|(id, _)| *id == message) {
            return Ok(original.clone());
        }
        let original = Arc::new(match self.unsent(message_id).await {
            Some(raw) => (raw, Vec::new()),
            None => self.for_original(message).await?,
        });
        *last() = Some((message, original.clone()));
        let (this, kept) = (Arc::downgrade(self), Arc::downgrade(&original));
        tokio::spawn(async move {
            tokio::time::sleep(KEEP_ORIGINAL).await;
            if let Some(this) = this.upgrade() {
                let mut last = this.original.lock().unwrap_or_else(PoisonError::into_inner);
                last.take_if(|(_, original)| kept.as_ptr() == Arc::as_ptr(original));
            }
        });
        Ok(original)
    }

    /// A mail as it was sent, as a page. `pictures`: with those on the internet. `dark`: with its
    /// colours changed to fit these.
    pub(crate) async fn original(
        self: &Arc<Self>,
        event_id: &str,
        pictures: bool,
        dark: Option<EmailColors>,
    ) -> Result<EmailOriginal, CoreError> {
        let row = self.mail(event_id).await?;
        let sent = self.sent_as(row.id, &row.message_id).await?;
        parsed(move || {
            let dark = dark.map(Theme::new);
            let (raw, more) = &*sent;
            let (text, mut own) = parse::original(raw)?;
            own.extend(more.iter().cloned());
            Some(match text {
                Ok(source) => {
                    let (html, has_remote_pictures) =
                        html::page(&source, &own.into_iter().collect(), pictures, dark);
                    EmailOriginal {
                        html,
                        has_remote_pictures,
                    }
                }
                Err(text) => EmailOriginal {
                    html: html::text_page(&text, dark),
                    has_remote_pictures: false,
                },
            })
        })
        .await?
        .ok_or_else(|| CoreError::not_found("this mail can't be read"))
    }

    /// [`Self::for_original`] in a Microsoft mailbox.
    async fn original_at_microsoft(
        &self,
        graph: &Graph,
        message: i64,
    ) -> Result<Original, CoreError> {
        let most = usize::try_from(WHOLE).unwrap_or(usize::MAX);
        let (raw, is_whole, id) = self.mime(graph, message, most).await?;
        if is_whole {
            return Ok((raw, Vec::new()));
        }
        // The text comes first, and pictures after files may be missing.
        let (raw, html) = parsed(move || {
            let html = parse::original(&raw).and_then(|(text, _)| text.ok());
            (raw, html.unwrap_or_default())
        })
        .await?;
        let mut pictures = Vec::new();
        for file in graph.files(&id).await? {
            let is_shown = file.id.as_ref().is_some_and(|id| {
                let named = [id.clone(), id.replace('@', "%40")];
                named
                    .iter()
                    .any(|name| html.contains(&format!("cid:{name}")))
            });
            let (Some(cid), Some(section)) = (&file.id, Graph::file_id(&file.section)) else {
                continue;
            };
            if is_shown
                && file.mimetype.starts_with("image/")
                && file.size <= u64::from(PART)
                && let Ok(data) = graph.file(&id, section).await
                && let Some(url) = parse::picture_url(&file.mimetype, &data)
            {
                pictures.push((cid.clone(), url));
            }
        }
        Ok((raw, pictures))
    }

    /// Enough of a mail for [`parse::original`], and pictures that aren't in that.
    async fn for_original(self: &Arc<Self>, message: i64) -> Result<Original, CoreError> {
        if let Some(graph) = &self.mailbox.graph {
            return self.original_at_microsoft(graph, message).await;
        }
        let size = self.fetch(message, "(UID RFC822.SIZE)").await?.size;
        if size.is_some_and(|size| size <= WHOLE) {
            let fetch = self.fetch(message, "(UID BODY.PEEK[])").await?;
            return Ok((fetch.body().ok_or_else(missing)?.to_vec(), Vec::new()));
        }
        let fetch = self
            .fetch(message, "(UID BODYSTRUCTURE BODY.PEEK[HEADER])")
            .await?;
        let leaves = parse::described_leaves(fetch.bodystructure().ok_or_else(missing)?);
        let header = fetch.header().unwrap_or_default().to_vec();
        let mut texts = Vec::new();
        for leaf in parse::wanted_texts(&leaves, false) {
            let item = format!("(UID BODY.PEEK[{}]<0.{PART}>)", leaf.section);
            let fetch = self.fetch(message, &item).await?;
            if let Some(text) = fetch.section(&section_path(&leaf.section)) {
                texts.push((leaf, text.to_vec()));
            }
        }
        let parts: Vec<_> = texts
            .iter()
            .map(|(leaf, text)| (*leaf, text.as_slice()))
            .collect();
        let mut pictures = Vec::new();
        for leaf in &leaves {
            let Some(id) = leaf
                .id
                .as_ref()
                .filter(|_| leaf.mimetype.starts_with("image/") && leaf.size <= u64::from(PART))
            else {
                continue;
            };
            let named = [id.clone(), id.replace('@', "%40")];
            let is_shown = texts.iter().any(|(text, data)| {
                let html = parse::decode(text.coding, data);
                named.iter().any(|name| {
                    let name = format!("cid:{name}");
                    html.windows(name.len()).any(|w| w == name.as_bytes())
                })
            });
            if !is_shown {
                continue;
            }
            let item = format!("(UID BODY.PEEK[{}])", leaf.section);
            let fetch = self.fetch(message, &item).await?;
            if let Some(data) = fetch.section(&section_path(&leaf.section)) {
                let data: Vec<u8> = match leaf.coding {
                    Coding::Plain => data.to_vec(),
                    coding => parse::decode(coding, data),
                };
                if let Some(url) = parse::picture_url(&leaf.mimetype, &data) {
                    pictures.push((id.clone(), url));
                }
            }
        }
        Ok((parse::assemble(&header, &parts), pictures))
    }

    /// Fetches mails that `thread` names and that are older than what's kept here. `tried`: the
    /// ones not to look for (again).
    pub(crate) async fn older(
        self: &Arc<Self>,
        thread: &str,
        tried: &Mutex<HashSet<String>>,
    ) -> Result<(), CoreError> {
        let tried = || tried.lock().unwrap_or_else(PoisonError::into_inner);
        let of = thread.to_owned();
        let mut wanted = self
            .mailbox
            .store
            .read(move |conn| store::missing_mails(conn, &of))
            .await?;
        wanted.retain(|id| {
            !tried().contains(id)
                && id
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
        });
        wanted.truncate(OLDER);
        if wanted.is_empty() {
            return Ok(());
        }
        let of = thread.to_owned();
        let own = self
            .mailbox
            .store
            .read(move |conn| store::own_folders_of(conn, &of))
            .await?;
        let mut folders = Vec::new();
        for role in [Role::Archive, Role::Inbox, Role::Sent]
            .into_iter()
            .chain(own)
        {
            let folder = self
                .mailbox
                .store
                .read(move |conn| store::folder(conn, role))
                .await?;
            folders.extend(folder.map(|folder| (role, folder.name)));
        }
        let thread = thread.to_owned();
        let found = if let Some(graph) = &self.mailbox.graph {
            find_at_microsoft(graph, &self.mailbox, &folders, &wanted).await?
        } else {
            let mut lease = self.lease(false).await?;
            let mut result = find_mails(&mut lease.imap, &self.mailbox, &folders, &wanted).await;
            if lease.was_dead(&result) {
                drop(lease);
                lease = self.lease(true).await?;
                result = find_mails(&mut lease.imap, &self.mailbox, &folders, &wanted).await;
            }
            self.done(lease, &result);
            result?
        };
        tried().extend(wanted);
        if found.is_empty() {
            return Ok(());
        }
        self.keep_older(thread, found).await
    }

    /// Stores older mails of `thread`.
    async fn keep_older(&self, thread: String, found: Vec<(Role, Found)>) -> Result<(), CoreError> {
        let of = thread.clone();
        self.mailbox
            .store
            .write(move |conn| {
                let base: String =
                    conn.query_row("SELECT base FROM threads WHERE id = ?1", [&of], |row| {
                        row.get(0)
                    })?;
                for (role, found) in &found {
                    let (uid, flags, mail) = (found.uid, found.flags, &found.mail);
                    // One about something else has a chat of its own, which isn't being read now.
                    if parse::base_subject(&mail.subject) == base
                        && store::place_known(conn, *role, uid, flags, &mail.id)?.is_none()
                    {
                        store::insert_mail(conn, *role, uid, flags, found.arrived_ms, mail)?;
                    }
                }
                Ok(())
            })
            .await?;
        self.mailbox.store.changed(&thread);
        Ok(())
    }
}
