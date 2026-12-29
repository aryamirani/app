//! Keeping this device and the mailbox the same.
//!
//! One connection waits for news in the inbox ([`watch`]); another, opened when there's
//! something to do, reads the folders and tells the server what the user changed. Sending has a
//! task of its own (`outbox.rs`), so a long first sync doesn't hold up a reply.
//!
//! Folders are read newest mail first, in small steps, and new mail and what the user does go
//! between them. What's stored already isn't fetched again, so a sync that was cut off goes on
//! where it stopped.
//!
//! A Microsoft mailbox is read another way (`graph_sync.rs`), which shares what's on [`Mailbox`].

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_imap::{
    imap_proto::SectionPath,
    types::{Fetch, Flag},
};
use chrono::{TimeZone, Utc};
use estuary_base::{
    api::types::{Account, ConnectionState, IncomingMessage, RemovedMessage},
    networks::StarChange,
    runtime,
};
use tokio::{
    sync::{Notify, broadcast, oneshot, watch},
    time::Instant,
};
use tracing::{debug, info, warn};

use crate::{
    bulk,
    graph::Graph,
    graph_sync,
    imap::{Folders, Imap, Role, Waited, uid_set},
    parse::{self, Mail},
    settings::{Failure, Login},
    store::{self, Change, Flags, FolderState, Pending, Store, now_ms},
    view::{self, Viewer},
};

/// How long to wait for news before asking again: servers end the waiting after half an hour,
/// and mobile networks forget connections that are silent for long.
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);
/// How often to look for new mail on servers that can't tell. On phones, asking costs battery.
pub(crate) const ASK_EVERY: Duration =
    Duration::from_secs(if cfg!(target_os = "android") { 120 } else { 60 });
/// How often all folders are read, for what was done in other apps.
pub(crate) const READ_ALL_EVERY: Duration = Duration::from_secs(15 * 60);
/// A connection not used for this long is closed: servers and networks drop it anyway.
const KEEP_CONNECTION: Duration = Duration::from_secs(3 * 60);

/// Mails whose headers are fetched together.
const BATCH: usize = 50;
/// Mails up to this size are fetched whole: from people, and from programs.
const WHOLE: u32 = 100 * 1024;
const WHOLE_BULK: u32 = 24 * 1024;
/// The most fetched of one text part of a bigger one.
const TEXT_PART: u32 = 512 * 1024;
const TEXT_PART_BULK: u32 = 128 * 1024;
/// The most asked for at once.
const BATCH_BYTES: u64 = 2 * 1024 * 1024;
/// UIDs in one command: servers limit how long a line can be.
const SET: usize = 200;

pub(crate) const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Wrong passwords in a row before the account counts as signed out: servers have bad moments.
const SIGN_IN_TRIES: u32 = 3;

/// What wakes the tasks.
#[derive(Default)]
pub(crate) struct Wake {
    /// The inbox may have news.
    pub(crate) inbox: Notify,
    /// Read all folders.
    pub(crate) all: Notify,
    /// The user changed something the server should know.
    pub(crate) changes: Notify,
    /// There's something to send.
    pub(crate) outbox: Notify,
    /// Connect again, now.
    pub(crate) restart: Notify,
}

/// What an account's tasks share with the app's side of it.
pub(crate) struct Mailbox {
    pub(crate) store: Store,
    pub(crate) viewer: Viewer,
    pub(crate) dir: PathBuf,
    pub(crate) login: watch::Sender<Arc<Login>>,
    pub(crate) account: watch::Sender<Account>,
    pub(crate) incoming: broadcast::Sender<IncomingMessage>,
    pub(crate) removed: broadcast::Sender<RemovedMessage>,
    pub(crate) stars: broadcast::Sender<StarChange>,
    pub(crate) wake: Wake,
    /// For a Microsoft mailbox: its way there, instead of IMAP and SMTP.
    pub(crate) graph: Option<Graph>,
    /// Mails whose structure is being fetched, as folder and UID. One still in here when a
    /// connection was lost over it is fetched in a simpler way.
    delicate: Mutex<HashSet<(Role, u32)>>,
}

impl Mailbox {
    pub(crate) fn new(
        store: Store,
        viewer: Viewer,
        dir: PathBuf,
        login: Login,
        account: Account,
        graph: Option<Graph>,
    ) -> Self {
        Self {
            store,
            viewer,
            dir,
            login: watch::channel(Arc::new(login)).0,
            account: watch::channel(account).0,
            incoming: broadcast::channel(64).0,
            removed: broadcast::channel(256).0,
            stars: broadcast::channel(256).0,
            wake: Wake::default(),
            graph,
            delicate: Mutex::default(),
        }
    }

    fn set_connection(&self, connection: ConnectionState) {
        self.account.send_if_modified(|account| {
            let changed = account.connection != connection;
            account.connection = connection;
            changed
        });
    }

    /// The server lets the user in.
    pub(crate) async fn is_connected(&self) -> Result<(), Failure> {
        self.set_connection(ConnectionState::Connected);
        self.store.write(store::hurry_outbox).await?;
        self.wake.outbox.notify_one();
        Ok(())
    }

    pub(crate) fn changed(&self, threads: &[String]) {
        if threads.len() > 20 {
            self.store.changed("");
        } else {
            for thread in threads {
                self.store.changed(thread);
            }
        }
    }

    /// Changes mails, here at once and on the server as soon as possible.
    pub(crate) async fn change(
        &self,
        messages: Vec<i64>,
        change: Change,
    ) -> Result<(), estuary_base::error::CoreError> {
        if messages.is_empty() {
            return Ok(());
        }
        let threads = self
            .store
            .write(move |conn| store::change(conn, &messages, change))
            .await?;
        self.changed(&threads);
        self.wake.changes.notify_one();
        Ok(())
    }

    pub(crate) async fn save_folders(&self, folders: Folders) -> Result<(), Failure> {
        self.store
            .write(move |conn| store::save_folders(conn, &folders))
            .await?;
        Ok(())
    }

    /// Stores mails found in folder `role`.
    pub(crate) async fn keep(&self, role: Role, found: Vec<Found>) -> Result<(), Failure> {
        let stored = self
            .store
            .write(move |conn| {
                found
                    .iter()
                    .map(|found| {
                        let (uid, flags, mail) = (found.uid, found.flags, &found.mail);
                        // The same mail can be in a folder twice (sent to the user and to a list
                        // they're on).
                        let stored = match store::place_known(conn, role, uid, flags, &mail.id)? {
                            Some(known) => known,
                            None => {
                                store::insert_mail(conn, role, uid, flags, found.arrived_ms, mail)?
                            }
                        };
                        Ok((stored, found.is_news))
                    })
                    .collect()
            })
            .await?;
        self.tell(role, stored).await
    }

    /// Tells the app about mails that were stored, or that folder `role` turned out to have too,
    /// and whether each is news.
    pub(crate) async fn tell(
        &self,
        role: Role,
        stored: Vec<(store::Stored, bool)>,
    ) -> Result<(), Failure> {
        let mut threads: Vec<String> = stored.iter().map(|(mail, _)| mail.thread.clone()).collect();
        threads.dedup();
        self.changed(&threads);
        if role != Role::Inbox {
            return Ok(());
        }
        for (mail, is_news) in stored {
            if !is_news || mail.from_me {
                continue;
            }
            let viewer = self.viewer.clone();
            let incoming = self
                .store
                .read(move |conn| view::incoming(conn, &viewer, mail.message))
                .await?;
            // Old mail that turns up (moved here from another mailbox) isn't news.
            let recent = |message: &IncomingMessage| {
                i64::try_from(message.timestamp_ms).unwrap_or(i64::MAX) > now_ms() - DAY_MS
            };
            if let Some(message) = incoming.filter(recent) {
                let _ = self.incoming.send(message);
            }
        }
        Ok(())
    }

    /// All folders have been read: mails that are in none of them are gone.
    pub(crate) async fn forget_gone(&self) -> Result<(), Failure> {
        let gone = self
            .store
            .write(|conn| {
                store::delete_empty_threads(conn, now_ms() - DAY_MS)?;
                store::delete_gone(conn)
            })
            .await?;
        let threads: Vec<String> = gone.iter().map(|(thread, _)| thread.clone()).collect();
        self.changed(&threads);
        for (thread, event_id) in gone {
            let _ = self.removed.send(RemovedMessage {
                chat: self.viewer.chat(&thread),
                event_id,
            });
        }
        crate::outbox::sweep(self).await;
        Ok(())
    }

    /// Tells the app's list of starred messages what changed.
    pub(crate) async fn tell_stars(&self) -> Result<(), Failure> {
        loop {
            let viewer = self.viewer.clone();
            let changes = self
                .store
                .read(move |conn| view::untold_stars(conn, &viewer))
                .await?;
            if changes.is_empty() {
                return Ok(());
            }
            let mut told = Vec::with_capacity(changes.len());
            for (message, change) in changes {
                // With nobody listening yet, later.
                if self.stars.send(change).is_err() {
                    break;
                }
                told.push(message);
            }
            if told.is_empty() {
                return Ok(());
            }
            self.store
                .write(move |conn| view::stars_told(conn, &told))
                .await?;
        }
    }
}

/// Connects, and again whenever the connection ends, until dropped.
pub(crate) async fn run(mailbox: Arc<Mailbox>) {
    let mut login = mailbox.login.subscribe();
    let mut failures = 0u32;
    let mut refused = 0u32;
    loop {
        let now = login.borrow_and_update().clone();
        let mut connected = false;
        let end = tokio::select! {
            end = stay_connected(&mailbox, now, &mut connected) => end.map_err(Some),
            // Other settings, or the network changed: start over.
            _ = login.changed() => Err(None),
            () = mailbox.wake.restart.notified() => Err(None),
        };
        if connected {
            failures = 0;
            refused = 0;
        }
        let wait = match end {
            Ok(never) => match never {},
            Err(None) => {
                mailbox.set_connection(ConnectionState::Connecting);
                continue;
            }
            Err(Some(Failure::SignIn(reason))) => {
                refused += 1;
                info!("the mail server refuses the sign-in ({refused})");
                if refused >= SIGN_IN_TRIES {
                    mailbox.set_connection(ConnectionState::SignedOut { message: reason });
                    tokio::select! {
                        _ = login.changed() => {}
                        () = mailbox.wake.restart.notified() => {}
                    }
                    refused = 0;
                    mailbox.set_connection(ConnectionState::Connecting);
                    continue;
                }
                Duration::from_secs(u64::from(refused) * 20)
            }
            Err(Some(failure)) => {
                failures += 1;
                // The reason can name the server, but nothing of the user's.
                info!(
                    "the connection to the mail server ended: {}",
                    failure.text()
                );
                Duration::from_secs(2u64.saturating_pow(failures.min(8)))
            }
        };
        mailbox.set_connection(ConnectionState::Offline);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = login.changed() => {}
            () = mailbox.wake.restart.notified() => {}
        }
        mailbox.set_connection(ConnectionState::Connecting);
    }
}

/// Everything between connecting and losing the connection. `connected`: it got that far.
async fn stay_connected(
    mailbox: &Arc<Mailbox>,
    login: Arc<Login>,
    connected: &mut bool,
) -> Result<Never, Failure> {
    match &mailbox.graph {
        Some(graph) => {
            graph_sync::Session::new(mailbox, graph, &login)
                .run(connected)
                .await
        }
        None => Session::new(mailbox, login).run(connected).await,
    }
}

/// A server that can be told what the user changed.
pub(crate) trait Remote {
    async fn tell_change(&mut self, change: Change, items: &[Pending]) -> Result<(), Failure>;
}

/// Tells the server what the user changed.
pub(crate) async fn tell_changes(
    mailbox: &Mailbox,
    server: &mut impl Remote,
) -> Result<(), Failure> {
    let pending = mailbox.store.read(store::pending).await?;
    let of = |change: Change| -> Vec<Pending> {
        pending
            .iter()
            .filter(|item| item.change == change)
            .cloned()
            .collect()
    };
    // A mail deleted as well goes last: it can't be reached any more after that.
    for change in [
        Change::Seen(true),
        Change::Seen(false),
        Change::Flagged(true),
        Change::Flagged(false),
        Change::Inbox(true),
        Change::Inbox(false),
        Change::Trash,
    ] {
        let items = of(change);
        if items.is_empty() {
            continue;
        }
        let refused = match server.tell_change(change, &items).await {
            Ok(()) => false,
            Err(Failure::Refused(reason)) => {
                warn!("the mail server refuses a change: {reason}");
                true
            }
            Err(failure) => return Err(failure),
        };
        let threads = mailbox
            .store
            .write(move |conn| store::settle(conn, &items, refused))
            .await?;
        mailbox.changed(&threads);
    }
    Ok(())
}

/// Waits for news in the inbox on a connection of its own, until that ends.
async fn watch_inbox(mailbox: Arc<Mailbox>, login: Arc<Login>, inbox: String) -> Failure {
    async fn watch(mailbox: &Mailbox, login: &Login, inbox: &str) -> Result<(), Failure> {
        let mut imap = Imap::open(login).await?;
        imap.select(inbox).await?;
        loop {
            if imap.can.idle {
                // What came before the server began to tell is found by looking.
                let look = || mailbox.wake.inbox.notify_one();
                let (again, waited) = imap.wait(LONGEST_WAIT, look).await?;
                imap = again;
                if waited == Waited::News {
                    // News comes in bursts.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            } else {
                tokio::time::sleep(ASK_EVERY).await;
                imap.select(inbox).await?;
                mailbox.wake.inbox.notify_one();
            }
        }
    }
    match watch(&mailbox, &login, &inbox).await {
        Ok(()) => Failure::Connection("the mail server hung up".to_owned()),
        Err(failure) => failure,
    }
}

pub(crate) enum Never {}

/// The time between connecting and losing the connection.
struct Session<'a> {
    mailbox: &'a Arc<Mailbox>,
    login: Arc<Login>,
    /// The connection to work with, and when it was last used.
    imap: Option<(Imap, Instant)>,
    /// Folders that mail was moved to and that haven't been read since: until then mail seems
    /// gone that isn't.
    unread: HashSet<Role>,
}

/// A folder being read.
struct Reading {
    role: Role,
    /// How the folder will have been once all is read.
    state: FolderState,
    /// The mails to ask about, the newest last.
    missing: Vec<u32>,
    /// Of the mails asked about, the ones to fetch, the next last.
    heads: Vec<Head>,
    /// Mail from this UID on came since the folder was read, or began to be: it's news.
    news_from: Option<u32>,
}

impl Reading {
    fn is_done(&self) -> bool {
        self.missing.is_empty() && self.heads.is_empty()
    }

    fn is_news(&self, uid: u32) -> bool {
        self.news_from.is_some_and(|from| uid >= from)
    }

    fn found(&self, head: Head, mut mail: Mail) -> Found {
        mail.signs.wanted = head.is_wanted;
        Found {
            is_news: self.is_news(head.uid),
            ..head.found(mail)
        }
    }
}

/// A mail found in a folder.
pub(crate) struct Found {
    pub(crate) uid: u32,
    pub(crate) flags: Flags,
    pub(crate) arrived_ms: Option<i64>,
    /// It arrived just now, rather than being read for the first time.
    pub(crate) is_news: bool,
    pub(crate) mail: Mail,
}

/// The first thing fetched of a mail.
pub(crate) fn head_items() -> String {
    format!(
        "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({})])",
        parse::FIRST_FIELDS
    )
}

/// What is known of a mail before it's fetched.
pub(crate) struct Head {
    uid: u32,
    flags: Flags,
    arrived_ms: Option<i64>,
    size: u32,
    is_bulk: bool,
    /// See [`bulk::Signs::wanted`].
    is_wanted: bool,
}

impl Head {
    /// From an answer to [`head_items`], with its Message-ID.
    pub(crate) fn read(fetch: &Fetch) -> Option<(Self, Mail)> {
        let mail = parse::read_header(fetch.header()?)?;
        let from = mail.from.as_ref().map_or("", |from| from.address.as_str());
        let head = Self {
            uid: fetch.uid?,
            flags: flags_of(fetch),
            arrived_ms: fetch.internal_date().map(|date| date.timestamp_millis()),
            size: fetch.size.unwrap_or(u32::MAX),
            is_bulk: bulk::is_bulk(&mail.signs, from),
            is_wanted: false,
        };
        Some((head, mail))
    }

    pub(crate) fn found(self, mail: Mail) -> Found {
        Found {
            uid: self.uid,
            flags: self.flags,
            arrived_ms: self.arrived_ms,
            is_news: false,
            mail,
        }
    }

    /// Small enough to be fetched with everything in it.
    fn is_small(&self) -> bool {
        self.size <= if self.is_bulk { WHOLE_BULK } else { WHOLE }
    }

    fn text_part(&self) -> u32 {
        if self.is_bulk {
            TEXT_PART_BULK
        } else {
            TEXT_PART
        }
    }
}

fn flags_of(fetch: &Fetch) -> Flags {
    let mut flags = Flags::default();
    for flag in fetch.flags() {
        match flag {
            Flag::Seen => flags.seen = true,
            Flag::Flagged => flags.flagged = true,
            _ => {}
        }
    }
    flags
}

/// `ms` as IMAP writes a day.
fn day(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_default()
        .format("%-d-%b-%Y")
        .to_string()
}

pub(crate) fn section_path(section: &str) -> SectionPath {
    SectionPath::Part(
        section.split('.').filter_map(|n| n.parse().ok()).collect(),
        None,
    )
}

/// Reads mails off the async threads.
pub(crate) async fn parsed<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Failure::Connection(format!("cannot read mails: {e}")))
}

/// Fetches one of the open folder's mails, without its files if it's big.
pub(crate) async fn fetch_mail(
    imap: &mut Imap,
    mailbox: &Mailbox,
    role: Role,
    head: &Head,
) -> Result<Option<Mail>, Failure> {
    if !head.is_small() {
        return fetch_parts(imap, mailbox, role, head).await;
    }
    match imap.fetch_file(head.uid, "(UID BODY.PEEK[])").await? {
        Some(fetch) => parsed(move || parse::read(fetch.body()?, None)).await,
        None => Ok(None),
    }
}

/// Fetches the text of a mail and what it says about its files, but not the files.
async fn fetch_parts(
    imap: &mut Imap,
    mailbox: &Mailbox,
    role: Role,
    head: &Head,
) -> Result<Option<Mail>, Failure> {
    let delicate = || {
        mailbox
            .delicate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let uid = head.uid;
    let most = head.text_part();
    let is_new = delicate().insert((role, uid));
    if !is_new {
        // Its structure ended a connection before: only its beginning, then.
        let item = format!("(UID BODY.PEEK[]<0.{most}>)");
        return match imap.fetch_file(uid, &item).await? {
            Some(fetch) => parsed(move || parse::read(fetch.body()?, None)).await,
            None => Ok(None),
        };
    }
    let fetch = imap
        .fetch_file(uid, "(UID BODYSTRUCTURE BODY.PEEK[HEADER])")
        .await?;
    delicate().remove(&(role, uid));
    let Some((leaves, header)) = fetch.as_ref().and_then(|fetch| {
        let leaves = parse::described_leaves(fetch.bodystructure()?);
        Some((leaves, fetch.header()?.to_vec()))
    }) else {
        return Ok(None);
    };
    let wanted: Vec<_> = parse::wanted_texts(&leaves, head.is_bulk)
        .into_iter()
        .cloned()
        .collect();
    let mut texts = Vec::with_capacity(wanted.len());
    if !wanted.is_empty() {
        let items: Vec<String> = wanted
            .iter()
            .map(|leaf| format!("BODY.PEEK[{}]<0.{most}>", leaf.section))
            .collect();
        let fetch = imap
            .fetch_file(uid, &format!("(UID {})", items.join(" ")))
            .await?;
        for leaf in wanted {
            if let Some(text) = fetch
                .as_ref()
                .and_then(|fetch| fetch.section(&section_path(&leaf.section)))
            {
                texts.push((leaf, text.to_vec()));
            }
        }
    }
    parsed(move || {
        let texts: Vec<_> = texts
            .iter()
            .map(|(leaf, text)| (leaf, text.as_slice()))
            .collect();
        parse::read(&parse::assemble(&header, &texts), Some(&leaves))
    })
    .await
}

impl<'a> Session<'a> {
    fn new(mailbox: &'a Arc<Mailbox>, login: Arc<Login>) -> Self {
        Self {
            mailbox,
            login,
            imap: None,
            unread: HashSet::new(),
        }
    }

    fn store(&self) -> &'a Store {
        &self.mailbox.store
    }

    /// The connection to work with, opened if there's none.
    async fn imap(&mut self) -> Result<&mut Imap, Failure> {
        if self
            .imap
            .as_ref()
            .is_some_and(|(_, used)| used.elapsed() > KEEP_CONNECTION)
        {
            self.imap = None;
        }
        let imap = match self.imap.take() {
            Some((imap, _)) => imap,
            None => Imap::open(&self.login).await?,
        };
        Ok(&mut self.imap.insert((imap, Instant::now())).0)
    }

    async fn run(mut self, connected: &mut bool) -> Result<Never, Failure> {
        let folders = self.imap().await?.folders().await?;
        let inbox = folders
            .name(Role::Inbox)
            .map(str::to_owned)
            .ok_or_else(|| Failure::Refused("the mailbox has no inbox".to_owned()))?;
        self.mailbox.save_folders(folders).await?;
        *connected = true;
        self.mailbox.is_connected().await?;

        let (ended, mut watching) = oneshot::channel();
        let watch = watch_inbox(self.mailbox.clone(), self.login.clone(), inbox);
        let _watching = runtime::spawn_guarded(async move {
            let _ = ended.send(watch.await);
        });
        tell_changes(self.mailbox, &mut self).await?;
        self.read_all().await?;
        let mut next_all = Instant::now() + READ_ALL_EVERY;
        loop {
            self.mailbox.tell_stars().await?;
            if let Some(role) = self.unread.iter().next().copied() {
                self.read_folder(role).await?;
                continue;
            }
            let idle_until = Instant::now() + KEEP_CONNECTION;
            tokio::select! {
                failure = &mut watching => {
                    return Err(failure.unwrap_or_else(|_| {
                        Failure::Connection("the connection ended".to_owned())
                    }));
                }
                () = self.mailbox.wake.inbox.notified() => {
                    self.read_folder(Role::Inbox).await?;
                }
                () = self.mailbox.wake.changes.notified() => {
                    tell_changes(self.mailbox, &mut self).await?;
                }
                () = self.mailbox.wake.all.notified() => self.read_all().await?,
                () = tokio::time::sleep_until(next_all) => {
                    next_all = Instant::now() + READ_ALL_EVERY;
                    // The user may have made, renamed or deleted some.
                    let folders = self.imap().await?.folders().await?;
                    self.mailbox.save_folders(folders).await?;
                    self.read_all().await?;
                }
                () = tokio::time::sleep_until(idle_until), if self.imap.is_some() => {
                    if let Some((imap, _)) = self.imap.take() {
                        imap.close().await;
                    }
                }
            }
        }
    }

    // --- Reading -------------------------------------------------------------------------------

    async fn read_all(&mut self) -> Result<(), Failure> {
        // The user's own go last: on Gmail, their mails are known from "All Mail" by then.
        let own = self.store().read(store::own_folders).await?;
        for role in [Role::Inbox, Role::Sent, Role::Archive]
            .into_iter()
            .chain(own)
        {
            self.read_folder(role).await?;
        }
        if !self.unread.is_empty() {
            return Ok(());
        }
        self.mailbox.forget_gone().await
    }

    /// Reads what's new in a folder, seeing to anything more urgent between steps.
    async fn read_folder(&mut self, role: Role) -> Result<(), Failure> {
        use futures_util::FutureExt;
        self.unread.remove(&role);
        let Some(mut reading) = self.start(role).await? else {
            return Ok(());
        };
        while !reading.is_done() {
            self.read_some(&mut reading).await?;
            let wake = &self.mailbox.wake;
            let changed = wake.changes.notified().now_or_never().is_some();
            let has_news = wake.inbox.notified().now_or_never().is_some();
            if changed {
                tell_changes(self.mailbox, self).await?;
            }
            if has_news && role == Role::Inbox {
                self.read_newer(&mut reading).await?;
            } else if has_news {
                self.read_quietly(Role::Inbox).await?;
            }
        }
        self.finish(reading).await
    }

    /// New mail in a folder that's still being read: reading all of a mailbox for the first time
    /// takes minutes, which this mail shouldn't wait.
    async fn read_newer(&mut self, reading: &mut Reading) -> Result<(), Failure> {
        let imap = self.imap().await?;
        let now = imap.select(&reading.state.name).await?;
        if now.uid_validity != reading.state.uid_validity {
            // All numbers are void: that's for the next time it's read.
            return Ok(());
        }
        let from = reading.state.uid_next.max(1);
        let mut missing = imap.search(&format!("UID {from}:*")).await?;
        // "*" is the newest mail, even if it's older than what's asked for.
        missing.retain(|uid| *uid >= from);
        let Some(newest) = missing.last().copied() else {
            return Ok(());
        };
        let count = u32::try_from(missing.len()).unwrap_or(u32::MAX);
        let mut newer = Reading {
            role: reading.role,
            state: reading.state.clone(),
            missing,
            heads: Vec::new(),
            news_from: Some(from),
        };
        while !newer.is_done() {
            self.read_some(&mut newer).await?;
        }
        reading.state.uid_next = newest.saturating_add(1);
        reading.state.mails = reading.state.mails.saturating_add(count);
        Ok(())
    }

    /// [`Self::read_folder`], doing nothing else on the way.
    async fn read_quietly(&mut self, role: Role) -> Result<(), Failure> {
        self.unread.remove(&role);
        if let Some(mut reading) = self.start(role).await? {
            while !reading.is_done() {
                self.read_some(&mut reading).await?;
            }
            self.finish(reading).await?;
        }
        Ok(())
    }

    /// Compares a folder with what's known of it: flags and gone mails are dealt with here, new
    /// ones are for [`Self::read_some`]. `None` if there's nothing left to do.
    async fn start(&mut self, role: Role) -> Result<Option<Reading>, Failure> {
        let Some(mut state) = self
            .store()
            .read(move |conn| store::folder(conn, role))
            .await?
        else {
            return Ok(None);
        };
        let days = self.login.days;
        let imap = self.imap().await?;
        let now = match imap.select(&state.name).await {
            Ok(now) => now,
            Err(Failure::Refused(reason)) => {
                // Renamed or deleted: the next connection lists the folders again.
                warn!(folder = %role, "cannot open a mail folder: {reason}");
                return Ok(None);
            }
            Err(failure) => return Err(failure),
        };
        if state.uid_validity.is_some() && state.uid_validity != now.uid_validity {
            info!(folder = %role, "the server numbered a folder anew");
            self.store()
                .write(move |conn| store::forget_places(conn, role))
                .await?;
            state = FolderState {
                name: state.name,
                ..FolderState::default()
            };
        }
        let wanted = days.map_or(0, |days| now_ms() - i64::from(days) * DAY_MS);
        let is_first = state.since_ms.is_none();
        // Never read, or not as far back as the user wants by now.
        let reaches_back = state.since_ms.is_none_or(|since| wanted < since - DAY_MS);
        let has_new = now.uid_next.is_none_or(|next| next != state.uid_next);
        let same_flags = now.highest_modseq.is_some() && now.highest_modseq == state.modseq;
        if !reaches_back && !has_new && same_flags && now.exists == state.mails {
            return Ok(None);
        }

        let known = self
            .store()
            .read(move |conn| store::known_uids(conn, role))
            .await?;
        let span = known.first().copied().zip(known.last().copied());
        let imap = self.imap().await?;
        let mut missing = if reaches_back {
            let query = if wanted == 0 {
                "ALL".to_owned()
            } else {
                format!("SINCE {}", day(wanted))
            };
            imap.search(&query).await?
        } else if has_new {
            // "*" is the newest mail, even if it's older than what's asked for.
            let from = state.uid_next.max(1);
            let mut found = imap.search(&format!("UID {from}:*")).await?;
            found.retain(|uid| *uid >= from);
            found
        } else {
            Vec::new()
        };
        let new = u32::try_from(missing.len()).unwrap_or(u32::MAX);

        let mut threads = Vec::new();
        if let (Some((first, last)), false) = (span, same_flags) {
            let answers = match state.modseq {
                Some(modseq) if imap.can.condstore && now.highest_modseq.is_some() => {
                    imap.fetch("1:*", &format!("(UID FLAGS) (CHANGEDSINCE {modseq})"))
                        .await?
                }
                _ => {
                    imap.fetch(&format!("{first}:{last}"), "(UID FLAGS)")
                        .await?
                }
            };
            let flags: Vec<(u32, Flags)> = answers
                .iter()
                .filter_map(|fetch| Some((fetch.uid?, flags_of(fetch))))
                .collect();
            threads.extend(
                self.store()
                    .write(move |conn| store::set_flags(conn, role, &flags))
                    .await?,
            );
        }
        let as_expected = !reaches_back && now.exists == state.mails.saturating_add(new);
        if let (Some((first, last)), false) = (span, as_expected) {
            let imap = self.imap().await?;
            let there: HashSet<u32> = imap
                .search(&format!("UID {first}:{last}"))
                .await?
                .into_iter()
                .collect();
            let gone: Vec<u32> = known
                .iter()
                .copied()
                .filter(|uid| !there.contains(uid))
                .collect();
            if !gone.is_empty() {
                threads.extend(
                    self.store()
                        .write(move |conn| store::remove_places(conn, role, &gone))
                        .await?,
                );
            }
        }
        self.mailbox.changed(&threads);

        let known: HashSet<u32> = known.into_iter().collect();
        missing.retain(|uid| !known.contains(uid));
        let newest = missing.last().copied().unwrap_or(0);
        state.uid_validity = now.uid_validity;
        state.uid_next = now
            .uid_next
            .unwrap_or_else(|| state.uid_next.max(newest.saturating_add(1)));
        state.modseq = now.highest_modseq;
        state.mails = now.exists;
        if reaches_back {
            state.since_ms = Some(wanted);
        }
        debug!(
            folder = %role,
            new = missing.len(),
            "reading a mail folder"
        );
        // A first reading that was cut off goes on: what came since then is news.
        let news_from = if is_first {
            span.map(|(_, last)| last.saturating_add(1))
        } else {
            (!reaches_back).then_some(0)
        };
        Ok(Some(Reading {
            role,
            state,
            missing,
            heads: Vec::new(),
            news_from,
        }))
    }

    async fn finish(&self, reading: Reading) -> Result<(), Failure> {
        self.store()
            .write(move |conn| store::save_folder(conn, reading.role, &reading.state))
            .await?;
        Ok(())
    }

    /// Goes on with a folder by a step or two on the wire, the newest mail first.
    async fn read_some(&mut self, reading: &mut Reading) -> Result<(), Failure> {
        let mailbox = self.mailbox;
        let imap = self.imap().await?;
        imap.go_to(&reading.state.name).await?;
        let Some(next) = reading.heads.last() else {
            return self.read_heads(reading).await;
        };
        if !next.is_small() {
            if let Some(head) = reading.heads.pop()
                && let Some(mail) = fetch_parts(imap, mailbox, reading.role, &head).await?
            {
                let found = vec![reading.found(head, mail)];
                mailbox.keep(reading.role, found).await?;
            }
            return Ok(());
        }
        let mut bytes = 0;
        let count = reading
            .heads
            .iter()
            .rev()
            .take_while(|head| {
                bytes += u64::from(head.size);
                head.is_small() && bytes <= BATCH_BYTES
            })
            .count();
        let together = reading
            .heads
            .split_off(reading.heads.len().saturating_sub(count.max(1)));
        let set = uid_set(together.iter().map(|head| head.uid));
        let answers = imap.fetch(&set, "(UID BODY.PEEK[])").await?;
        let mails = parsed(move || {
            let mut heads: BTreeMap<u32, Head> =
                together.into_iter().map(|head| (head.uid, head)).collect();
            answers
                .iter()
                .filter_map(|fetch| {
                    let head = heads.remove(&fetch.uid?)?;
                    Some((head, parse::read(fetch.body()?, None)?))
                })
                .collect::<Vec<_>>()
        })
        .await?;
        let found = mails
            .into_iter()
            .map(|(head, mail)| reading.found(head, mail))
            .collect();
        self.mailbox.keep(reading.role, found).await
    }

    /// Asks about the newest of the mails still missing in the open folder, to know which to fetch.
    async fn read_heads(&mut self, reading: &mut Reading) -> Result<(), Failure> {
        let role = reading.role;
        let batch = reading
            .missing
            .split_off(reading.missing.len().saturating_sub(BATCH));
        let imap = self.imap().await?;
        let answers = imap.fetch(&uid_set(batch), &head_items()).await?;
        let heads: Vec<(Head, Mail)> =
            parsed(move || answers.iter().filter_map(Head::read).collect()).await?;
        // Mails known from another folder only get another place.
        let (placed, mut unknown) = self
            .store()
            .write(move |conn| {
                let (mut placed, mut unknown) = (Vec::new(), Vec::new());
                for (head, mail) in heads {
                    match store::place_known(conn, role, head.uid, head.flags, &mail.id)? {
                        Some(stored) => placed.push((stored, head.uid)),
                        None => unknown.push(head),
                    }
                }
                Ok((placed, unknown))
            })
            .await?;
        let placed = placed
            .into_iter()
            .map(|(stored, uid)| (stored, reading.is_news(uid)))
            .collect();
        self.mailbox.tell(role, placed).await?;
        self.ask_gmail(&mut unknown).await?;
        // The small ones go first, many at a time.
        unknown.sort_by_key(|head| (head.is_small(), head.uid));
        reading.heads = unknown;
        Ok(())
    }

    /// Whether what looks like mass mail in the open folder is mail the user wants, as Gmail knows
    /// better than its header.
    async fn ask_gmail(&mut self, heads: &mut [Head]) -> Result<(), Failure> {
        let imap = self.imap().await?;
        let doubtful: Vec<u32> = heads
            .iter()
            .filter(|head| head.is_bulk)
            .map(|head| head.uid)
            .collect();
        if !imap.can.gmail || doubtful.is_empty() {
            return Ok(());
        }
        let query = format!("UID {} {}", uid_set(doubtful), bulk::GMAIL_WANTED);
        let wanted = match imap.search(&query).await {
            Ok(wanted) => wanted,
            Err(Failure::Refused(reason)) => {
                warn!("Gmail doesn't say which mail matters: {reason}");
                return Ok(());
            }
            Err(failure) => return Err(failure),
        };
        for head in heads.iter_mut().filter(|head| wanted.contains(&head.uid)) {
            head.is_bulk = false;
            head.is_wanted = true;
        }
        Ok(())
    }

    // --- Telling the server --------------------------------------------------------------------

    async fn move_all(&mut self, from: Role, uids: &[u32], to: &str) -> Result<(), Failure> {
        let from = self.folder_named(from).await?;
        let imap = self.imap().await?;
        imap.go_to(&from).await?;
        for uids in uids.chunks(SET) {
            imap.move_to(&uid_set(uids.iter().copied()), to).await?;
        }
        Ok(())
    }

    /// The server's name of a folder known here by its purpose.
    async fn folder_named(&self, role: Role) -> Result<String, Failure> {
        self.store()
            .read(move |conn| store::folder(conn, role))
            .await?
            .map(|folder| folder.name)
            .ok_or_else(|| Failure::Refused(format!("there's no {role} folder")))
    }

    /// [`Self::folder_named`], creating the folder if the mailbox has none.
    async fn folder_for(&mut self, role: Role) -> Result<String, Failure> {
        if let Ok(name) = self.folder_named(role).await {
            return Ok(name);
        }
        let imap = self.imap().await?;
        let folders = create_folder(imap, role).await?;
        self.mailbox.save_folders(folders).await?;
        self.folder_named(role).await
    }
}

impl Remote for Session<'_> {
    async fn tell_change(&mut self, change: Change, items: &[Pending]) -> Result<(), Failure> {
        let mut places: BTreeMap<Role, Vec<u32>> = BTreeMap::new();
        for (role, uid) in items.iter().flat_map(|item| &item.places) {
            places.entry(*role).or_default().push(*uid);
        }
        match change {
            Change::Seen(on) | Change::Flagged(on) => {
                let flag = if matches!(change, Change::Seen(_)) {
                    "\\Seen"
                } else {
                    "\\Flagged"
                };
                let sign = if on { '+' } else { '-' };
                for (role, uids) in places {
                    let folder = self.folder_named(role).await?;
                    let imap = self.imap().await?;
                    imap.go_to(&folder).await?;
                    for uids in uids.chunks(SET) {
                        imap.flag(
                            &uid_set(uids.iter().copied()),
                            &format!("{sign}FLAGS.SILENT ({flag})"),
                        )
                        .await?;
                    }
                }
            }
            Change::Inbox(false) => {
                if let Some(uids) = places.remove(&Role::Inbox) {
                    let archive = self.folder_for(Role::Archive).await?;
                    self.unread.insert(Role::Archive);
                    self.move_all(Role::Inbox, &uids, &archive).await?;
                }
            }
            Change::Inbox(true) => {
                // Mails that are there already have nowhere to go.
                let away: Vec<u32> = items
                    .iter()
                    .filter(|item| item.places.iter().all(|(role, _)| *role != Role::Inbox))
                    .flat_map(|item| &item.places)
                    .filter(|(role, _)| *role == Role::Archive)
                    .map(|(_, uid)| *uid)
                    .collect();
                if !away.is_empty() {
                    let inbox = self.folder_named(Role::Inbox).await?;
                    if self.imap().await?.can.gmail {
                        // Its folders are labels: adding one is copying.
                        let archive = self.folder_named(Role::Archive).await?;
                        let imap = self.imap().await?;
                        imap.go_to(&archive).await?;
                        for uids in away.chunks(SET) {
                            imap.copy(&uid_set(uids.iter().copied()), &inbox).await?;
                        }
                    } else {
                        self.unread.insert(Role::Archive);
                        self.move_all(Role::Archive, &away, &inbox).await?;
                    }
                    // So it doesn't look archived again until the inbox is read.
                    self.read_quietly(Role::Inbox).await?;
                }
            }
            Change::Trash => {
                let trash = self.folder_for(Role::Trash).await?;
                for (role, uids) in places {
                    self.move_all(role, &uids, &trash).await?;
                }
            }
        }
        Ok(())
    }
}

/// Creates the folder for `role`. Returns the mailbox's folders.
pub(crate) async fn create_folder(imap: &mut Imap, role: Role) -> Result<Folders, Failure> {
    let name = match role {
        Role::Inbox => "INBOX",
        Role::Sent => "Sent",
        Role::Archive => "Archive",
        Role::Trash => "Trash",
        Role::Own(_) => {
            return Err(Failure::Refused("the folder is gone".to_owned()));
        }
    };
    if let Err(Failure::Refused(_)) = imap.create(name).await {
        // Some servers want every folder inside the inbox.
        imap.create(&format!("INBOX.{name}")).await?;
    }
    imap.folders().await
}
