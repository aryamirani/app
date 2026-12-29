//! Keeping this device and a Microsoft mailbox the same ([`crate::graph`]).
//!
//! Microsoft tells what changed in a folder since it was last asked, and gives an address to ask
//! at the next time: the folder's cursor. It can't tell by itself that mail came, so it's asked
//! every minute or two.
//!
//! As with other servers, folders are read newest mail first, in small steps, and new mail and
//! what the user does go between them.

use std::{collections::HashSet, sync::Arc};

use futures_util::{StreamExt, stream};
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::{
    graph::{Graph, Item, Page, Trouble},
    imap::Role,
    settings::{Failure, Login},
    store::{self, Change, Flags, FolderState, Pending, Store, Stored, now_ms},
    sync::{ASK_EVERY, DAY_MS, Found, Mailbox, Never, READ_ALL_EVERY, Remote, tell_changes},
};

/// Mails fetched together, and how many of them at the same time: Microsoft allows one more,
/// which is for what the user waits for.
const BATCH: usize = 12;
const AT_ONCE: usize = 3;
/// Asked for the mails since some day, Microsoft tells about 5,000 of a folder and what changes in
/// those. With somewhat fewer than that here, older ones are looked for in another way.
const MOST_WATCHED: usize = 4_500;

/// The time between connecting and losing the connection.
pub(crate) struct Session<'a> {
    mailbox: &'a Arc<Mailbox>,
    graph: &'a Graph,
    days: Option<u32>,
    /// When to look for new mail next.
    next_look: Instant,
    /// Until the inbox has been read to its end: mail from this time on is news.
    news_from: Option<i64>,
}

/// A mail to fetch.
struct Wanted {
    id: String,
    number: u32,
    flags: Flags,
    received_ms: Option<i64>,
}

/// A folder being read.
struct Reading {
    role: Role,
    /// The folder's id.
    id: String,
    state: FolderState,
    /// The whole folder is being read, not just what changed in it.
    is_whole: bool,
    /// It reaches back to here (0: to the first mail).
    since_ms: i64,
    /// The address of the next part of the list.
    next: Option<String>,
    /// Where to ask later for what has changed, once that's known.
    later: Option<String>,
    /// The mails to fetch, the newest last.
    missing: Vec<Wanted>,
    /// When a folder is read again from the beginning: the mails it had that weren't in the list
    /// yet. In the end, these are gone.
    unseen: HashSet<u32>,
    /// Microsoft had to be asked from the beginning, which should help.
    started_over: bool,
    /// Mail from this time on is news.
    news_from: i64,
    /// When the newest mail seen came.
    newest: Option<i64>,
}

impl Reading {
    fn is_done(&self) -> bool {
        self.next.is_none() && self.missing.is_empty()
    }

    /// Where it stands can be saved, for the next time: nothing else has to be remembered.
    fn can_go_on(&self) -> bool {
        self.unseen.is_empty() && self.later.is_none()
    }

    fn is_news(&self, received_ms: Option<i64>) -> bool {
        received_ms.is_none_or(|received| received >= self.news_from)
    }
}

/// What the store makes of a part of a list.
#[derive(Default)]
struct Sorted {
    /// Threads whose mails have other flags now, or left the folder.
    changed: Vec<String>,
    /// Mails known from another folder, and whether they are news.
    placed: Vec<(Stored, bool)>,
    /// Unknown ones, the newest last.
    missing: Vec<Wanted>,
    /// All that the folder has of the list.
    there: Vec<u32>,
}

/// Compares part of folder `role`'s list with what's known. `news_from`: see [`Reading`].
/// `since_ms`: mails from before that aren't kept.
fn sort(
    conn: &rusqlite::Connection,
    role: Role,
    items: &[Item],
    since_ms: i64,
    news_from: i64,
) -> rusqlite::Result<Sorted> {
    let mut sorted = Sorted::default();
    let mut gone = Vec::new();
    let mut flags = Vec::new();
    for item in items {
        if item.is_removed() {
            gone.extend(store::known_number(conn, &item.id)?);
            continue;
        }
        let now = |known: Flags| Flags {
            seen: item.is_read.unwrap_or(known.seen),
            flagged: item.is_flagged().unwrap_or(known.flagged),
        };
        if let Some(number) = store::known_number(conn, &item.id)?
            && let Some(known) = store::flags(conn, role, number)?
        {
            sorted.there.push(number);
            flags.push((number, now(known)));
            continue;
        }
        // A change to a mail that isn't kept here, or one that's still being written.
        let Some(received_ms) = item.received_ms() else {
            continue;
        };
        if item.is_draft() || received_ms < since_ms {
            continue;
        }
        let number = store::number_of(conn, &item.id)?;
        let flags = now(Flags::default());
        sorted.there.push(number);
        let known = match item.message_id() {
            Some(id) => store::place_known(conn, role, number, flags, id)?,
            None => None,
        };
        match known {
            Some(stored) => sorted.placed.push((stored, received_ms >= news_from)),
            None => sorted.missing.push(Wanted {
                id: item.id.clone(),
                number,
                flags,
                received_ms: Some(received_ms),
            }),
        }
    }
    sorted.changed = store::set_flags(conn, role, &flags)?;
    sorted
        .changed
        .extend(store::remove_places(conn, role, &gone)?);
    sorted.missing.sort_by_key(|wanted| wanted.received_ms);
    Ok(sorted)
}

impl<'a> Session<'a> {
    pub(crate) fn new(mailbox: &'a Arc<Mailbox>, graph: &'a Graph, login: &Login) -> Self {
        Self {
            mailbox,
            graph,
            days: login.days,
            next_look: Instant::now(),
            news_from: None,
        }
    }

    fn store(&self) -> &'a Store {
        &self.mailbox.store
    }

    pub(crate) async fn run(mut self, connected: &mut bool) -> Result<Never, Failure> {
        self.list_folders().await?;
        *connected = true;
        self.mailbox.is_connected().await?;
        self.store().write(store::forget_remote_ids).await?;
        tell_changes(self.mailbox, &mut self).await?;
        self.read_all().await?;
        let mut next_all = Instant::now() + READ_ALL_EVERY;
        loop {
            self.mailbox.tell_stars().await?;
            tokio::select! {
                () = tokio::time::sleep_until(self.next_look) => {
                    self.read_folder(Role::Inbox).await?;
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
                    self.list_folders().await?;
                    self.read_all().await?;
                }
            }
        }
    }

    async fn list_folders(&self) -> Result<(), Failure> {
        let folders = self.graph.folders().await?;
        if folders.name(Role::Inbox).is_none() {
            return Err(Failure::Refused("the mailbox has no inbox".to_owned()));
        }
        self.mailbox.save_folders(folders).await
    }

    // --- Reading -------------------------------------------------------------------------------

    async fn read_all(&mut self) -> Result<(), Failure> {
        let own = self.store().read(store::own_folders).await?;
        for role in [Role::Inbox, Role::Sent, Role::Archive]
            .into_iter()
            .chain(own)
        {
            self.read_folder(role).await?;
        }
        self.mailbox.forget_gone().await
    }

    /// Reads what's new in a folder, seeing to anything more urgent between steps.
    async fn read_folder(&mut self, role: Role) -> Result<(), Failure> {
        use futures_util::FutureExt;
        if role == Role::Inbox {
            self.next_look = Instant::now() + ASK_EVERY;
        }
        let Some(mut reading) = self.start(role).await? else {
            return Ok(());
        };
        if role == Role::Inbox {
            self.news_from = reading.is_whole.then_some(reading.news_from);
        }
        while !reading.is_done() {
            self.read_some(&mut reading).await?;
            let wake = &self.mailbox.wake;
            let changed = wake.changes.notified().now_or_never().is_some();
            let may_have_news = wake.inbox.notified().now_or_never().is_some();
            if changed {
                tell_changes(self.mailbox, self).await?;
            }
            if !reading.is_done() && (may_have_news || self.next_look <= Instant::now()) {
                self.look_for_news().await?;
            }
        }
        self.finish(reading).await
    }

    /// Reads the inbox while something else is being read, or the inbox itself for the first time:
    /// that takes minutes, which new mail shouldn't wait.
    async fn look_for_news(&mut self) -> Result<(), Failure> {
        self.next_look = Instant::now() + ASK_EVERY;
        let Some(mut inbox) = self.start(Role::Inbox).await? else {
            return Ok(());
        };
        if inbox.is_whole {
            // Not read to its end yet: only its newest mails.
            inbox.next = None;
            let from = *self.news_from.get_or_insert(inbox.news_from);
            inbox.news_from = from;
            let newest = self.graph.between(&inbox.id, from, None);
            let Some(page) = self.page(&mut inbox, &newest).await? else {
                return Ok(());
            };
            self.sort(&mut inbox, page).await?;
            while !inbox.missing.is_empty() {
                self.fetch(&mut inbox).await?;
            }
            return Ok(());
        }
        while !inbox.is_done() {
            self.read_some(&mut inbox).await?;
        }
        self.finish(inbox).await
    }

    /// Where to begin with a folder. `None` if the mailbox has no such folder.
    async fn start(&self, role: Role) -> Result<Option<Reading>, Failure> {
        let Some(state) = self
            .store()
            .read(move |conn| store::folder(conn, role))
            .await?
        else {
            return Ok(None);
        };
        let wanted = self.wanted();
        let newest = state.modseq.and_then(|ms| i64::try_from(ms).ok());
        // Not as far back as the user wants by now.
        let reaches_back = state.since_ms.is_some_and(|since| wanted < since - DAY_MS);
        let mut reading = Reading {
            role,
            id: state.name.clone(),
            is_whole: state.since_ms.is_none(),
            since_ms: state.since_ms.unwrap_or(wanted),
            next: None,
            later: None,
            missing: Vec::new(),
            unseen: HashSet::new(),
            started_over: false,
            // What came since the folder was last looked at, however long ago that was. Times are
            // told in whole seconds.
            news_from: newest.map_or(now_ms() / 1000 * 1000, |newest| newest + 1),
            newest,
            state,
        };
        match &reading.state.cursor {
            Some(cursor) if !reaches_back => {
                if !reading.is_whole {
                    reading.news_from = 0;
                }
                reading.next = Some(cursor.clone());
            }
            _ => self.start_over(&mut reading, wanted).await?,
        }
        Ok(Some(reading))
    }

    /// The time from which on the user wants their mail here.
    fn wanted(&self) -> i64 {
        self.days
            .map_or(0, |days| now_ms() - i64::from(days) * DAY_MS)
    }

    /// Reads a folder from its newest mail on.
    async fn start_over(&self, reading: &mut Reading, since_ms: i64) -> Result<(), Failure> {
        debug!(folder = %reading.role, "reading a mail folder from the beginning");
        let role = reading.role;
        // By when they were written, which can be a while before they came.
        let known = self
            .store()
            .read(move |conn| store::uids_since(conn, role, since_ms + DAY_MS))
            .await?;
        reading.is_whole = true;
        reading.since_ms = since_ms;
        reading.next = Some(self.graph.first_page(&reading.id, since_ms));
        reading.later = None;
        reading.missing.clear();
        reading.unseen = known.into_iter().collect();
        Ok(())
    }

    /// Goes on with a folder by a step, the newest mail first.
    async fn read_some(&self, reading: &mut Reading) -> Result<(), Failure> {
        if !reading.missing.is_empty() {
            self.fetch(reading).await?;
        } else if let Some(next) = reading.next.take() {
            let Some(mut page) = self.page(reading, &next).await? else {
                return Ok(());
            };
            reading.next = page.next.take();
            if let Some(later) = page.later.take() {
                reading.later = Some(later);
                let oldest = page.items.iter().filter_map(Item::received_ms).min();
                reading.next = self.older(reading, oldest).await?;
            }
            self.sort(reading, page).await?;
        }
        // All up to here is stored.
        if reading.missing.is_empty()
            && reading.can_go_on()
            && let Some(next) = reading.next.clone()
        {
            let (role, newest) = (reading.role, reading.newest);
            self.store()
                .write(move |conn| store::save_cursor(conn, role, &next, newest))
                .await?;
        }
        Ok(())
    }

    /// Asks for part of the folder's list. `None` if there's nothing to do with it now.
    async fn page(&self, reading: &mut Reading, url: &str) -> Result<Option<Page>, Failure> {
        match self.graph.page(url).await {
            Ok(page) => Ok(Some(page)),
            Err(Trouble::StartOver) if !reading.started_over => {
                info!(folder = %reading.role, "Microsoft forgot where reading a folder was");
                reading.started_over = true;
                reading.news_from = reading.news_from.max(reading.newest.map_or(0, |n| n + 1));
                self.start_over(reading, reading.since_ms).await?;
                Ok(None)
            }
            Err(Trouble::Gone) => {
                // Deleted: listing the folders again finds that out.
                warn!(folder = %reading.role, "a mail folder is gone");
                reading.next = None;
                reading.later = None;
                Ok(None)
            }
            Err(other) => Err(other.into()),
        }
    }

    /// The mails older than the ones Microsoft watches for changes, if a folder has that many.
    /// `oldest`: when the last of those came.
    async fn older(
        &self,
        reading: &Reading,
        oldest: Option<i64>,
    ) -> Result<Option<String>, Failure> {
        if !reading.is_whole || reading.since_ms == 0 {
            return Ok(None);
        }
        let role = reading.role;
        let known = self
            .store()
            .read(move |conn| store::known_uids(conn, role))
            .await?;
        Ok((known.len() >= MOST_WATCHED)
            .then(|| self.graph.between(&reading.id, reading.since_ms, oldest)))
    }

    /// Stores what a part of the folder's list says, and notes which mails to fetch.
    async fn sort(&self, reading: &mut Reading, page: Page) -> Result<(), Failure> {
        let (role, since_ms, news_from) = (reading.role, reading.since_ms, reading.news_from);
        let received = page.items.iter().filter_map(Item::received_ms).max();
        reading.newest = reading.newest.max(received);
        let sorted = self
            .store()
            .write(move |conn| sort(conn, role, &page.items, since_ms, news_from))
            .await?;
        self.mailbox.changed(&sorted.changed);
        self.mailbox.tell(role, sorted.placed).await?;
        for number in sorted.there {
            reading.unseen.remove(&number);
        }
        reading.missing = sorted.missing;
        Ok(())
    }

    /// Fetches the next few mails.
    async fn fetch(&self, reading: &mut Reading) -> Result<(), Failure> {
        let mut next = reading
            .missing
            .split_off(reading.missing.len().saturating_sub(BATCH));
        // Looking for new mail may have got one of them meanwhile.
        let role = reading.role;
        let numbers: Vec<u32> = next.iter().map(|wanted| wanted.number).collect();
        let here = self
            .store()
            .read(move |conn| {
                let mut here = HashSet::new();
                for number in numbers {
                    here.extend(store::flags(conn, role, number)?.map(|_| number));
                }
                Ok(here)
            })
            .await?;
        next.retain(|wanted| !here.contains(&wanted.number));
        let fetching: Vec<_> = next
            .into_iter()
            .rev()
            .map(|wanted| async move {
                let mail = self.graph.mail(&wanted.id).await;
                (wanted, mail)
            })
            .collect();
        let mails: Vec<_> = stream::iter(fetching).buffered(AT_ONCE).collect().await;
        let mut found = Vec::with_capacity(mails.len());
        // The mails that did come are kept before the connection is given up.
        let mut failure = None;
        for (wanted, mail) in mails {
            match mail {
                Ok(Some(mail)) => found.push(Found {
                    uid: wanted.number,
                    flags: wanted.flags,
                    arrived_ms: wanted.received_ms,
                    is_news: reading.is_news(wanted.received_ms),
                    mail,
                }),
                Ok(None) | Err(Trouble::Gone) => {}
                // One mail that can't be had shouldn't keep all others from coming.
                Err(Trouble::Other(Failure::Refused(reason))) => {
                    warn!("Microsoft doesn't give a mail: {reason}");
                }
                Err(other) => failure = Some(other),
            }
        }
        self.mailbox.keep(reading.role, found).await?;
        failure.map_or(Ok(()), |failure| Err(failure.into()))
    }

    async fn finish(&self, mut reading: Reading) -> Result<(), Failure> {
        let role = reading.role;
        let Some(later) = reading.later.take() else {
            return Ok(());
        };
        reading.state.cursor = Some(later);
        reading.state.modseq = reading.newest.and_then(|ms| u64::try_from(ms).ok());
        if reading.is_whole {
            reading.state.since_ms = Some(reading.since_ms);
        }
        let threads = self
            .store()
            .write(move |conn| {
                let gone: Vec<u32> = reading.unseen.into_iter().collect();
                let threads = store::remove_places(conn, role, &gone)?;
                store::save_folder(conn, role, &reading.state)?;
                Ok(threads)
            })
            .await?;
        self.mailbox.changed(&threads);
        Ok(())
    }

    // --- Telling the server --------------------------------------------------------------------

    /// The id of the folder for `role`, which is created if the mailbox has none.
    async fn folder_for(&self, role: Role) -> Result<String, Failure> {
        let named = move |conn: &rusqlite::Connection| store::folder(conn, role);
        if let Some(folder) = self.store().read(named).await? {
            return Ok(folder.name);
        }
        if role == Role::Archive {
            self.graph.create_archive().await?;
            self.list_folders().await?;
        }
        self.store()
            .read(named)
            .await?
            .map(|folder| folder.name)
            .ok_or_else(|| Failure::Refused(format!("there's no {role} folder")))
    }

    /// Moves mails to the folder for `to`, here too.
    async fn move_all(&self, places: Vec<(Role, u32)>, to: Role) -> Result<(), Failure> {
        let folder = self.folder_for(to).await?;
        let folder = folder.as_str();
        self.with_each(places, |id, place| async move {
            let id = self.graph.move_to(&id, folder).await?;
            self.store()
                .write(move |conn| {
                    let number = store::number_of(conn, &id)?;
                    store::move_place(conn, place, (to, number))
                })
                .await
                .map_err(Failure::from)?;
            Ok(())
        })
        .await
    }

    /// Does something with the mails at `places`. One that's gone needs nothing.
    async fn with_each<F>(
        &self,
        places: Vec<(Role, u32)>,
        act: impl Fn(String, (Role, u32)) -> F,
    ) -> Result<(), Failure>
    where
        F: Future<Output = Result<(), Trouble>>,
    {
        let ids = self
            .store()
            .read(move |conn| {
                let mut ids = Vec::with_capacity(places.len());
                for place in places {
                    ids.extend(store::remote_id(conn, place.1)?.map(|id| (id, place)));
                }
                Ok(ids)
            })
            .await?;
        let acts: Vec<F> = ids.into_iter().map(|(id, place)| act(id, place)).collect();
        let results: Vec<_> = stream::iter(acts).buffer_unordered(AT_ONCE).collect().await;
        // A lost connection matters more than a refusal: then the rest is tried again.
        let mut refused = None;
        for result in results {
            match result {
                Ok(()) | Err(Trouble::Gone) => {}
                Err(other) => match Failure::from(other) {
                    Failure::Refused(reason) => refused = Some(reason),
                    failure => return Err(failure),
                },
            }
        }
        refused.map_or(Ok(()), |reason| Err(Failure::Refused(reason)))
    }
}

impl Remote for Session<'_> {
    async fn tell_change(&mut self, change: Change, items: &[Pending]) -> Result<(), Failure> {
        let all = || items.iter().flat_map(|item| item.places.iter().copied());
        let graph = self.graph;
        match change {
            Change::Seen(on) => {
                self.with_each(all().collect(), |id, _| async move {
                    graph.set_read(&id, on).await
                })
                .await
            }
            Change::Flagged(on) => {
                self.with_each(all().collect(), |id, _| async move {
                    graph.set_flagged(&id, on).await
                })
                .await
            }
            Change::Inbox(false) => {
                let there = all().filter(|(role, _)| *role == Role::Inbox).collect();
                self.move_all(there, Role::Archive).await
            }
            Change::Inbox(true) => {
                // Mails that are there already have nowhere to go.
                let away = items
                    .iter()
                    .filter(|item| item.places.iter().all(|(role, _)| *role != Role::Inbox))
                    .flat_map(|item| item.places.iter().copied())
                    .filter(|(role, _)| *role == Role::Archive)
                    .collect();
                self.move_all(away, Role::Inbox).await
            }
            Change::Trash => self.move_all(all().collect(), Role::Trash).await,
        }
    }
}
