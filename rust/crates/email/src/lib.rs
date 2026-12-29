//! Email: each thread of a mailbox as a chat, read by IMAP and sent by SMTP, or both over
//! Microsoft's API (`graph.rs`).
//!
//! - [`EmailContext`] signs in and restores saved accounts ([`Backend`]).
//! - [`EmailNetwork`] is one signed-in account ([`Network`]).
//!
//! The mail itself is in a database (`store.rs`), which `sync.rs` keeps the same as the mailbox
//! and `outbox.rs` sends from; what the app shows is read from it (`view.rs`, `timeline.rs`).
//! `parse.rs`, `html.rs` and `quotes.rs` make a chat message of a mail, `outgoing.rs` a mail of a
//! chat message. Mass mail (`bulk.rs`) is low priority.
//!
//! Nothing here logs addresses, subjects or text.

mod bulk;
mod dark;
mod discover;
mod folders;
mod graph;
mod graph_sync;
mod html;
mod imap;
mod microsoft;
mod ondemand;
mod outbox;
mod outgoing;
mod parse;
mod quotes;
mod recipients;
mod settings;
mod smtp;
mod store;
mod sync;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod timeline;
mod view;

use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use async_trait::async_trait;
use estuary_base::{
    accounts::{AccountHandle, AccountRegistry, Backend},
    api::{
        email::{
            EmailAccountSettings, EmailColors, EmailOriginal, EmailPerson, EmailPreview,
            EmailProvider, EmailQuote, EmailRecipients, EmailSenders, EmailSettings,
        },
        types::{
            Account, AccountDetails, ChatAbilities, ChatChange, ChatDetails, ChatMember, ChatRole,
            ChatSummary, ConnectionState, FormattedText, GalleryKind, GalleryPage, IncomingMessage,
            MediaUpload, MemberState, NetworkKind, NotificationLevel, OwnProfile, PersonResult,
            RemovedMessage, UserInfo,
        },
    },
    error::CoreError,
    networks::{Network, NetworkSpace, NetworkSpaceView, NetworkTimeline, StarChange},
    runtime::{self, AbortOnDrop},
    search::{MessageMatch, MessageQuery},
    secrets::StoreKeys,
    util::{broadcast_stream, watch_stream},
};
use futures_util::{StreamExt, stream::BoxStream};
use tokio::sync::{broadcast::error::RecvError, watch};
use tracing::warn;

use crate::{
    folders::FolderView,
    graph::Graph,
    imap::{Imap, Role},
    microsoft::{SignedIn, Tokens},
    ondemand::OnDemand,
    outgoing::Draft,
    settings::{DEFAULT_DAYS, Login, Password},
    smtp::Smtp,
    store::{Change, MessageRow, Store, now_ms},
    sync::Mailbox,
    timeline::EmailTimeline,
    view::Viewer,
};

const DATABASE: &str = "email.db";
/// How long changes are gathered before the chat list is told: a first sync stores mails by the
/// dozen.
const CHATS_SETTLE: Duration = Duration::from_millis(300);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub use microsoft::MicrosoftSignIn;

/// What every email account needs.
pub struct EmailContext {
    pub keys: Arc<StoreKeys>,
}

/// What the user typed to add a mailbox.
pub struct SignIn {
    pub address: String,
    pub password: String,
    /// The name on the mails they send.
    pub sender_name: Option<String>,
    pub settings: EmailSettings,
}

impl EmailContext {
    /// How to reach the mailbox `address`, if that can be found out.
    pub async fn find_settings(address: &str) -> Result<Option<EmailSettings>, CoreError> {
        discover::find(address).await
    }

    /// Adds a mailbox, once both its servers accept the password.
    pub async fn sign_in(
        &self,
        registry: &Arc<AccountRegistry>,
        sign_in: SignIn,
    ) -> Result<Account, CoreError> {
        let (address, ..) = discover::valid_address(&sign_in.address)?;
        if is_here(registry, &address) {
            return Err(CoreError::invalid_argument(
                "this mailbox is in Estuary already (a new password goes into its page in Settings)",
            ));
        }
        let login = Login {
            address,
            sender_name: tidy_name(sign_in.sender_name),
            password: Password::new(&sign_in.password),
            settings: sign_in.settings,
            days: Some(DEFAULT_DAYS),
            microsoft: false,
        };
        check(&login).await?;
        self.add(registry, login, None).await
    }

    /// The settings for `address` if its mailbox is at `provider`, whatever its domain is.
    pub fn settings_at(
        provider: EmailProvider,
        address: &str,
    ) -> Result<Option<EmailSettings>, CoreError> {
        let (address, ..) = discover::valid_address(address)?;
        Ok(discover::provider_settings(provider, &address))
    }

    /// Begins signing in with Microsoft, in the browser, which returns to `redirect_uri` after.
    /// `address`: who will sign in, if that's known.
    pub fn start_microsoft(
        address: Option<&str>,
        redirect_uri: &str,
    ) -> Result<MicrosoftSignIn, CoreError> {
        let address = match address {
            Some(address) => Some(discover::valid_address(address)?.0),
            None => None,
        };
        let settings = discover::microsoft_settings(address.as_deref().unwrap_or_default());
        MicrosoftSignIn::start(settings, address.as_deref(), redirect_uri)
    }

    /// Adds the mailbox that was signed in to. `callback`: the address the browser returned to.
    pub async fn finish_microsoft(
        &self,
        registry: &Arc<AccountRegistry>,
        sign_in: &MicrosoftSignIn,
        callback: &str,
        sender_name: Option<String>,
    ) -> Result<Account, CoreError> {
        let SignedIn { person, tokens } = sign_in.finish(callback).await?;
        if is_here(registry, &person.address) {
            return Err(CoreError::invalid_argument(format!(
                "{} is in Estuary already",
                person.address
            )));
        }
        let login = Login {
            settings: EmailSettings {
                username: person.address.clone(),
                ..sign_in.settings.clone()
            },
            address: person.address,
            sender_name: tidy_name(sender_name).or(person.name),
            password: Password::new(""),
            days: Some(DEFAULT_DAYS),
            microsoft: true,
        };
        self.add(registry, login, Some(tokens)).await
    }

    async fn add(
        &self,
        registry: &Arc<AccountRegistry>,
        login: Login,
        tokens: Option<Tokens>,
    ) -> Result<Account, CoreError> {
        let new = registry.begin(NetworkKind::Email).await?;
        let handle = new.handle().clone();
        login.save(handle.dir(), &self.keys).await?;
        let graph = match tokens {
            Some(tokens) => {
                tokens.save(handle.dir(), &self.keys).await?;
                let graph = self.graph(&handle, &login, tokens)?;
                // Better said now than by an account that never connects.
                graph.folders().await?;
                Some(graph)
            }
            None => None,
        };
        let network = EmailNetwork::start(handle, self.keys.clone(), login, graph).await?;
        registry.add(new, network).await
    }

    /// The way to a Microsoft mailbox.
    fn graph(
        &self,
        account: &AccountHandle,
        login: &Login,
        tokens: Tokens,
    ) -> Result<Graph, CoreError> {
        let http = microsoft::client(&login.settings)?;
        let session = microsoft::Session::new(
            http.clone(),
            &login.settings,
            account.dir(),
            self.keys.clone(),
            tokens,
        );
        Ok(Graph::new(http, login, session)?)
    }
}

/// Several mailboxes are fine, but one twice would show every mail and notify of it twice.
fn is_here(registry: &AccountRegistry, address: &str) -> bool {
    registry.list().iter().any(|network| {
        let account = network.account();
        let account = account.borrow();
        account.network == NetworkKind::Email && account.user_id == address
    })
}

#[async_trait]
impl Backend for EmailContext {
    fn kind(&self) -> NetworkKind {
        NetworkKind::Email
    }

    async fn restore(&self, account: AccountHandle) -> Result<Arc<dyn Network>, CoreError> {
        let login = Login::load(account.dir(), &self.keys).await?;
        let graph = if login.microsoft {
            let tokens = Tokens::load(account.dir(), &self.keys).await?;
            Some(self.graph(&account, &login, tokens)?)
        } else {
            None
        };
        Ok(EmailNetwork::start(account, self.keys.clone(), login, graph).await?)
    }
}

fn tidy_name(name: Option<String>) -> Option<String> {
    name.map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|name| !name.is_empty())
}

/// Signs in to both servers, to know that everything is right before it's saved.
async fn check(login: &Login) -> Result<(), CoreError> {
    let reading = async {
        let mut imap = Imap::open(login).await?;
        let folders = imap.folders().await?;
        imap.close().await;
        Ok::<_, settings::Failure>(folders.name(Role::Inbox).is_some())
    };
    let sending = async {
        Smtp::open(login).await?.close().await;
        Ok::<_, settings::Failure>(())
    };
    let (reading, sending) = tokio::join!(reading, sending);
    if !reading? {
        return Err(CoreError::network("the mailbox has no inbox"));
    }
    sending.map_err(|failure| match failure {
        settings::Failure::SignIn(reason) => {
            CoreError::authentication(format!("The server for sending says: {reason}"))
        }
        other => CoreError::network(format!("Mail can be read but not sent: {}", other.text())),
    })
}

fn account_of(id: &str, login: &Login) -> Account {
    Account {
        id: id.to_owned(),
        network: NetworkKind::Email,
        user_id: login.address.clone(),
        display_name: login.sender_name.clone(),
        connection: ConnectionState::Connecting,
        details: AccountDetails::Email {
            provider: login.settings.provider,
            host: login.settings.incoming.host.clone(),
        },
    }
}

/// The next mail in a thread, as far as it's known before it's written.
struct NextMail {
    /// What the thread's mails are about.
    subject: String,
    answered: Option<MessageRow>,
    recipients: EmailRecipients,
}

/// A signed-in mailbox.
pub struct EmailNetwork {
    me: Weak<Self>,
    handle: AccountHandle,
    keys: Arc<StoreKeys>,
    pub(crate) mailbox: Arc<Mailbox>,
    pub(crate) on_demand: Arc<OnDemand>,
    chats: watch::Receiver<Option<Vec<ChatSummary>>>,
    spaces: watch::Receiver<Option<Vec<NetworkSpace>>>,
    tasks: Mutex<Vec<AbortOnDrop<()>>>,
}

/// Keeps the chat list and the user's folders up to date with the store.
async fn list_chats(
    mailbox: Arc<Mailbox>,
    list: watch::Sender<Option<Vec<ChatSummary>>>,
    spaces: watch::Sender<Option<Vec<NetworkSpace>>>,
) {
    let mut changes = mailbox.store.changes();
    loop {
        let viewer = mailbox.viewer.clone();
        match mailbox
            .store
            .read(move |conn| Ok((view::chats(conn, &viewer)?, folders::list(conn)?)))
            .await
        {
            Ok((chats, folders)) => {
                list.send_replace(Some(chats));
                spaces.send_if_modified(|spaces| {
                    let changed = spaces.as_ref() != Some(&folders);
                    if changed {
                        *spaces = Some(folders);
                    }
                    changed
                });
            }
            Err(e) => warn!("cannot list the threads: {e}"),
        }
        if matches!(changes.recv().await, Err(RecvError::Closed)) {
            return;
        }
        tokio::time::sleep(CHATS_SETTLE).await;
        // The list about to be loaded has everything up to here.
        changes = changes.resubscribe();
    }
}

impl EmailNetwork {
    async fn start(
        handle: AccountHandle,
        keys: Arc<StoreKeys>,
        login: Login,
        graph: Option<Graph>,
    ) -> Result<Arc<Self>, CoreError> {
        let store = Store::open(handle.dir().join(DATABASE), &login.address).await?;
        let viewer = Viewer {
            account: handle.id().clone(),
            address: login.address.clone(),
        };
        let account = account_of(handle.id(), &login);
        let mailbox = Arc::new(Mailbox::new(
            store,
            viewer,
            handle.dir().to_owned(),
            login,
            account,
            graph,
        ));
        let (list, chats) = watch::channel(None);
        let (list_spaces, spaces) = watch::channel(None);
        let tasks = vec![
            runtime::spawn_guarded(list_chats(mailbox.clone(), list, list_spaces)),
            runtime::spawn_guarded(sync::run(mailbox.clone())),
            runtime::spawn_guarded(outbox::run(mailbox.clone())),
        ];
        Ok(Arc::new_cyclic(|me| Self {
            me: me.clone(),
            handle,
            keys,
            on_demand: OnDemand::new(mailbox.clone()),
            mailbox,
            chats,
            spaces,
            tasks: Mutex::new(tasks),
        }))
    }

    fn store(&self) -> &Store {
        &self.mailbox.store
    }

    /// The user, as a sender.
    pub(crate) fn from(&self) -> EmailPerson {
        let login = self.mailbox.login.borrow();
        EmailPerson {
            address: login.address.clone(),
            name: login.sender_name.clone(),
        }
    }

    /// The thread now known as `id`.
    pub(crate) async fn thread(&self, id: &str) -> Result<String, CoreError> {
        let id = id.to_owned();
        self.store()
            .read(move |conn| store::resolve(conn, &id))
            .await?
            .ok_or_else(|| CoreError::not_found("this chat is no longer here"))
    }

    pub(crate) async fn mail(&self, event_id: &str) -> Result<MessageRow, CoreError> {
        let event_id = event_id.to_owned();
        self.store()
            .read(move |conn| view::mail_of(conn, &event_id))
            .await?
            .ok_or_else(|| CoreError::not_found("this mail is no longer here"))
    }

    async fn next_mail(
        &self,
        chat_id: &str,
        reply_to: Option<&str>,
    ) -> Result<NextMail, CoreError> {
        let thread = self.thread(chat_id).await?;
        let reply_to = match reply_to {
            Some(id) => Some(self.mail(id).await?),
            None => None,
        };
        self.store()
            .read(move |conn| {
                let (answered, recipients) = store::next_mail(conn, &thread, reply_to)?;
                Ok(NextMail {
                    subject: store::subject(conn, &thread)?,
                    answered,
                    recipients,
                })
            })
            .await
    }

    pub(crate) async fn mark_read(&self, chat_id: &str) -> Result<(), CoreError> {
        let thread = self.thread(chat_id).await?;
        let unread = self
            .store()
            .read(move |conn| store::unread(conn, &thread))
            .await?;
        self.mailbox.change(unread, Change::Seen(true)).await
    }

    async fn mails_where(
        &self,
        chat_id: &str,
        condition: &'static str,
    ) -> Result<Vec<i64>, CoreError> {
        let thread = self.thread(chat_id).await?;
        self.store()
            .read(move |conn| store::mails_where(conn, &thread, condition))
            .await
    }

    async fn summary(&self, thread: &str) -> Result<ChatSummary, CoreError> {
        let (thread, viewer) = (thread.to_owned(), self.mailbox.viewer.clone());
        self.store()
            .read(move |conn| view::chat(conn, &viewer, &thread))
            .await?
            .ok_or_else(|| CoreError::not_found("this chat is no longer here"))
    }

    /// Changes something about a thread that only this device knows.
    async fn set(&self, chat_id: &str, column: &'static str, on: bool) -> Result<(), CoreError> {
        let thread = self.thread(chat_id).await?;
        let id = thread.clone();
        self.store()
            .write(move |conn| {
                conn.execute(
                    &format!("UPDATE threads SET {column} = ?2 WHERE id = ?1"),
                    rusqlite::params![id, on],
                )
            })
            .await?;
        self.store().changed(&thread);
        Ok(())
    }

    // --- For the app ---------------------------------------------------------------------------

    pub fn settings(&self) -> EmailAccountSettings {
        let login = self.mailbox.login.borrow();
        EmailAccountSettings {
            settings: login.settings.clone(),
            sender_name: login.sender_name.clone(),
            days: login.days,
        }
    }

    /// Saves a changed sign-in; the account connects again with it.
    async fn save(&self, login: Login) -> Result<(), CoreError> {
        login.save(self.handle.dir(), &self.keys).await?;
        self.mailbox.account.send_modify(|account| {
            let connection = account.connection.clone();
            *account = account_of(&account.id, &login);
            account.connection = connection;
        });
        self.on_demand.drop_connections();
        self.mailbox.login.send_replace(Arc::new(login));
        self.mailbox.wake.outbox.notify_one();
        Ok(())
    }

    /// Changes the password, how the servers are reached, or both, if the servers accept it.
    pub async fn change_sign_in(
        &self,
        password: Option<String>,
        settings: Option<EmailSettings>,
    ) -> Result<(), CoreError> {
        let mut login = Login::clone(&self.mailbox.login.borrow());
        if login.microsoft {
            return Err(CoreError::unsupported(
                "this mailbox is reached by signing in with Microsoft",
            ));
        }
        if let Some(password) = password {
            login.password = Password::new(&password);
        }
        if let Some(settings) = settings {
            login.settings = settings;
        }
        check(&login).await?;
        self.save(login).await
    }

    /// The user signed in with Microsoft again, which it asks for now and then.
    pub async fn sign_in_again(
        &self,
        sign_in: &MicrosoftSignIn,
        callback: &str,
    ) -> Result<(), CoreError> {
        let Some(graph) = &self.mailbox.graph else {
            return Err(CoreError::unsupported("this mailbox isn't at Microsoft"));
        };
        let SignedIn { person, tokens } = sign_in.finish(callback).await?;
        let address = self.mailbox.login.borrow().address.clone();
        if person.address != address {
            return Err(CoreError::invalid_argument(format!(
                "that was {}; please sign in as {address}",
                person.address
            )));
        }
        graph.session.replace(tokens).await?;
        self.mailbox.wake.restart.notify_one();
        self.mailbox.wake.outbox.notify_one();
        Ok(())
    }

    pub async fn set_sender_name(&self, name: Option<String>) -> Result<(), CoreError> {
        let mut login = Login::clone(&self.mailbox.login.borrow());
        login.sender_name = tidy_name(name);
        self.save(login).await
    }

    /// Keeps mail of the last `days` here (`None`: all of it). Mail on the server isn't touched.
    pub async fn set_days(&self, days: Option<u32>) -> Result<(), CoreError> {
        let mut login = Login::clone(&self.mailbox.login.borrow());
        login.days = days;
        if let Some(days) = days {
            let since = now_ms() - i64::from(days) * DAY_MS;
            self.store()
                .write(move |conn| {
                    store::delete_older(conn, since)?;
                    conn.execute(
                        "UPDATE folders SET since_ms = ?1 WHERE since_ms < ?1",
                        [since],
                    )?;
                    Ok(())
                })
                .await?;
            self.store().changed("");
        }
        // Where reading a folder for the first time was goes on from the old range.
        self.store()
            .write(|conn| {
                conn.execute(
                    "UPDATE folders SET cursor = NULL WHERE since_ms IS NULL",
                    [],
                )
            })
            .await?;
        // Reads further back, if that's what changed.
        self.save(login).await
    }

    /// Who the next mail in a chat goes to; `reply_to`: if it answers that mail.
    pub async fn recipients(
        &self,
        chat_id: &str,
        reply_to: Option<&str>,
    ) -> Result<EmailRecipients, CoreError> {
        Ok(self.next_mail(chat_id, reply_to).await?.recipients)
    }

    /// Chooses who the next mail in a chat goes to; `None`: everyone on the latest one again.
    pub async fn set_recipients(
        &self,
        chat_id: &str,
        recipients: Option<EmailRecipients>,
    ) -> Result<(), CoreError> {
        let thread = self.thread(chat_id).await?;
        let recipients = recipients.map(valid_recipients).transpose()?;
        let id = thread.clone();
        self.store()
            .write(move |conn| store::set_recipients(conn, &id, recipients.as_ref()))
            .await?;
        self.store().changed(&thread);
        Ok(())
    }

    /// The mail that sending `text` would make. `reply_to`: the mail it answers, if it's not the
    /// latest.
    pub async fn preview(
        &self,
        chat_id: &str,
        text: FormattedText,
        reply_to: Option<&str>,
    ) -> Result<EmailPreview, CoreError> {
        let next = self.next_mail(chat_id, reply_to).await?;
        let (text, html) = outgoing::typed(text);
        let text = text.trim_end().to_owned();
        let quote = outgoing::quoted(&text, next.answered.as_ref()).map(|row| EmailQuote {
            from: row.from.clone(),
            timestamp_ms: view::millis(row.timestamp_ms),
            text: row.text.clone(),
        });
        Ok(EmailPreview {
            from: self.from(),
            recipients: next.recipients,
            subject: outgoing::subject(&next.subject, next.answered.is_some()),
            html: html.and_then(|html| html::shown(&html, true).html),
            text,
            reply_to: next.answered.map(|row| row.message_id),
            quote,
        })
    }

    /// Writes a mail in a chat and has it sent, the way [`Self::preview`] showed it: to
    /// `recipients`, as an answer to `reply_to` (`None`: to nothing).
    pub async fn send(
        &self,
        chat_id: &str,
        text: FormattedText,
        uploads: Vec<MediaUpload>,
        recipients: EmailRecipients,
        reply_to: Option<String>,
    ) -> Result<(), CoreError> {
        let recipients = valid_recipients(recipients)?;
        let answered = match reply_to {
            Some(id) => Some(self.mail(&id).await?),
            None => None,
        };
        let thread = self.thread(chat_id).await?;
        let id = thread.clone();
        let subject = self
            .store()
            .read(move |conn| store::subject(conn, &id))
            .await?;
        let files = outgoing::read_files(&uploads).await?;
        let (text, html) = outgoing::typed(text);
        let from = self.from();
        let written = sync::parsed(move || {
            outgoing::write(Draft {
                from,
                recipients: &recipients,
                subject: &subject,
                text,
                html,
                answered: answered.as_ref(),
                files,
            })
        })
        .await??;
        outbox::put(&self.mailbox, thread, written).await.map(drop)
    }

    /// Who a reaction to a mail goes to.
    pub async fn reaction_recipients(&self, event_id: &str) -> Result<EmailRecipients, CoreError> {
        let mail = self.mail(event_id).await?;
        self.store()
            .read(move |conn| store::everyone_on(conn, &mail))
            .await
    }

    /// Reacts to a mail. That's a mail of its own, so it can't be taken back.
    pub async fn react(&self, event_id: &str, emoji: &str) -> Result<(), CoreError> {
        /// Gmail shows no more of one person's.
        const MAX_REACTIONS: usize = 20;
        let emoji = parse::one_emoji(emoji)
            .ok_or_else(|| CoreError::invalid_argument("an email takes one emoji"))?;
        let mail = self.mail(event_id).await?;
        let row = mail.clone();
        let (own, reactions, subject, recipients) = self
            .store()
            .read(move |conn| {
                Ok((
                    store::own_addresses(conn)?,
                    store::own_reactions(conn, &row.message_id)?,
                    store::subject(conn, &row.thread)?,
                    store::everyone_on(conn, &row)?,
                ))
            })
            .await?;
        if !view::can_react(&mail, &own) {
            return Err(CoreError::unsupported("this mail takes no reactions"));
        }
        if reactions.iter().any(|reaction| reaction == emoji) {
            return Err(CoreError::invalid_argument(
                "you reacted with this already, and a reaction to a mail can't be taken back",
            ));
        }
        if reactions.len() >= MAX_REACTIONS {
            return Err(CoreError::invalid_argument(
                "a mail takes no more reactions than this from one person",
            ));
        }
        let from = self.from();
        let thread = mail.thread.clone();
        let written =
            sync::parsed(move || outgoing::react(&from, &recipients, &subject, &mail, emoji))
                .await??;
        outbox::put(&self.mailbox, thread, written).await.map(drop)
    }

    /// Opens a chat for a new mail. Nothing is sent until the user writes in it.
    pub async fn start_mail(
        &self,
        recipients: EmailRecipients,
        subject: &str,
    ) -> Result<ChatSummary, CoreError> {
        let recipients = valid_recipients(recipients)?;
        if recipients::everyone(&recipients).next().is_none() {
            return Err(CoreError::invalid_argument(
                "say who the mail goes to first",
            ));
        }
        let subject = subject.split_whitespace().collect::<Vec<_>>().join(" ");
        let thread = self
            .store()
            .write(move |conn| store::start_thread(conn, &recipients, &subject))
            .await?;
        self.store().changed(&thread);
        self.summary(&thread).await
    }

    /// Who wrote in a chat, and whether their mail is low priority.
    pub async fn senders(&self, chat_id: &str) -> Result<EmailSenders, CoreError> {
        let thread = self.thread(chat_id).await?;
        let chat = self.mailbox.viewer.chat(&thread);
        let (people, is_low_priority) = self
            .store()
            .read(move |conn| {
                Ok((
                    view::senders(conn, &thread)?,
                    store::is_bulk(conn, &thread)?,
                ))
            })
            .await?;
        Ok(EmailSenders {
            chat,
            people,
            is_low_priority,
        })
    }

    /// Makes all mail from these senders low priority, or not, now and later.
    pub async fn move_senders(&self, addresses: Vec<String>, low: bool) -> Result<(), CoreError> {
        self.store()
            .write(move |conn| {
                for address in &addresses {
                    store::choose_sender(conn, &address.trim().to_lowercase(), low)?;
                }
                Ok(())
            })
            .await?;
        self.store().changed("");
        Ok(())
    }

    /// A mail as it was sent; `pictures`: with those on the internet; `dark`: in these colours.
    pub async fn original(
        &self,
        event_id: &str,
        pictures: bool,
        dark: Option<EmailColors>,
    ) -> Result<EmailOriginal, CoreError> {
        self.on_demand.original(event_id, pictures, dark).await
    }

    /// Moves a mail to the bin, with the reactions to it.
    pub(crate) async fn trash_mail(&self, event_id: &str) -> Result<(), CoreError> {
        let mail = self.mail(event_id).await?.id;
        let mails = self
            .store()
            .read(move |conn| store::with_reactions(conn, mail))
            .await?;
        self.trash(mails).await
    }

    /// Moves mails to the bin; those not sent yet are just gone.
    async fn trash(&self, mails: Vec<i64>) -> Result<(), CoreError> {
        let sent = self
            .store()
            .write(move |conn| {
                let mut sent = Vec::new();
                for mail in mails {
                    if !store::discard(conn, mail)? {
                        sent.push(mail);
                    }
                }
                Ok(sent)
            })
            .await?;
        self.store().changed("");
        self.mailbox.change(sent, Change::Trash).await
    }
}

fn valid_recipients(recipients: EmailRecipients) -> Result<EmailRecipients, CoreError> {
    let mut seen = std::collections::HashSet::new();
    let mut valid = |people: Vec<EmailPerson>| {
        let mut kept = Vec::with_capacity(people.len());
        for person in people {
            let (address, ..) = discover::valid_address(&person.address)?;
            // What can't be sent to is better said now than when sending.
            outgoing::address(&address)?;
            if seen.insert(address.clone()) {
                kept.push(EmailPerson {
                    address,
                    name: tidy_name(person.name),
                });
            }
        }
        Ok::<_, CoreError>(kept)
    };
    Ok(EmailRecipients {
        to: valid(recipients.to)?,
        cc: valid(recipients.cc)?,
        bcc: valid(recipients.bcc)?,
        is_custom: true,
    })
}

#[async_trait]
impl Network for EmailNetwork {
    fn id(&self) -> &Arc<str> {
        self.handle.id()
    }

    fn kind(&self) -> NetworkKind {
        NetworkKind::Email
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn account(&self) -> watch::Receiver<Account> {
        self.mailbox.account.subscribe()
    }

    /// The server keeps no session: forgetting the password is all there is to do.
    async fn sign_out(&self) {
        self.shutdown().await;
    }

    async fn shutdown(&self) {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.on_demand.drop_connections();
    }

    fn chats(&self) -> BoxStream<'static, Vec<ChatSummary>> {
        watch_stream(self.chats.clone())
            .filter_map(|chats| async move { chats })
            .boxed()
    }

    /// The user's own folders (Gmail: labels).
    fn spaces(&self) -> BoxStream<'static, Vec<NetworkSpace>> {
        watch_stream(self.spaces.clone())
            .filter_map(|spaces| async move { spaces })
            .boxed()
    }

    async fn open_space(&self, space_id: &str) -> Result<Arc<dyn NetworkSpaceView>, CoreError> {
        Ok(Arc::new(FolderView::new(
            self.mailbox.viewer.clone(),
            space_id,
            self.spaces.clone(),
            self.chats.clone(),
        )))
    }

    async fn load_media(&self, source: &str) -> Result<Vec<u8>, CoreError> {
        self.on_demand.file(source).await
    }

    async fn chat_details(&self, chat_id: &str) -> Result<ChatDetails, CoreError> {
        let thread = self.thread(chat_id).await?;
        let summary = self.summary(&thread).await?;
        let id = thread.clone();
        let (people, first) = self
            .store()
            .read(move |conn| Ok((view::people(conn, &id)?, view::first_ms(conn, &id)?)))
            .await?;
        Ok(ChatDetails {
            chat: summary.chat,
            name: summary.name,
            topic: None,
            avatar_url: None,
            is_direct: summary.is_direct,
            is_space: false,
            is_encrypted: false,
            member_count: people.len() as u64 + 1,
            own_role: ChatRole::Member,
            own_level: 0,
            can: ChatAbilities {
                send: true,
                ..ChatAbilities::default()
            },
            notifications: if summary.is_muted {
                NotificationLevel::Mute
            } else {
                NotificationLevel::All
            },
            peer_id: match people.as_slice() {
                [one] => Some(one.address.clone()),
                _ => None,
            },
            peer_blocked: None,
            created_ms: first,
            room_version: None,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            join_rule: None,
            history_visibility: None,
            guest_access: None,
            in_directory: None,
            power_levels: None,
            server_acl: None,
            only_admins_send: None,
            only_admins_edit_info: None,
            only_admins_add: None,
            approval_required: None,
            disappearing_seconds: None,
            muted_until_ms: None,
            admin_reports: None,
            restrict_forwarded: None,
            history_for_new_members: None,
            only_admins_share_link: None,
            has_own_avatar: false,
            has_left: false,
            answers_in_threads: false,
        })
    }

    async fn chat_members(&self, chat_id: &str) -> Result<Vec<ChatMember>, CoreError> {
        let thread = self.thread(chat_id).await?;
        let people = self
            .store()
            .read(move |conn| view::people(conn, &thread))
            .await?;
        let member = |person: &EmailPerson, is_own| ChatMember {
            user_id: person.address.clone(),
            name: view::person_name(person).to_owned(),
            avatar_url: None,
            role: ChatRole::Member,
            level: 0,
            state: MemberState::Joined,
            label: None,
            is_own,
        };
        Ok(std::iter::once(member(&self.from(), true))
            .chain(people.iter().map(|person| member(person, false)))
            .collect())
    }

    async fn change_chat(&self, chat_id: &str, change: ChatChange) -> Result<(), CoreError> {
        match change {
            ChatChange::Notifications { level } => {
                self.set_muted(chat_id, level == NotificationLevel::Mute)
                    .await
            }
            ChatChange::MuteUntil { .. } => self.set_muted(chat_id, true).await,
            _ => Err(CoreError::unsupported("this can't be changed in an email")),
        }
    }

    async fn user_info(&self, _chat_id: &str, user_id: &str) -> Result<UserInfo, CoreError> {
        let address = user_id.to_lowercase();
        let own = self.from();
        let name = if address == own.address {
            own.name
        } else {
            let address = address.clone();
            self.store()
                .read(move |conn| store::name_of(conn, &address))
                .await?
        };
        Ok(UserInfo {
            user_id: address,
            name,
            avatar_url: None,
            about: None,
            phone: None,
            username: None,
            role: None,
            level: None,
            is_blocked: None,
            business: None,
            is_contact: false,
        })
    }

    async fn set_marked_unread(&self, chat_id: &str, unread: bool) -> Result<(), CoreError> {
        if !unread {
            return self.mark_read(chat_id).await;
        }
        let received = self
            .mails_where(chat_id, "NOT from_me AND NOT is_reaction")
            .await?;
        let latest = received.last().copied().into_iter().collect();
        self.mailbox.change(latest, Change::Seen(false)).await
    }

    async fn mark_chat_read(&self, chat_id: &str) -> Result<(), CoreError> {
        self.mark_read(chat_id).await
    }

    async fn star(&self, _chat_id: &str, event_id: &str, starred: bool) -> Result<(), CoreError> {
        let mail = self.mail(event_id).await?.id;
        let threads = self
            .store()
            .write(move |conn| {
                let threads = store::change(conn, &[mail], Change::Flagged(starred))?;
                // The app knows: it asked.
                view::stars_told(conn, &[mail])?;
                Ok(threads)
            })
            .await?;
        for thread in threads {
            self.store().changed(&thread);
        }
        self.mailbox.wake.changes.notify_one();
        Ok(())
    }

    async fn delete_for_me(&self, _chat_id: &str, event_id: &str) -> Result<bool, CoreError> {
        self.trash_mail(event_id).await?;
        Ok(true)
    }

    fn star_changes(&self) -> BoxStream<'static, StarChange> {
        broadcast_stream(self.mailbox.stars.subscribe())
    }

    async fn clear_chat(&self, chat_id: &str, _delete_chat: bool) -> Result<(), CoreError> {
        let thread = self.thread(chat_id).await?;
        let mails = self.mails_where(&thread, "1").await?;
        // A mail that was only begun goes as well.
        self.store()
            .write(move |conn| store::set_recipients(conn, &thread, None))
            .await?;
        self.trash(mails).await?;
        self.store()
            .write(|conn| store::delete_empty_threads(conn, 0))
            .await?;
        self.store().changed("");
        Ok(())
    }

    async fn media_sources(&self) -> Vec<(String, String)> {
        self.store().read(view::sources).await.unwrap_or_default()
    }

    async fn gallery(
        &self,
        chat_id: &str,
        kind: GalleryKind,
        from: Option<String>,
        limit: u32,
    ) -> Result<GalleryPage, CoreError> {
        let thread = self.thread(chat_id).await?;
        self.store()
            .read(move |conn| view::gallery(conn, &thread, kind, from.as_deref(), limit))
            .await
    }

    async fn own_profile(&self) -> Result<OwnProfile, CoreError> {
        Ok(OwnProfile {
            name: self.from().name,
            avatar_url: None,
            about: None,
            name_known: true,
            about_known: true,
            username: None,
            username_key: None,
        })
    }

    async fn set_own_profile(
        &self,
        name: Option<String>,
        avatar: Option<String>,
        about: Option<String>,
    ) -> Result<(), CoreError> {
        if avatar.is_some() || about.is_some() {
            return Err(CoreError::unsupported("email has only a name"));
        }
        self.set_sender_name(name).await
    }

    async fn is_muted(&self, chat_id: &str) -> Result<bool, CoreError> {
        let thread = self.thread(chat_id).await?;
        Ok(self.summary(&thread).await?.is_muted)
    }

    async fn set_muted(&self, chat_id: &str, muted: bool) -> Result<(), CoreError> {
        self.set(chat_id, "is_muted", muted).await
    }

    fn incoming(&self) -> BoxStream<'static, IncomingMessage> {
        broadcast_stream(self.mailbox.incoming.subscribe())
    }

    fn removed_messages(&self) -> BoxStream<'static, RemovedMessage> {
        broadcast_stream(self.mailbox.removed.subscribe())
    }

    async fn common_chats(&self, user_id: &str) -> Result<Vec<String>, CoreError> {
        let address = user_id.to_owned();
        self.store()
            .read(move |conn| view::chats_with(conn, &address))
            .await
    }

    async fn reconnect(&self) {
        self.on_demand.drop_connections();
        self.mailbox.wake.restart.notify_one();
    }

    async fn search_messages(&self, query: &MessageQuery) -> Result<Vec<MessageMatch>, CoreError> {
        let query = query.clone();
        self.store()
            .read(move |conn| view::search(conn, &query))
            .await
    }

    async fn open_timeline(&self, chat_id: &str) -> Result<Arc<dyn NetworkTimeline>, CoreError> {
        let thread = self.thread(chat_id).await?;
        Ok(EmailTimeline::open(self.me.clone(), thread))
    }

    /// `address`: an email address, or a `mailto:` link.
    async fn start_chat(&self, address: &str) -> Result<ChatSummary, CoreError> {
        let link = discover::mail_link(address)?;
        self.start_mail(link.recipients, &link.subject).await
    }

    async fn respond_to_invite(&self, _chat_id: &str, _accept: bool) -> Result<(), CoreError> {
        Err(CoreError::unsupported("email has no invitations"))
    }

    async fn set_favourite(&self, chat_id: &str, favourite: bool) -> Result<(), CoreError> {
        self.set(chat_id, "is_favourite", favourite).await
    }

    /// Archives the thread, or puts it back in the inbox, on the server too. Mass mail is low
    /// priority in the inbox as well, and so is mail in a folder of the user's own: turned off,
    /// this thread isn't any more, and its mail stays in that folder.
    async fn set_low_priority(&self, chat_id: &str, low: bool) -> Result<(), CoreError> {
        let thread = self.thread(chat_id).await?;
        let changed = thread.clone();
        self.store()
            .write(move |conn| store::keep_in_chats(conn, &thread, !low))
            .await?;
        self.store().changed(&changed);
        let mails = if low {
            self.mails_where(chat_id, "in_inbox").await?
        } else {
            self.mails_where(chat_id, "NOT in_inbox AND NOT is_filed AND NOT from_me")
                .await?
        };
        self.mailbox.change(mails, Change::Inbox(!low)).await
    }

    async fn search_people(&self, query: &str) -> Result<Vec<PersonResult>, CoreError> {
        const LIMIT: u32 = 20;
        let (query, viewer) = (query.to_owned(), self.mailbox.viewer.clone());
        self.store()
            .read(move |conn| view::search_people(conn, &viewer, &query, LIMIT))
            .await
    }
}
