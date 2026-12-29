//! One email thread as a chat, read from the store: a window of the newest mails that grows
//! backwards, rebuilt and compared with what the app has whenever the thread changes.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use async_trait::async_trait;
use estuary_base::{
    api::{
        chat_info::MessageInfo,
        types::{
            EditVersion, FormattedText, ForwardSource, MediaUpload, Member, Mention, PinnedMessage,
            TimelineDiff, TimelineItem,
        },
    },
    error::CoreError,
    networks::{NetworkTimeline, diff::diff_items},
    runtime,
};
use futures_util::{StreamExt, stream::BoxStream};
use tokio::{
    sync::{
        broadcast::{
            self,
            error::{RecvError, TryRecvError},
        },
        mpsc, watch,
    },
    time::Instant,
};
use tracing::{debug, warn};

use crate::{
    EmailNetwork, store,
    view::{self, BEGINNING, Place},
};

/// Mails shown when a chat opens.
const INITIAL_MAILS: usize = 30;
/// How long changes are gathered after the window was loaded, before it's loaded again.
const SETTLE: Duration = Duration::from_millis(100);

pub(crate) struct EmailTimeline {
    network: Weak<EmailNetwork>,
    thread: String,
    /// Where the window starts; `None` before anything was loaded.
    start: Arc<Mutex<Option<Place>>>,
    /// Bumped when the window grows, so subscribers rebuild.
    reload: watch::Sender<u64>,
    /// Older mails looked for on the server already.
    tried: Mutex<HashSet<String>>,
}

fn impossible() -> CoreError {
    CoreError::unsupported("that isn't possible in an email")
}

/// Everything sent is a mail that can't be taken back: the user sees it first, and then it's sent
/// with `EmailNetwork::send` or `react`. None of the usual ways do that.
fn unseen() -> CoreError {
    CoreError::unsupported("a mail is only sent once you have seen it")
}

/// Waits for a reason to load the window again after it was at `loaded`: the thread changed, or
/// the window grew. `false`: there won't be any more.
async fn next_change(
    changes: &mut broadcast::Receiver<Arc<str>>,
    reload: &mut watch::Receiver<u64>,
    loaded: Instant,
    thread: &str,
) -> bool {
    let mut due = false;
    loop {
        tokio::select! {
            biased;
            changed = reload.changed() => {
                if changed.is_err() {
                    return false;
                }
                break;
            }
            () = tokio::time::sleep_until(loaded + SETTLE), if due => break,
            change = changes.recv() => match change {
                Ok(changed) => due |= changed.is_empty() || *changed == *thread,
                Err(RecvError::Lagged(_)) => due = true,
                Err(RecvError::Closed) => return false,
            },
        }
    }
    // The load about to happen shows what is queued by now.
    while !matches!(
        changes.try_recv(),
        Err(TryRecvError::Empty | TryRecvError::Closed)
    ) {}
    true
}

impl EmailTimeline {
    pub(crate) fn open(network: Weak<EmailNetwork>, thread: String) -> Arc<Self> {
        Arc::new(Self {
            network,
            thread,
            start: Arc::default(),
            reload: watch::channel(0).0,
            tried: Mutex::default(),
        })
    }

    fn network(&self) -> Result<Arc<EmailNetwork>, CoreError> {
        self.network
            .upgrade()
            .ok_or_else(|| CoreError::not_signed_in("this email account was removed"))
    }

    fn local_id(id: &str) -> Result<i64, CoreError> {
        id.parse()
            .map_err(|_| CoreError::invalid_argument("not a mail that waits to be sent"))
    }
}

#[async_trait]
impl NetworkTimeline for EmailTimeline {
    async fn subscribe(&self) -> BoxStream<'static, Vec<TimelineDiff>> {
        let (tx, rx) = mpsc::channel(16);
        let Ok(network) = self.network() else {
            return futures_util::stream::empty().boxed();
        };
        let store = network.mailbox.store.clone();
        drop(network);
        let (mut thread, start) = (self.thread.clone(), self.start.clone());
        let mut reload = self.reload.subscribe();
        let task = runtime::spawn_guarded(async move {
            let mut changes = store.changes();
            let mut items: Option<Vec<TimelineItem>> = None;
            loop {
                let (id, from) = (
                    thread.clone(),
                    *start.lock().unwrap_or_else(PoisonError::into_inner),
                );
                let loaded = store
                    .read(move |conn| {
                        // It may have turned out to be the same as another thread meanwhile.
                        let id = store::resolve(conn, &id)?.unwrap_or(id);
                        let from = match from {
                            Some(from) => from,
                            None => view::window_start(conn, &id, None, INITIAL_MAILS)?,
                        };
                        let rows = view::since(conn, &id, from)?;
                        let around = view::around(conn, &id, &rows)?;
                        Ok((id, from, view::items(&rows, &around, from == BEGINNING)))
                    })
                    .await;
                match loaded {
                    Ok((id, from, new_items)) => {
                        thread = id;
                        start
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .get_or_insert(from);
                        let diffs = match &items {
                            None => vec![TimelineDiff::Reset {
                                items: new_items.clone(),
                            }],
                            Some(items) => diff_items(items, &new_items),
                        };
                        items = Some(new_items);
                        if !diffs.is_empty() && tx.send(diffs).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => warn!("cannot load a thread: {e}"),
                }
                if !next_change(&mut changes, &mut reload, Instant::now(), &thread).await {
                    return;
                }
            }
        });
        // The stream owns the task: dropping it (the app closed the chat) stops it.
        futures_util::stream::unfold((rx, task), |(mut rx, task)| async move {
            rx.recv().await.map(|diffs| (diffs, (rx, task)))
        })
        .boxed()
    }

    async fn paginate_backwards(&self, count: u16) -> Result<bool, CoreError> {
        let network = self.network()?;
        let start = *self.start.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(start) = start else {
            // Nothing is shown yet.
            return Ok(false);
        };
        let thread = network.thread(&self.thread).await?;
        if start == BEGINNING {
            // Everything here is shown: the server may have what's older.
            if let Err(e) = network.on_demand.older(&thread, &self.tried).await {
                debug!("cannot look for older mails: {e}");
            }
            return Ok(true);
        }
        let grown = network
            .mailbox
            .store
            .read(move |conn| view::window_start(conn, &thread, Some(start), usize::from(count)))
            .await?;
        *self.start.lock().unwrap_or_else(PoisonError::into_inner) = Some(grown);
        self.reload.send_modify(|n| *n = n.wrapping_add(1));
        Ok(false)
    }

    async fn send_text(&self, _body: String, _mentions: Vec<Mention>) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn send_reply(
        &self,
        _body: String,
        _in_reply_to: &str,
        _mentions: Vec<Mention>,
    ) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn send_formatted(
        &self,
        _text: FormattedText,
        _in_reply_to: Option<&str>,
        _mentions: Vec<Mention>,
    ) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn send_media(&self, _upload: MediaUpload) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn send_forward(
        &self,
        _text: String,
        _html: Option<String>,
        _forwarded: bool,
        _source: Option<ForwardSource>,
    ) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn retry_send(&self, local_id: &str) -> Result<(), CoreError> {
        let (network, message) = (self.network()?, Self::local_id(local_id)?);
        network
            .mailbox
            .store
            .write(move |conn| store::retry(conn, message))
            .await?;
        network.mailbox.store.changed(&self.thread);
        network.mailbox.wake.outbox.notify_one();
        Ok(())
    }

    async fn discard_send(&self, local_id: &str) -> Result<(), CoreError> {
        let (network, message) = (self.network()?, Self::local_id(local_id)?);
        network
            .mailbox
            .store
            .write(move |conn| store::discard(conn, message))
            .await?;
        network.mailbox.store.changed(&self.thread);
        Ok(())
    }

    async fn pin(&self, _event_id: &str, _pinned: bool) -> Result<(), CoreError> {
        Err(impossible())
    }

    async fn pinned(&self) -> Result<Vec<PinnedMessage>, CoreError> {
        Ok(Vec::new())
    }

    async fn event_source(&self, event_id: &str) -> Result<String, CoreError> {
        self.network()?.on_demand.source(event_id).await
    }

    async fn edit_history(&self, _event_id: &str) -> Result<Vec<EditVersion>, CoreError> {
        Ok(Vec::new())
    }

    async fn members(&self, query: &str, limit: usize) -> Result<Vec<Member>, CoreError> {
        let network = self.network()?;
        let thread = network.thread(&self.thread).await?;
        let people = network
            .mailbox
            .store
            .read(move |conn| view::people(conn, &thread))
            .await?;
        let query = estuary_base::search::fold(query);
        Ok(people
            .into_iter()
            .filter(|person| {
                estuary_base::search::fold(view::person_name(person)).contains(&query)
                    || person.address.contains(&query)
            })
            .take(limit)
            .map(|person| Member {
                name: view::person_name(&person).to_owned(),
                user_id: person.address,
                avatar_url: None,
            })
            .collect())
    }

    async fn mark_as_read(&self) -> Result<(), CoreError> {
        self.network()?.mark_read(&self.thread).await
    }

    async fn vote(&self, _poll_id: &str, _answers: Vec<String>) -> Result<(), CoreError> {
        Err(impossible())
    }

    async fn send_poll(
        &self,
        _question: String,
        _answers: Vec<String>,
        _max_selections: u32,
        _disclosed: bool,
        _allow_add_answers: bool,
        _ends_at_ms: Option<u64>,
        _anonymous: bool,
        _correct_answer: Option<String>,
    ) -> Result<(), CoreError> {
        Err(impossible())
    }

    async fn message_info(&self, event_id: &str) -> Result<MessageInfo, CoreError> {
        let row = self.network()?.mail(event_id).await?;
        Ok(MessageInfo {
            opened_by: None,
            sent_ms: u64::try_from(row.timestamp_ms).unwrap_or(0),
            edited_ms: None,
            read_by: Vec::new(),
            delivered_to: Vec::new(),
            tracks_delivery: false,
            history_shared_by: None,
        })
    }

    async fn toggle_reaction(&self, _event_id: &str, _key: &str) -> Result<(), CoreError> {
        Err(unseen())
    }

    async fn edit(
        &self,
        _event_id: &str,
        _body: String,
        _mentions: Vec<Mention>,
    ) -> Result<(), CoreError> {
        Err(CoreError::unsupported(
            "a mail can't be changed once it's sent",
        ))
    }

    /// Moves it to the bin: nobody else's copy can be deleted.
    async fn delete(&self, event_id: &str, _reason: Option<&str>) -> Result<(), CoreError> {
        self.network()?.trash_mail(event_id).await
    }

    async fn set_typing(&self, _typing: bool) -> Result<(), CoreError> {
        Ok(())
    }

    fn typing(&self) -> BoxStream<'static, Vec<String>> {
        futures_util::stream::empty().boxed()
    }
}
