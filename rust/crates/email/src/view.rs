//! What the app shows of the stored mail: the chat list's rows, a chat's messages, its files and
//! people, and what a search finds.
//!
//! A mail is one message in its chat, followed by one for each file it came with. The first of
//! them has the mail's Message-ID as its event id, the others that and the file's section
//! ("id#2.1").

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use chrono::{Local, TimeZone};
use estuary_base::{
    api::{
        email::{EmailInfo, EmailPerson},
        types::{
            ChatPreview, ChatRef, ChatSummary, EventContent, GalleryItem, GalleryKind, GalleryPage,
            IncomingMessage, MediaInfo, MediaKind, MessageBody, MessageKind, NetworkKind,
            PersonResult, ReactionGroup, Reactor, ReplyPreview, SendState, StarredMessage,
            TimelineEvent, TimelineItem, TimelineItemContent,
        },
    },
    networks::StarChange,
    search::{self, MessageMatch, MessageQuery},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{
    bulk, html, outgoing,
    parse::{self, Attachment},
    recipients::Own,
    store::{self, MESSAGE_COLUMNS, MessageRow, State, message_row},
};

/// How much of a mail the chat list and quotes show.
const PREVIEW_BYTES: usize = 300;

/// Whose mail it is.
#[derive(Debug, Clone)]
pub(crate) struct Viewer {
    pub(crate) account: Arc<str>,
    pub(crate) address: String,
}

impl Viewer {
    pub(crate) fn chat(&self, thread: &str) -> ChatRef {
        ChatRef {
            account_id: self.account.to_string(),
            network: NetworkKind::Email,
            id: thread.to_owned(),
        }
    }
}

pub(crate) fn millis(ms: i64) -> u64 {
    u64::try_from(ms).unwrap_or(0)
}

pub(crate) fn person_name(person: &EmailPerson) -> &str {
    person.name.as_deref().unwrap_or(&person.address)
}

/// What a chat is called: its subject, else who's in it.
fn chat_name(subject: &str, people: &[EmailPerson], viewer: &Viewer) -> String {
    if !subject.is_empty() {
        return subject.to_owned();
    }
    match people {
        [] => viewer.address.clone(),
        [one] => person_name(one).to_owned(),
        many => {
            let names: Vec<&str> = many.iter().take(3).map(person_name).collect();
            let more = if many.len() > names.len() {
                ", …"
            } else {
                ""
            };
            format!("{}{more}", names.join(", "))
        }
    }
}

// --- What a mail says --------------------------------------------------------------------------

/// Names one file of one mail, for `load_media`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileRef {
    pub(crate) mail: String,
    pub(crate) section: String,
}

fn source(message_id: &str, file: &Attachment) -> String {
    store::to_json(&FileRef {
        mail: message_id.to_owned(),
        section: file.section.clone(),
    })
}

fn file_body(message_id: &str, file: &Attachment) -> MessageBody {
    MessageBody::Media {
        kind: file.kind(),
        caption: String::new(),
        caption_html: None,
        media: Some(MediaInfo {
            source: source(message_id, file),
            thumbnail: None,
            mimetype: Some(file.mimetype.clone()),
            filename: Some(file.name.clone()),
            size: Some(file.size),
            width: None,
            height: None,
            duration_ms: None,
            is_voice: false,
            waveform: Vec::new(),
            is_round: false,
            is_gif: false,
            view_once: false,
        }),
    }
}

/// The first of a mail's messages.
pub(crate) fn first_body(row: &MessageRow) -> MessageBody {
    match row.attachments.first() {
        Some(file) if row.text.is_empty() => file_body(&row.message_id, file),
        None if row.text.is_empty() => MessageBody::Notice {
            text: "This mail has no text".to_owned(),
            html: None,
        },
        _ => MessageBody::Text {
            text: row.text.clone(),
            html: row.html.clone(),
        },
    }
}

/// [`first_body`] on one line, for a list.
fn short_body(row: &MessageRow) -> MessageBody {
    match first_body(row) {
        MessageBody::Text { text, .. } => MessageBody::Text {
            text: one_line(&text),
            html: None,
        },
        other => other,
    }
}

fn one_line(text: &str) -> String {
    let mut line = String::with_capacity(PREVIEW_BYTES + 32);
    for word in text.split_whitespace() {
        if line.len() > PREVIEW_BYTES {
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    html::truncate(&mut line, PREVIEW_BYTES);
    line
}

fn event_ids(row: &MessageRow) -> impl Iterator<Item = (Option<&Attachment>, String)> {
    let text = (!row.text.is_empty() || row.attachments.is_empty()).then_some(None);
    text.into_iter()
        .chain(row.attachments.iter().map(Some))
        .enumerate()
        .map(|(i, file)| {
            let id = match file {
                Some(file) if i > 0 => format!("{}#{}", row.message_id, file.section),
                _ => row.message_id.clone(),
            };
            (file, id)
        })
}

/// The mail an event id is about, whichever of its messages it names.
pub(crate) fn mail_of(conn: &Connection, event_id: &str) -> rusqlite::Result<Option<MessageRow>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.message_id = ?1"
    ))?;
    let found = stmt.query_row([event_id], message_row).optional()?;
    match (found, event_id.rsplit_once('#')) {
        (None, Some((mail, _))) => stmt.query_row([mail], message_row).optional(),
        (found, _) => Ok(found),
    }
}

// --- The chat list -----------------------------------------------------------------------------

const SUMMARY: &str = "SELECT t.id, t.subject, t.people, coalesce(t.latest_ms, t.created_ms),
         t.unread, t.is_archived OR t.is_bulk, t.is_muted, t.is_favourite,
         m.message_id, m.from_address, m.from_name, m.from_me, substr(m.text, 1, 600),
         m.attachments, m.state
     FROM threads t LEFT JOIN messages m ON m.id = t.latest
     WHERE t.merged_into IS NULL AND (t.latest IS NOT NULL OR t.recipients IS NOT NULL)";

fn summary(row: &Row<'_>, viewer: &Viewer) -> rusqlite::Result<ChatSummary> {
    let id: String = row.get(0)?;
    let subject: String = row.get(1)?;
    let people: Vec<EmailPerson> =
        serde_json::from_str(row.get_ref(2)?.as_str()?).unwrap_or_default();
    let preview = match row.get::<_, Option<String>>(8)? {
        None => None,
        Some(message_id) => {
            let from = EmailPerson {
                address: row.get(9)?,
                name: row.get(10)?,
            };
            let is_own: bool = row.get(11)?;
            let text = one_line(row.get_ref(12)?.as_str()?);
            let files: Vec<Attachment> =
                serde_json::from_str(row.get_ref(13)?.as_str()?).unwrap_or_default();
            Some(ChatPreview {
                sender_name: (!is_own).then(|| person_name(&from).to_owned()),
                is_own,
                content: EventContent::Message {
                    body: match files.first() {
                        Some(file) if text.is_empty() => file_body(&message_id, file),
                        _ => MessageBody::Text { text, html: None },
                    },
                },
                is_sending: row.get::<_, i64>(14)? == 1,
            })
        }
    };
    let name = chat_name(&subject, &people, viewer);
    Ok(ChatSummary {
        chat: viewer.chat(&id),
        name,
        avatar_url: None,
        is_direct: people.len() <= 1,
        last_activity_ms: Some(millis(row.get(3)?)),
        unread_count: row.get(4)?,
        mention_count: 0,
        is_marked_unread: false,
        is_favourite: row.get(7)?,
        is_low_priority: row.get(5)?,
        is_muted: row.get(6)?,
        preview,
        invite: None,
        is_channel: false,
        is_space: false,
        avatar_name: Some(
            people
                .first()
                .map_or(viewer.address.as_str(), person_name)
                .to_owned(),
        ),
    })
}

pub(crate) fn chats(conn: &Connection, viewer: &Viewer) -> rusqlite::Result<Vec<ChatSummary>> {
    conn.prepare_cached(SUMMARY)?
        .query_map([], |row| summary(row, viewer))?
        .collect()
}

pub(crate) fn chat(
    conn: &Connection,
    viewer: &Viewer,
    thread: &str,
) -> rusqlite::Result<Option<ChatSummary>> {
    conn.prepare_cached(&format!("{SUMMARY} AND t.id = ?1"))?
        .query_row([thread], |row| summary(row, viewer))
        .optional()
}

/// The people of a chat, without the user.
pub(crate) fn people(conn: &Connection, thread: &str) -> rusqlite::Result<Vec<EmailPerson>> {
    let people: Option<String> = conn
        .prepare_cached("SELECT people FROM threads WHERE id = ?1")?
        .query_row([thread], |row| row.get(0))
        .optional()?;
    let mut people: Vec<EmailPerson> = people
        .and_then(|people| serde_json::from_str(&people).ok())
        .unwrap_or_default();
    store::name_people(conn, &mut people)?;
    Ok(people)
}

/// Who wrote in a chat, without the user.
pub(crate) fn senders(conn: &Connection, thread: &str) -> rusqlite::Result<Vec<EmailPerson>> {
    conn.prepare_cached(
        "SELECT from_address, max(from_name) FROM messages
         WHERE thread = ?1 AND NOT from_me AND NOT is_hidden AND from_address <> ''
         GROUP BY from_address ORDER BY min(timestamp_ms)",
    )?
    .query_map([thread], |row| {
        Ok(EmailPerson {
            address: row.get(0)?,
            name: row.get(1)?,
        })
    })?
    .collect()
}

/// When the chat's first mail was written.
pub(crate) fn first_ms(conn: &Connection, thread: &str) -> rusqlite::Result<Option<u64>> {
    conn.prepare_cached(
        "SELECT min(timestamp_ms) FROM messages WHERE thread = ?1 AND NOT is_hidden",
    )?
    .query_row([thread], |row| row.get::<_, Option<i64>>(0))
    .map(|ms| ms.map(millis))
}

// --- A chat's messages -------------------------------------------------------------------------

/// The oldest mail shown: when, and which.
pub(crate) type Place = (i64, i64);
/// Before every mail.
pub(crate) const BEGINNING: Place = (i64::MIN, i64::MIN);

/// The chat's mails from `start` on, oldest first.
pub(crate) fn since(
    conn: &Connection,
    thread: &str,
    start: Place,
) -> rusqlite::Result<Vec<MessageRow>> {
    conn.prepare_cached(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages m
         WHERE m.thread = ?1 AND NOT m.is_hidden AND (m.timestamp_ms, m.id) >= (?2, ?3)
         ORDER BY m.timestamp_ms, m.id"
    ))?
    .query_map(params![thread, start.0, start.1], message_row)?
    .collect()
}

/// Where a window of `count` more mails than from `before` on starts; [`BEGINNING`] if that's
/// all of them.
pub(crate) fn window_start(
    conn: &Connection,
    thread: &str,
    before: Option<Place>,
    count: usize,
) -> rusqlite::Result<Place> {
    let before = before.unwrap_or((i64::MAX, i64::MAX));
    let start: Option<Place> = conn
        .prepare_cached(
            "SELECT timestamp_ms, id FROM messages
             WHERE thread = ?1 AND NOT is_hidden AND (timestamp_ms, id) < (?2, ?3)
             ORDER BY timestamp_ms DESC, id DESC LIMIT 1 OFFSET ?4",
        )?
        // One further than needed: if there is none, these are the last.
        .query_row(params![thread, before.0, before.1, count], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    // The window starts right after that one.
    Ok(start.map_or(BEGINNING, |(ms, id)| (ms, id + 1)))
}

/// What a chat's messages are shown with, besides themselves.
#[derive(Debug, Clone, Default)]
pub(crate) struct Around {
    /// The subject the chat goes by, folded.
    pub(crate) base: String,
    pub(crate) own: Own,
    /// Older mails that ones shown answer, by Message-ID.
    pub(crate) answered: HashMap<String, MessageRow>,
    /// Names of people whom the mails only give the address of.
    pub(crate) names: HashMap<String, String>,
    /// Reactions, by the Message-ID of the mail they're for.
    pub(crate) reactions: HashMap<String, Vec<ReactionGroup>>,
}

/// The reactions in a chat, by the Message-ID of the mail they're for.
fn reactions(
    conn: &Connection,
    thread: &str,
) -> rusqlite::Result<HashMap<String, Vec<ReactionGroup>>> {
    let mut found: HashMap<String, Vec<ReactionGroup>> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT reacts_to, reaction, from_address, from_name, from_me FROM messages
         WHERE thread = ?1 AND is_reaction ORDER BY timestamp_ms, id",
    )?;
    let mut rows = stmt.query([thread])?;
    while let Some(row) = rows.next()? {
        let address: String = row.get(2)?;
        let name = match row.get::<_, Option<String>>(3)? {
            Some(name) => name,
            None => store::name_of(conn, &address)?.unwrap_or_else(|| address.clone()),
        };
        let from_me: bool = row.get(4)?;
        let groups = found.entry(row.get(0)?).or_default();
        for emoji in row.get_ref(1)?.as_str()?.split(' ') {
            let at = groups
                .iter()
                .position(|group| group.key == emoji)
                .unwrap_or_else(|| {
                    groups.push(ReactionGroup {
                        key: emoji.to_owned(),
                        count: 0,
                        senders: Vec::new(),
                        reactors: Vec::new(),
                        is_own: false,
                    });
                    groups.len() - 1
                });
            let group = &mut groups[at];
            // The same one twice from the same person counts once.
            if group.reactors.iter().any(|known| known.user_id == address) {
                continue;
            }
            group.count += 1;
            group.senders.push(name.clone());
            group.reactors.push(Reactor {
                user_id: address.clone(),
                name: name.clone(),
                avatar_url: None,
            });
            group.is_own |= from_me;
        }
    }
    Ok(found)
}

/// Whether the user can react to a mail. The rules are Gmail's, which shows a reaction that
/// breaks them as a mail.
pub(crate) fn can_react(row: &MessageRow, own: &Own) -> bool {
    const MAX_PEOPLE: usize = 20;
    let people: HashSet<&str> = row
        .to
        .iter()
        .chain(&row.cc)
        .map(|person| person.address.as_str())
        .collect();
    let is_from_someone = !bulk::is_robot(&row.from.address)
        && row
            .reply_to
            .iter()
            .all(|person| person.address == row.from.address)
        && people.iter().any(|address| own.has(address));
    row.state == State::Done
        && outgoing::is_real_id(&row.message_id)
        && !row.is_list
        && (1..=MAX_PEOPLE).contains(&people.len())
        && (row.from_me || is_from_someone)
}

pub(crate) fn around(
    conn: &Connection,
    thread: &str,
    rows: &[MessageRow],
) -> rusqlite::Result<Around> {
    let shown: HashSet<&str> = rows.iter().map(|row| row.message_id.as_str()).collect();
    let mut answered = HashMap::new();
    for id in rows.iter().filter_map(|row| row.links.first()) {
        if !shown.contains(id.as_str())
            && !answered.contains_key(id)
            && let Some(row) = mail_of(conn, id)?.filter(|row| row.thread == thread)
        {
            answered.insert(id.clone(), row);
        }
    }
    let mut names = HashMap::new();
    for person in rows
        .iter()
        .flat_map(|row| {
            std::iter::once(&row.from)
                .chain(&row.to)
                .chain(&row.cc)
                .chain(&row.bcc)
        })
        .filter(|person| person.name.is_none())
    {
        if !names.contains_key(&person.address)
            && let Some(known) = store::name_of(conn, &person.address)?
        {
            names.insert(person.address.clone(), known);
        }
    }
    let base: Option<String> = conn
        .prepare_cached("SELECT base FROM threads WHERE id = ?1")?
        .query_row([thread], |row| row.get(0))
        .optional()?;
    Ok(Around {
        base: base.unwrap_or_default(),
        own: store::own_addresses(conn)?,
        answered,
        names,
        reactions: reactions(conn, thread)?,
    })
}

impl Around {
    fn name(&self, person: &EmailPerson) -> String {
        self.names
            .get(&person.address)
            .filter(|_| person.name.is_none())
            .map_or_else(|| person_name(person).to_owned(), Clone::clone)
    }

    fn has_user(&self, people: &[EmailPerson]) -> bool {
        people.iter().any(|person| self.own.has(&person.address))
    }

    fn others(&self, people: &[EmailPerson]) -> Vec<EmailPerson> {
        people
            .iter()
            .filter(|person| !self.own.has(&person.address))
            .map(|person| EmailPerson {
                address: person.address.clone(),
                name: person
                    .name
                    .clone()
                    .or_else(|| self.names.get(&person.address).cloned()),
            })
            .collect()
    }
}

/// The messages to show for `rows`, a chat's mails without gaps. `from_start`: the first of them
/// is the first there is.
pub(crate) fn items(rows: &[MessageRow], around: &Around, from_start: bool) -> Vec<TimelineItem> {
    let mut items = Vec::with_capacity(rows.len() + 8);
    let mut current_day = None;
    let by_id: HashMap<&str, &MessageRow> = rows
        .iter()
        .map(|row| (row.message_id.as_str(), row))
        .collect();
    for (i, row) in rows.iter().enumerate() {
        let day = Local
            .timestamp_millis_opt(row.timestamp_ms)
            .single()
            .map(|time| time.date_naive());
        if day.is_some() && day != current_day {
            current_day = day;
            items.push(TimelineItem {
                id: format!("day:{}", day.map(|d| d.to_string()).unwrap_or_default()),
                content: TimelineItemContent::DateDivider {
                    timestamp_ms: millis(row.timestamp_ms),
                },
            });
        }
        // What it answers, unless that's just the message above.
        let reply = row
            .links
            .first()
            .filter(|id| i > 0 && rows[i - 1].message_id != **id)
            .and_then(|id| {
                by_id
                    .get(id.as_str())
                    .copied()
                    .or_else(|| around.answered.get(id))
            })
            .map(|answered| ReplyPreview {
                event_id: answered.message_id.clone(),
                sender_id: Some(answered.from.address.clone()),
                sender_name: (!answered.from_me).then(|| around.name(&answered.from)),
                is_own: answered.from_me,
                content: Some(EventContent::Message {
                    body: short_body(answered),
                }),
                from_chat: None,
            });
        // Quoted mails below the text are the ones above it, except where the chat begins.
        let has_more = row.is_designed || (row.had_quote && from_start && i == 0);
        let subject = (parse::base_subject(&row.subject) != around.base && !row.subject.is_empty())
            .then(|| row.subject.clone());
        let (is_to_user, is_cc_user) = (around.has_user(&row.to), around.has_user(&row.cc));
        for (n, (file, event_id)) in event_ids(row).enumerate() {
            items.push(TimelineItem {
                id: format!("mail:{}:{n}", row.id),
                content: TimelineItemContent::Event {
                    event: TimelineEvent {
                        event_id: Some(event_id),
                        sender_id: row.from.address.clone(),
                        sender_name: (!row.from_me).then(|| around.name(&row.from)),
                        sender_label: None,
                        is_own: row.from_me,
                        timestamp_ms: millis(row.timestamp_ms),
                        content: EventContent::Message {
                            body: file.map_or_else(
                                || first_body(row),
                                |file| file_body(&row.message_id, file),
                            ),
                        },
                        is_edited: false,
                        send_state: match &row.state {
                            State::Done => SendState::Sent,
                            State::Sending => SendState::Sending,
                            State::Failed(error) => SendState::Failed {
                                error: error.clone(),
                            },
                        },
                        in_reply_to: reply.clone().filter(|_| n == 0),
                        can_reply: row.state == State::Done,
                        read_by: Vec::new(),
                        reactions: around
                            .reactions
                            .get(&row.message_id)
                            .filter(|_| n == 0)
                            .cloned()
                            .unwrap_or_default(),
                        can_edit: false,
                        can_delete: false,
                        sender_avatar: None,
                        thread: None,
                        thread_root: None,
                        local_id: (row.state != State::Done).then(|| row.id.to_string()),
                        link_preview: None,
                        is_forwarded: false,
                        mentions_you: false,
                        forwarded_from: None,
                        views: None,
                        deletion: None,
                        unverified: None,
                        email: Some(EmailInfo {
                            to: around.others(&row.to),
                            cc: around.others(&row.cc),
                            bcc: around.others(&row.bcc),
                            is_to_user,
                            is_cc_user,
                            is_bcc_user: !(row.from_me || row.is_list || is_to_user || is_cc_user),
                            subject: subject.clone().filter(|_| n == 0),
                            has_more,
                            is_designed: row.is_designed,
                            is_attachment: n > 0,
                            can_react: n == 0 && can_react(row, &around.own),
                        }),
                    },
                },
            });
        }
    }
    items
}

/// A mail that just came, for a notification.
pub(crate) fn incoming(
    conn: &Connection,
    viewer: &Viewer,
    message: i64,
) -> rusqlite::Result<Option<IncomingMessage>> {
    let Some(row) = conn
        .prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m JOIN threads t ON t.id = m.thread
             WHERE m.id = ?1 AND NOT m.from_me AND NOT m.is_seen AND NOT m.is_hidden
                 AND m.in_inbox AND NOT t.is_bulk AND NOT t.is_muted"
        ))?
        .query_row([message], message_row)
        .optional()?
    else {
        return Ok(None);
    };
    let Some(chat) = chat(conn, viewer, &row.thread)? else {
        return Ok(None);
    };
    let own = store::own_addresses(conn)?;
    Ok(Some(IncomingMessage {
        chat: chat.chat,
        chat_name: chat.name,
        chat_avatar: None,
        // Named after its subject, so who wrote is said as in a group.
        is_direct: false,
        event_id: row.message_id.clone(),
        sender_id: row.from.address.clone(),
        sender_name: Some(person_name(&row.from).to_owned()),
        sender_avatar: None,
        body: first_body(&row),
        timestamp_ms: millis(row.timestamp_ms),
        is_mention: row.to.iter().any(|person| own.has(&person.address)),
    }))
}

// --- Stars -------------------------------------------------------------------------------------

/// The mails starred or unstarred since the app was told, with what to tell it.
pub(crate) fn untold_stars(
    conn: &Connection,
    viewer: &Viewer,
) -> rusqlite::Result<Vec<(i64, StarChange)>> {
    let rows: Vec<MessageRow> = conn
        .prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.is_flagged <> m.star_told
             ORDER BY m.id LIMIT 200"
        ))?
        .query_map([], message_row)?
        .collect::<rusqlite::Result<_>>()?;
    let mut changes = Vec::with_capacity(rows.len());
    for row in rows {
        let change = if row.is_flagged {
            StarChange::Starred(Box::new(StarredMessage {
                chat: viewer.chat(&row.thread),
                chat_name: chat(conn, viewer, &row.thread)?.map(|chat| chat.name),
                event_id: row.message_id.clone(),
                sender_name: (!row.from_me).then(|| person_name(&row.from).to_owned()),
                is_own: row.from_me,
                timestamp_ms: millis(row.timestamp_ms),
                body: first_body(&row),
            }))
        } else {
            // The user may have starred one of its files.
            for (_, event_id) in event_ids(&row).skip(1) {
                let chat_id = row.thread.clone();
                changes.push((row.id, StarChange::Unstarred { chat_id, event_id }));
            }
            StarChange::Unstarred {
                chat_id: row.thread,
                event_id: row.message_id,
            }
        };
        changes.push((row.id, change));
    }
    Ok(changes)
}

pub(crate) fn stars_told(conn: &Connection, messages: &[i64]) -> rusqlite::Result<()> {
    let mut stmt =
        conn.prepare_cached("UPDATE messages SET star_told = is_flagged WHERE id = ?1")?;
    for message in messages {
        stmt.execute([message])?;
    }
    Ok(())
}

// --- Files, people and search ------------------------------------------------------------------

/// A condition for mails that are (or have) one of `kinds`.
fn kinds_sql(kinds: &[MessageKind]) -> String {
    if kinds.is_empty() {
        return "1".to_owned();
    }
    let any: Vec<String> = kinds
        .iter()
        .map(|kind| match kind {
            MessageKind::Link => {
                "m.text LIKE '%http://%' OR m.text LIKE '%https://%' OR m.text LIKE '%www.%'"
                    .to_owned()
            }
            kind => format!("instr(m.kinds, ',{},') > 0", kind.name()),
        })
        .collect();
    format!("({})", any.join(" OR "))
}

pub(crate) fn gallery(
    conn: &Connection,
    thread: &str,
    kind: GalleryKind,
    from: Option<&str>,
    limit: u32,
) -> rusqlite::Result<GalleryPage> {
    let before: Place = from
        .and_then(|from| {
            let (ms, id) = from.split_once(':')?;
            Some((ms.parse().ok()?, id.parse().ok()?))
        })
        .unwrap_or((i64::MAX, i64::MAX));
    let kinds = kinds_sql(match kind {
        GalleryKind::Media => &[MessageKind::Photo, MessageKind::Gif, MessageKind::Video],
        GalleryKind::Files => &[MessageKind::Document, MessageKind::Audio],
        GalleryKind::Links => &[MessageKind::Link],
    });
    let rows: Vec<MessageRow> = conn
        .prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
             WHERE m.thread = ?1 AND NOT m.is_hidden AND (m.timestamp_ms, m.id) < (?2, ?3)
                 AND {kinds}
             ORDER BY m.timestamp_ms DESC, m.id DESC LIMIT ?4"
        ))?
        .query_map(params![thread, before.0, before.1, limit], message_row)?
        .collect::<rusqlite::Result<_>>()?;
    let around = around(conn, thread, &rows)?;
    let next = rows
        .last()
        .filter(|_| rows.len() >= limit as usize)
        .map(|row| format!("{}:{}", row.timestamp_ms, row.id));
    let mut items = Vec::new();
    for row in &rows {
        for (file, event_id) in event_ids(row) {
            let fits = match (kind, file) {
                (GalleryKind::Links, None) => true,
                (GalleryKind::Links, Some(_)) | (_, None) => false,
                (kind, Some(file)) => {
                    let is_media = matches!(file.kind(), MediaKind::Image | MediaKind::Video);
                    is_media == (kind == GalleryKind::Media)
                }
            };
            if fits {
                items.push(GalleryItem {
                    event_id,
                    sender_name: (!row.from_me).then(|| around.name(&row.from)),
                    is_own: row.from_me,
                    timestamp_ms: millis(row.timestamp_ms),
                    body: file
                        .map_or_else(|| first_body(row), |file| file_body(&row.message_id, file)),
                });
            }
        }
    }
    Ok(GalleryPage { items, next })
}

/// Every file of every mail, with its chat: what `load_media` may have been asked for.
pub(crate) fn sources(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT thread, message_id, attachments FROM messages WHERE attachments <> '[]'",
    )?;
    let mut rows = stmt.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let (thread, message_id): (String, String) = (row.get(0)?, row.get(1)?);
        let files: Vec<Attachment> =
            serde_json::from_str(row.get_ref(2)?.as_str()?).unwrap_or_default();
        found.extend(
            files
                .iter()
                .map(|file| (thread.clone(), source(&message_id, file))),
        );
    }
    Ok(found)
}

pub(crate) fn search(
    conn: &Connection,
    query: &MessageQuery,
) -> rusqlite::Result<Vec<MessageMatch>> {
    let mut alternatives = vec![Vec::new(); query.words.len()];
    search::add_typo_alternatives(conn, &query.words, &mut alternatives)?;
    let expression = if alternatives.iter().any(|words| !words.is_empty()) {
        search::expression_with_alternatives(&query.words, &alternatives)
    } else {
        query.expression.clone()
    };
    let thread = match &query.chat_id {
        Some(id) => Some(store::resolve(conn, id)?.unwrap_or_else(|| id.clone())),
        None => None,
    };
    let kinds = kinds_sql(&query.kinds);
    let (source, snippet, matches) = if expression.is_empty() {
        ("messages m", "substr(m.text, 1, 180)".to_owned(), "?1 = ''")
    } else {
        (
            "messages_fts JOIN messages m ON m.id = messages_fts.rowid",
            search::snippet_sql("messages_fts"),
            "messages_fts MATCH ?1",
        )
    };
    conn.prepare_cached(&format!(
        "SELECT m.thread, m.message_id, m.from_address,
                coalesce(m.from_name, p.name, m.from_address), m.from_me, m.timestamp_ms,
                {snippet}, m.kinds
         FROM {source} LEFT JOIN people p ON p.address = m.from_address
         WHERE {matches} AND NOT m.is_hidden AND m.timestamp_ms < ?2
           AND (?4 IS NULL OR m.thread = ?4)
           AND (?5 IS NULL OR m.thread IN (SELECT value FROM json_each(?5)))
           AND (?6 IS NULL OR (lower(?6) = 'me' AND m.from_me)
                OR (lower(?6) <> 'me' AND (instr(m.from_address, lower(?6)) > 0
                    OR instr(lower(coalesce(m.from_name, p.name, '')), lower(?6)) > 0)))
           AND {kinds}
           AND (?7 IS NULL OR m.from_me = ?7)
           AND (?8 IS NULL OR m.timestamp_ms >= ?8)
         ORDER BY m.timestamp_ms DESC, m.id DESC LIMIT ?3"
    ))?
    .query_map(
        params![
            expression,
            query.before_ms.unwrap_or(i64::MAX),
            query.limit,
            thread,
            query.chat_filter,
            query.sender,
            query.from_me,
            query.since_ms,
        ],
        |row| {
            let is_own: bool = row.get(4)?;
            let kinds = row.get_ref(7)?.as_str()?;
            Ok(MessageMatch {
                chat_id: row.get(0)?,
                event_id: row.get(1)?,
                sender_id: row.get(2)?,
                sender_name: if is_own { None } else { row.get(3)? },
                is_own,
                timestamp_ms: row.get(5)?,
                kind: if kinds.contains(",text,") {
                    MessageKind::Text
                } else {
                    MessageKind::from_name(kinds.trim_matches(',').split(',').next().unwrap_or(""))
                },
                snippet: search::snippet_spans(row.get_ref(6)?.as_str()?),
            })
        },
    )?
    .collect()
}

/// People the user has mail from or to, whose name or address has `query` in it.
pub(crate) fn search_people(
    conn: &Connection,
    viewer: &Viewer,
    query: &str,
    limit: u32,
) -> rusqlite::Result<Vec<PersonResult>> {
    let own = store::own_addresses(conn)?;
    let query = search::fold(query.trim());
    let mut stmt = conn.prepare_cached(
        "SELECT p.address, p.name FROM people p
         ORDER BY p.is_written_to DESC, p.last_ms DESC",
    )?;
    let mut rows = stmt.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        if found.len() >= limit as usize {
            break;
        }
        let person = EmailPerson {
            address: row.get(0)?,
            name: row.get(1)?,
        };
        let fits = person.address.contains(&query)
            || person
                .name
                .as_deref()
                .is_some_and(|name| search::fold(name).contains(&query));
        if fits && !own.has(&person.address) && !bulk::is_robot(&person.address) {
            found.push(PersonResult {
                account_id: viewer.account.to_string(),
                network: NetworkKind::Email,
                address: person.address,
                display_name: person.name,
                avatar_url: None,
            });
        }
    }
    Ok(found)
}

/// The chats with mail from or to `address`.
pub(crate) fn chats_with(conn: &Connection, address: &str) -> rusqlite::Result<Vec<String>> {
    let person = format!("\"address\":{}", store::to_json(&address.to_lowercase()));
    conn.prepare_cached(
        "SELECT id FROM threads WHERE merged_into IS NULL AND latest IS NOT NULL
             AND instr(people, ?1) > 0 ORDER BY latest_ms DESC",
    )?
    .query_map([person], |row| row.get(0))?
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        imap::Role,
        parse::{Coding, Mail},
        store::{
            Flags,
            tests::{ME, mail, open},
        },
    };

    fn viewer() -> Viewer {
        Viewer {
            account: "e1".into(),
            address: ME.to_owned(),
        }
    }

    fn store_mail(conn: &Connection, uid: u32, mail: &Mail) -> store::Stored {
        let arrived = 1_700_000_000_000 + i64::from(uid) * 60_000;
        let role = if mail.from.as_ref().unwrap().address == ME {
            Role::Sent
        } else {
            Role::Inbox
        };
        store::insert_mail(conn, role, uid, Flags::default(), Some(arrived), mail).unwrap()
    }

    fn file(section: &str, name: &str, mimetype: &str) -> Attachment {
        Attachment {
            section: section.to_owned(),
            name: name.to_owned(),
            mimetype: mimetype.to_owned(),
            size: 10,
            coding: Coding::Base64,
        }
    }

    fn events(conn: &Connection, thread: &str) -> Vec<TimelineEvent> {
        let rows = since(conn, thread, BEGINNING).unwrap();
        let around = around(conn, thread, &rows).unwrap();
        items(&rows, &around, true)
            .into_iter()
            .filter_map(|item| match item.content {
                TimelineItemContent::Event { event } => Some(event),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_chat_is_named_after_its_subject_and_shows_who_wrote() {
        let conn = open();
        let mut first = mail("1", "asha@x.org", ME, "Re: Lunch?", &[]);
        first.from.as_mut().unwrap().name = Some("Asha".to_owned());
        first.text = "Shall we\n\nmeet at noon?".to_owned();
        let stored = store_mail(&conn, 1, &first);
        let chats = chats(&conn, &viewer()).unwrap();
        assert_eq!(chats.len(), 1);
        let chat = &chats[0];
        assert_eq!(
            (chat.name.as_str(), chat.chat.id.as_str()),
            ("Lunch?", stored.thread.as_str())
        );
        assert!(chat.is_direct);
        assert_eq!(chat.unread_count, 1);
        assert_eq!(chat.avatar_name.as_deref(), Some("Asha"));
        let preview = chat.preview.as_ref().unwrap();
        assert_eq!(preview.sender_name.as_deref(), Some("Asha"));
        assert!(
            matches!(&preview.content, EventContent::Message { body: MessageBody::Text { text, .. } }
            if text == "Shall we meet at noon?")
        );
        // Without a subject, after who's in it.
        let mut nameless = mail("2", "ravi@x.org", ME, "", &[]);
        nameless.cc = vec![EmailPerson {
            address: "asha@x.org".to_owned(),
            name: Some("Asha".to_owned()),
        }];
        let nameless = store_mail(&conn, 2, &nameless);
        let chat = super::chat(&conn, &viewer(), &nameless.thread)
            .unwrap()
            .unwrap();
        assert_eq!(chat.name, "ravi@x.org, Asha");
        assert!(!chat.is_direct);
    }

    #[test]
    fn files_follow_the_text_as_messages_of_their_own() {
        let conn = open();
        let mut with_files = mail("a#b@x", "asha@x.org", ME, "Photos", &[]);
        with_files.attachments = vec![
            file("2", "a.jpg", "image/jpeg"),
            file("3", "b.pdf", "application/pdf"),
        ];
        let stored = store_mail(&conn, 1, &with_files);
        let shown = events(&conn, &stored.thread);
        let ids: Vec<&str> = shown
            .iter()
            .map(|e| e.event_id.as_deref().unwrap())
            .collect();
        assert_eq!(ids, ["a#b@x", "a#b@x#2", "a#b@x#3"]);
        assert!(!shown[0].email.as_ref().unwrap().is_attachment);
        assert!(shown[1].email.as_ref().unwrap().is_attachment);
        for id in ids {
            assert_eq!(mail_of(&conn, id).unwrap().unwrap().id, stored.message);
        }
        assert_eq!(mail_of(&conn, "nothing#2").unwrap(), None);

        // Only a file: it is the mail.
        let mut only = mail("2", "asha@x.org", ME, "Scan", &[]);
        only.text = String::new();
        only.attachments = vec![file("1", "a.jpg", "image/jpeg")];
        let only = store_mail(&conn, 2, &only);
        let shown = events(&conn, &only.thread);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].event_id.as_deref(), Some("2"));

        let media = gallery(&conn, &stored.thread, GalleryKind::Media, None, 20).unwrap();
        assert_eq!(media.items.len(), 1);
        assert_eq!(media.items[0].event_id, "a#b@x#2");
        let files = gallery(&conn, &stored.thread, GalleryKind::Files, None, 20).unwrap();
        assert_eq!(files.items[0].event_id, "a#b@x#3");
        assert_eq!(sources(&conn).unwrap().len(), 3);
    }

    #[test]
    fn quotes_only_what_isnt_right_above() {
        let conn = open();
        let first = store_mail(&conn, 1, &mail("1", "asha@x.org", ME, "Plan", &[]));
        store_mail(&conn, 2, &mail("2", ME, "asha@x.org", "Re: Plan", &["1"]));
        store_mail(&conn, 3, &mail("3", "ravi@x.org", ME, "Re: Plan", &["1"]));
        let shown = events(&conn, &first.thread);
        assert_eq!(shown.len(), 3);
        assert!(shown[1].in_reply_to.is_none());
        assert_eq!(shown[2].in_reply_to.as_ref().unwrap().event_id, "1");
        // What the user sent goes to others only; what came to the user alone, to nobody else.
        assert_eq!(shown[1].email.as_ref().unwrap().to[0].address, "asha@x.org");
        let info = shown[2].email.as_ref().unwrap();
        assert!(info.to.is_empty() && info.is_to_user && !info.is_cc_user);
        assert!(shown[1].is_own && shown[1].sender_name.is_none());
    }

    #[test]
    fn reactions_are_at_their_mail_and_nowhere_else() {
        let conn = open();
        let react = |uid: u32, id: &str, from: &str, emoji: &str| {
            let mut reaction = mail(id, from, ME, "Re: Plan", &["1"]);
            reaction.reaction = Some(emoji.to_owned());
            store_mail(&conn, uid, &reaction)
        };
        // One comes before its mail: a mail like others, until that's here.
        let early = react(1, "r1", "asha@x.org", "👍");
        assert_eq!(events(&conn, &early.thread).len(), 1);
        let thread = store_mail(&conn, 2, &mail("1", ME, "asha@x.org", "Plan", &[])).thread;
        react(3, "r2", "asha@x.org", "👍");
        react(4, "r3", "ravi@x.org", "👍 🎉");
        let own = react(5, "r4", ME, "🎉");
        let shown = events(&conn, &thread);
        assert_eq!(shown.len(), 1);
        let groups: Vec<_> = shown[0]
            .reactions
            .iter()
            .map(|group| (group.key.as_str(), group.count, group.is_own))
            .collect();
        assert_eq!(groups, [("👍", 2, false), ("🎉", 2, true)]);
        assert_eq!(incoming(&conn, &viewer(), early.message).unwrap(), None);
        let listed = chat(&conn, &viewer(), &thread).unwrap().unwrap();
        assert_eq!((listed.unread_count, listed.is_direct), (0, true));
        // Read and deleted with their mail.
        assert_eq!(store::unread(&conn, &thread).unwrap().len(), 3);
        assert_eq!(store::own_reactions(&conn, "1").unwrap(), ["🎉"]);
        let target = mail_of(&conn, "1").unwrap().unwrap().id;
        assert_eq!(store::with_reactions(&conn, target).unwrap().len(), 5);
        // One that couldn't be sent is a mail again, for the user to decide.
        store::fail(&conn, own.message, "no").unwrap();
        assert_eq!(events(&conn, &thread).len(), 2);
    }

    #[test]
    fn only_mail_between_people_takes_reactions() {
        let row = |change: &dyn Fn(&mut Mail)| {
            let conn = open();
            let mut mail = mail("1", "asha@x.org", ME, "Plan", &[]);
            change(&mut mail);
            let thread = store_mail(&conn, 1, &mail).thread;
            events(&conn, &thread)[0].email.as_ref().unwrap().can_react
        };
        let person = |address: String| EmailPerson {
            address,
            name: None,
        };
        assert!(row(&|_| {}));
        assert!(row(
            &|mail| mail.reply_to = vec![person("asha@x.org".to_owned())]
        ));
        assert!(!row(
            &|mail| mail.reply_to = vec![person("team@x.org".to_owned())]
        ));
        assert!(!row(&|mail| mail.signs.list = true));
        assert!(!row(&|mail| mail.to = vec![person("team@x.org".to_owned())]));
        assert!(!row(&|mail| {
            mail.from = Some(person("no-reply@x.org".to_owned()));
        }));
        assert!(!row(&|mail| {
            mail.cc = (0..20).map(|n| person(format!("p{n}@x.org"))).collect();
        }));
    }

    #[test]
    fn windows_grow_backwards_to_the_beginning() {
        let conn = open();
        let mut thread = String::new();
        for i in 1..=5u32 {
            let links: &[&str] = if i == 1 { &[] } else { &["1"] };
            thread = store_mail(
                &conn,
                i,
                &mail(&i.to_string(), "asha@x.org", ME, "Plan", links),
            )
            .thread;
        }
        let newest = window_start(&conn, &thread, None, 2).unwrap();
        let ids = |start| -> Vec<String> {
            since(&conn, &thread, start)
                .unwrap()
                .into_iter()
                .map(|row| row.message_id)
                .collect()
        };
        assert_eq!(ids(newest), ["4", "5"]);
        let more = window_start(&conn, &thread, Some(newest), 2).unwrap();
        assert_eq!(ids(more), ["2", "3", "4", "5"]);
        assert_eq!(
            window_start(&conn, &thread, Some(more), 2).unwrap(),
            BEGINNING
        );
    }

    #[test]
    fn search_finds_words_files_and_people() {
        let conn = open();
        let mut with_file = mail("1", "asha@x.org", ME, "Trip", &[]);
        with_file.text = "The tickets are at https://example.org".to_owned();
        with_file.attachments = vec![file("2", "boarding-pass.pdf", "application/pdf")];
        with_file.from.as_mut().unwrap().name = Some("Asha Rao".to_owned());
        store_mail(&conn, 1, &with_file);
        store_mail(&conn, 2, &mail("2", ME, "ravi@x.org", "Hello", &[]));
        let find = |words: &str, kinds: Vec<MessageKind>, sender: Option<&str>| -> Vec<String> {
            let query = MessageQuery {
                expression: search::match_expression(words).unwrap_or_default(),
                words: search::search_words(words),
                before_ms: None,
                limit: 20,
                chat_id: None,
                chat_filter: None,
                sender: sender.map(str::to_owned),
                kinds,
                from_me: None,
                since_ms: None,
            };
            super::search(&conn, &query)
                .unwrap()
                .into_iter()
                .map(|m| m.event_id)
                .collect()
        };
        assert_eq!(find("ticket", vec![], None), ["1"]);
        assert_eq!(find("boarding", vec![], None), ["1"]);
        assert_eq!(find("", vec![MessageKind::Document], None), ["1"]);
        assert_eq!(find("", vec![MessageKind::Link], None), ["1"]);
        assert_eq!(find("", vec![], Some("rao")), ["1"]);
        assert_eq!(find("", vec![], Some("me")), ["2"]);
        // Whom the user wrote to comes first; the user isn't among them.
        let people = search_people(&conn, &viewer(), "x.org", 10).unwrap();
        let addresses: Vec<&str> = people.iter().map(|p| p.address.as_str()).collect();
        assert_eq!(addresses, ["ravi@x.org", "asha@x.org"]);
        assert_eq!(chats_with(&conn, "Asha@x.org").unwrap().len(), 1);
    }

    /// Someone put on a mail by their address is called what their own mails say.
    #[test]
    fn people_are_named_wherever_they_are() {
        let conn = open();
        let mut from_ravi = mail("1", "ravi@x.org", ME, "Hello", &[]);
        from_ravi.from.as_mut().unwrap().name = Some("Ravi Kumar".to_owned());
        store_mail(&conn, 1, &from_ravi);
        let plan = store_mail(&conn, 2, &mail("2", ME, "ravi@x.org", "Plan", &[])).thread;
        let ravi = |people: &[EmailPerson]| {
            assert_eq!(people.len(), 1);
            assert_eq!(people[0].name.as_deref(), Some("Ravi Kumar"));
        };
        ravi(&people(&conn, &plan).unwrap());
        ravi(&store::next_mail(&conn, &plan, None).unwrap().1.to);
        let chosen = crate::EmailRecipients {
            to: Vec::new(),
            cc: vec![EmailPerson {
                address: "ravi@x.org".to_owned(),
                name: None,
            }],
            ..crate::EmailRecipients::default()
        };
        store::set_recipients(&conn, &plan, Some(&chosen)).unwrap();
        ravi(&store::next_mail(&conn, &plan, None).unwrap().1.cc);
        assert_eq!(
            chat(&conn, &viewer(), &plan)
                .unwrap()
                .unwrap()
                .avatar_name
                .as_deref(),
            Some("Ravi Kumar")
        );
    }

    #[test]
    fn stars_are_told_once() {
        let conn = open();
        let stored = store_mail(&conn, 1, &mail("1", "asha@x.org", ME, "Plan", &[]));
        store::change(&conn, &[stored.message], store::Change::Flagged(true)).unwrap();
        let told = untold_stars(&conn, &viewer()).unwrap();
        assert!(matches!(&told[0].1, StarChange::Starred(star) if star.event_id == "1"));
        stars_told(&conn, &[stored.message]).unwrap();
        assert!(untold_stars(&conn, &viewer()).unwrap().is_empty());
        store::change(&conn, &[stored.message], store::Change::Flagged(false)).unwrap();
        assert!(matches!(
            &untold_stars(&conn, &viewer()).unwrap()[0].1,
            StarChange::Unstarred { .. }
        ));
    }

    #[test]
    fn only_new_mail_from_people_is_announced() {
        let conn = open();
        let plain = store_mail(&conn, 1, &mail("1", "asha@x.org", ME, "Plan", &[]));
        let told = incoming(&conn, &viewer(), plain.message).unwrap().unwrap();
        assert!(told.is_mention && !told.is_direct);
        let mut news = mail("2", "shop@x.org", ME, "Sale", &[]);
        news.signs.unsubscribe = true;
        news.signs.one_click = true;
        let news = store_mail(&conn, 2, &news);
        assert_eq!(incoming(&conn, &viewer(), news.message).unwrap(), None);
        store::change(&conn, &[plain.message], store::Change::Seen(true)).unwrap();
        assert_eq!(incoming(&conn, &viewer(), plain.message).unwrap(), None);
    }
}
