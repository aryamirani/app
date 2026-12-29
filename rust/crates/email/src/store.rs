//! An account's mail on this device: `email.db` in its folder.
//!
//! A mail is stored once, by its Message-ID, however many folders it's in: `placements` says
//! where the server has it. What the user changes here (read, starred, archived, deleted) counts
//! at once and waits in `changes` until the server has it too; until then the server's own state
//! doesn't undo it. [`refresh_message`] and [`refresh_thread`] work out what is shown from both.
//!
//! A thread's id never changes. When a late mail shows that two threads are one, the newer
//! thread's id becomes another name of the older one's.

use std::{collections::HashMap, sync::Arc};

use estuary_base::{
    api::email::{EmailPerson, EmailRecipients},
    error::CoreError,
    store::Database,
};
use rusqlite::{
    Connection, OptionalExtension, Row, ToSql, params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
};
use tokio::sync::broadcast;

use crate::{
    bulk,
    imap::{Folder, Folders, Role},
    parse::{self, Attachment, Mail},
    recipients::{self, Answered, Own},
};

const MIGRATIONS: &[&str] = &[
    r"
    -- The server's folders, one for each purpose.
    CREATE TABLE folders (
        role TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        uid_validity INTEGER,
        uid_next INTEGER NOT NULL DEFAULT 1,
        modseq INTEGER,
        -- How many mails the server had in it, to notice when some are gone.
        mails INTEGER NOT NULL DEFAULT 0,
        -- Mail since then has been fetched (Unix ms); 0: all of it.
        since_ms INTEGER
    ) WITHOUT ROWID;

    CREATE TABLE threads (
        id TEXT PRIMARY KEY,
        subject TEXT NOT NULL,
        -- The subject without Re: and the like, folded.
        base TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        merged_into TEXT,
        is_muted INTEGER NOT NULL DEFAULT 0,
        is_favourite INTEGER NOT NULL DEFAULT 0,
        -- Not low priority, though it's mass mail.
        is_kept INTEGER NOT NULL DEFAULT 0,
        -- Who the user chose for the next mail (JSON), or null: everyone on the latest one.
        recipients TEXT,
        -- From here on worked out by `refresh_thread`.
        people TEXT NOT NULL DEFAULT '[]',
        latest INTEGER,
        latest_ms INTEGER,
        unread INTEGER NOT NULL DEFAULT 0,
        is_archived INTEGER NOT NULL DEFAULT 0,
        -- Mass mail, so low priority.
        is_bulk INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE INDEX threads_by_base ON threads (base, latest_ms);

    CREATE TABLE messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        message_id TEXT NOT NULL UNIQUE,
        thread TEXT NOT NULL REFERENCES threads (id),
        from_address TEXT NOT NULL,
        from_name TEXT,
        from_me INTEGER NOT NULL,
        reply_to TEXT NOT NULL DEFAULT '[]',
        to_people TEXT NOT NULL DEFAULT '[]',
        cc_people TEXT NOT NULL DEFAULT '[]',
        timestamp_ms INTEGER NOT NULL,
        subject TEXT NOT NULL,
        links TEXT NOT NULL DEFAULT '[]',
        text TEXT NOT NULL,
        html TEXT,
        attachments TEXT NOT NULL DEFAULT '[]',
        -- What the files are, as ',photo,document,', to filter a search by.
        kinds TEXT NOT NULL DEFAULT ',',
        had_quote INTEGER NOT NULL DEFAULT 0,
        is_designed INTEGER NOT NULL DEFAULT 0,
        -- Its header says that it went to many.
        looks_bulk INTEGER NOT NULL DEFAULT 0,
        is_seen INTEGER NOT NULL DEFAULT 0,
        is_flagged INTEGER NOT NULL DEFAULT 0,
        -- What the app's list of starred messages was last told.
        star_told INTEGER NOT NULL DEFAULT 0,
        in_inbox INTEGER NOT NULL DEFAULT 0,
        is_hidden INTEGER NOT NULL DEFAULT 0,
        -- The server has (or had) it.
        was_placed INTEGER NOT NULL DEFAULT 0,
        -- 0 sent (or received), 1 being sent, 2 failed.
        state INTEGER NOT NULL DEFAULT 0,
        error TEXT
    );
    CREATE INDEX messages_by_thread ON messages (thread, timestamp_ms, id);
    CREATE INDEX messages_by_sender ON messages (from_address);

    CREATE TABLE placements (
        role TEXT NOT NULL REFERENCES folders (role) ON DELETE CASCADE,
        uid INTEGER NOT NULL,
        message INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        is_seen INTEGER NOT NULL,
        is_flagged INTEGER NOT NULL,
        PRIMARY KEY (role, uid)
    ) WITHOUT ROWID;
    CREATE INDEX placements_by_message ON placements (message);

    -- Every Message-ID a thread's mails have or name, here or not.
    CREATE TABLE refs (
        message_id TEXT NOT NULL,
        thread TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        PRIMARY KEY (message_id, thread)
    ) WITHOUT ROWID;
    CREATE INDEX refs_by_thread ON refs (thread);

    CREATE TABLE people (
        address TEXT PRIMARY KEY,
        name TEXT,
        -- The user has written to them.
        is_written_to INTEGER NOT NULL DEFAULT 0,
        -- Their mail is low priority (1) or not (0), the user says; null: as its header says.
        choice INTEGER,
        last_ms INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;

    -- The account's address, and the user's others, learned from the mail they sent.
    CREATE TABLE own_addresses (address TEXT PRIMARY KEY) WITHOUT ROWID;

    -- What the user changed and the server doesn't know yet.
    CREATE TABLE changes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        message INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        value INTEGER NOT NULL,
        UNIQUE (message, kind)
    );

    -- Mail on its way out. The mail itself is a file (see `outgoing::file_of`).
    CREATE TABLE outbox (
        message INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
        recipients TEXT NOT NULL,
        stage TEXT NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        next_ms INTEGER NOT NULL DEFAULT 0
    );

    CREATE VIRTUAL TABLE messages_fts USING fts5(text, tokenize = 'unicode61 remove_diacritics 2');
    CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
        DELETE FROM messages_fts WHERE rowid = old.id;
    END;
",
    r"
    ALTER TABLE messages ADD COLUMN bcc_people TEXT NOT NULL DEFAULT '[]';
    -- It came through a list, or can be unsubscribed from.
    ALTER TABLE messages ADD COLUMN is_list INTEGER NOT NULL DEFAULT 0;
    -- The emoji (several with spaces between) if it's a reaction, and the mail it's for.
    ALTER TABLE messages ADD COLUMN reaction TEXT;
    ALTER TABLE messages ADD COLUMN reacts_to TEXT;
    -- Shown at that mail, which is here; so it's hidden itself.
    ALTER TABLE messages ADD COLUMN is_reaction INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX messages_by_target ON messages (reacts_to) WHERE reacts_to IS NOT NULL;
    -- Only in folders of the user's own: neither in the inbox nor archived.
    ALTER TABLE messages ADD COLUMN is_filed INTEGER NOT NULL DEFAULT 0;
    -- For a folder of the user's own: the folders it's in and itself, as people read them (JSON).
    ALTER TABLE folders ADD COLUMN path TEXT;
    -- What was read before didn't look for any of this: it's all read again.
    DELETE FROM outbox;
    DELETE FROM changes;
    DELETE FROM placements;
    DELETE FROM messages;
    DELETE FROM threads;
    DELETE FROM folders;
",
    r"
    -- Where a mail server names mails by long ids instead of numbers (Microsoft's), the number each
    -- goes by in `placements`. The id stays the same wherever the mail is moved.
    CREATE TABLE remote_ids (
        number INTEGER PRIMARY KEY AUTOINCREMENT,
        id TEXT NOT NULL UNIQUE
    );
    -- Such a server's word for where reading the folder goes on.
    ALTER TABLE folders ADD COLUMN cursor TEXT;
",
];

/// Mails that answer without saying which mail join a thread of the same subject this long.
const SUBJECT_JOINS_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// The most people kept for a thread.
const MAX_PEOPLE: usize = 100;

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// What the user can change about a mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Seen(bool),
    Flagged(bool),
    /// In the inbox (`false`: archived).
    Inbox(bool),
    /// Moved to the bin.
    Trash,
}

impl Change {
    fn parts(self) -> (&'static str, bool) {
        match self {
            Self::Seen(on) => ("seen", on),
            Self::Flagged(on) => ("flagged", on),
            Self::Inbox(on) => ("inbox", on),
            Self::Trash => ("trash", true),
        }
    }

    fn of(kind: &str, value: bool) -> Self {
        match kind {
            "seen" => Self::Seen(value),
            "flagged" => Self::Flagged(value),
            "inbox" => Self::Inbox(value),
            _ => Self::Trash,
        }
    }
}

/// A change the server doesn't have yet, with where it has the mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pending {
    pub(crate) id: i64,
    pub(crate) message: i64,
    pub(crate) change: Change,
    pub(crate) places: Vec<(Role, u32)>,
}

impl ToSql for Role {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.to_string().into())
    }
}

impl FromSql for Role {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::of(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

/// A folder as it was when it was last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FolderState {
    pub(crate) name: String,
    pub(crate) uid_validity: Option<u32>,
    pub(crate) uid_next: u32,
    /// With a cursor: when the newest mail seen there came, in milliseconds.
    pub(crate) modseq: Option<u64>,
    pub(crate) mails: u32,
    pub(crate) since_ms: Option<i64>,
    pub(crate) cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Flags {
    pub(crate) seen: bool,
    pub(crate) flagged: bool,
}

/// A stored mail as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MessageRow {
    pub(crate) id: i64,
    pub(crate) message_id: String,
    pub(crate) thread: String,
    pub(crate) from: EmailPerson,
    pub(crate) from_me: bool,
    pub(crate) reply_to: Vec<EmailPerson>,
    pub(crate) to: Vec<EmailPerson>,
    pub(crate) cc: Vec<EmailPerson>,
    pub(crate) bcc: Vec<EmailPerson>,
    pub(crate) timestamp_ms: i64,
    pub(crate) subject: String,
    pub(crate) links: Vec<String>,
    pub(crate) text: String,
    pub(crate) html: Option<String>,
    pub(crate) attachments: Vec<Attachment>,
    pub(crate) had_quote: bool,
    pub(crate) is_designed: bool,
    pub(crate) is_seen: bool,
    pub(crate) is_flagged: bool,
    pub(crate) is_list: bool,
    pub(crate) state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Done,
    Sending,
    Failed(String),
}

/// What [`message_row`] reads, of `messages m`.
pub(crate) const MESSAGE_COLUMNS: &str = "m.id, m.message_id, m.thread, m.from_address, \
     m.from_name, m.from_me, m.reply_to, m.to_people, m.cc_people, m.timestamp_ms, m.subject, \
     m.links, m.text, m.html, m.attachments, m.had_quote, m.is_designed, m.is_seen, \
     m.is_flagged, m.state, m.error, m.bcc_people, m.is_list";

fn json<T: serde::de::DeserializeOwned + Default>(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<T> {
    Ok(serde_json::from_str(row.get_ref(index)?.as_str()?).unwrap_or_default())
}

pub(crate) fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "[]".to_owned())
}

pub(crate) fn message_row(row: &Row<'_>) -> rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        id: row.get(0)?,
        message_id: row.get(1)?,
        thread: row.get(2)?,
        from: EmailPerson {
            address: row.get(3)?,
            name: row.get(4)?,
        },
        from_me: row.get(5)?,
        reply_to: json(row, 6)?,
        to: json(row, 7)?,
        cc: json(row, 8)?,
        timestamp_ms: row.get(9)?,
        subject: row.get(10)?,
        links: json(row, 11)?,
        text: row.get(12)?,
        html: row.get(13)?,
        attachments: json(row, 14)?,
        had_quote: row.get(15)?,
        is_designed: row.get(16)?,
        is_seen: row.get(17)?,
        is_flagged: row.get(18)?,
        state: match row.get::<_, i64>(19)? {
            0 => State::Done,
            1 => State::Sending,
            _ => State::Failed(row.get::<_, Option<String>>(20)?.unwrap_or_default()),
        },
        bcc: json(row, 21)?,
        is_list: row.get(22)?,
    })
}

/// What storing a mail did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stored {
    pub(crate) message: i64,
    pub(crate) thread: String,
    pub(crate) from_me: bool,
}

/// A mail of the user's, to keep and send.
#[derive(Debug, Clone)]
pub(crate) struct Outgoing {
    pub(crate) thread: String,
    pub(crate) mail: Mail,
    pub(crate) recipients: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// To be handed to the sending server.
    Send,
    /// It may have been sent: look for it in Sent first.
    Check,
    /// Sent, and to be put in Sent.
    Append,
    /// Sent and in Sent, which hasn't been read since.
    Done,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Check => "check",
            Self::Append => "append",
            Self::Done => "done",
        }
    }

    fn of(name: &str) -> Self {
        match name {
            "send" => Self::Send,
            "check" => Self::Check,
            "append" => Self::Append,
            _ => Self::Done,
        }
    }
}

/// A mail on its way out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutboxRow {
    pub(crate) message: i64,
    pub(crate) message_id: String,
    pub(crate) thread: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) bcc: Vec<EmailPerson>,
    pub(crate) stage: Stage,
    pub(crate) attempts: u32,
    pub(crate) next_ms: i64,
}

/// The account's database, telling which threads changed ("" when it may be any).
#[derive(Clone)]
pub(crate) struct Store {
    pub(crate) db: Database,
    changes: broadcast::Sender<Arc<str>>,
}

impl Store {
    /// `address`: the account's.
    pub(crate) async fn open(path: std::path::PathBuf, address: &str) -> Result<Self, CoreError> {
        let store = Self {
            db: Database::open(path, MIGRATIONS).await?,
            changes: broadcast::channel(256).0,
        };
        let address = address.to_owned();
        store.write(move |conn| own(conn, &address)).await?;
        Ok(store)
    }

    pub(crate) fn changes(&self) -> broadcast::Receiver<Arc<str>> {
        self.changes.subscribe()
    }

    pub(crate) fn changed(&self, thread: &str) {
        let _ = self.changes.send(thread.into());
    }

    /// Runs `work` in a transaction.
    pub(crate) async fn write<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        self.db
            .call(move |conn| {
                let tx = conn.transaction()?;
                let result = work(&tx)?;
                tx.commit()?;
                Ok(result)
            })
            .await
    }

    pub(crate) async fn read<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        self.db.call(move |conn| work(conn)).await
    }
}

// --- Folders -----------------------------------------------------------------------------------

/// Remembers the server's folders. One that's another folder now starts over, and one of the
/// user's own that's gone is forgotten.
pub(crate) fn save_folders(conn: &Connection, folders: &Folders) -> rusqlite::Result<()> {
    for Folder { name, role } in &folders.main {
        let same: Option<bool> = conn
            .query_row(
                "SELECT name = ?2 FROM folders WHERE role = ?1",
                params![role, name],
                |row| row.get(0),
            )
            .optional()?;
        if same == Some(true) {
            continue;
        }
        conn.execute("DELETE FROM folders WHERE role = ?1", [role])?;
        conn.execute(
            "INSERT INTO folders (role, name) VALUES (?1, ?2)",
            params![role, name],
        )?;
    }
    let mut known: HashMap<String, Role> = conn
        .prepare("SELECT name, role FROM folders WHERE path IS NOT NULL")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut last = known.values().max().copied();
    for folder in &folders.own {
        let role = known.remove(&folder.name).unwrap_or_else(|| {
            let role = match last {
                Some(Role::Own(number)) => Role::Own(number + 1),
                _ => Role::Own(1),
            };
            last = Some(role);
            role
        });
        conn.execute(
            "INSERT INTO folders (role, name, path) VALUES (?1, ?2, ?3)
             ON CONFLICT (role) DO UPDATE SET path = excluded.path",
            params![role, folder.name, to_json(&folder.path)],
        )?;
    }
    for gone in known.values() {
        conn.execute("DELETE FROM folders WHERE role = ?1", [gone])?;
    }
    Ok(())
}

/// The user's own folders.
pub(crate) fn own_folders(conn: &Connection) -> rusqlite::Result<Vec<Role>> {
    conn.prepare_cached("SELECT role FROM folders WHERE path IS NOT NULL ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect()
}

/// The user's own folders that mail of `thread` is in.
pub(crate) fn own_folders_of(conn: &Connection, thread: &str) -> rusqlite::Result<Vec<Role>> {
    conn.prepare_cached(
        "SELECT DISTINCT p.role FROM messages m JOIN placements p ON p.message = m.id
         JOIN folders f ON f.role = p.role
         WHERE m.thread = ?1 AND f.path IS NOT NULL",
    )?
    .query_map([thread], |row| row.get(0))?
    .collect()
}

pub(crate) fn folder(conn: &Connection, role: Role) -> rusqlite::Result<Option<FolderState>> {
    conn.query_row(
        "SELECT name, uid_validity, uid_next, modseq, mails, since_ms, cursor FROM folders
         WHERE role = ?1",
        [role],
        |row| {
            Ok(FolderState {
                name: row.get(0)?,
                uid_validity: row.get(1)?,
                uid_next: row.get(2)?,
                modseq: row
                    .get::<_, Option<i64>>(3)?
                    .and_then(|m| u64::try_from(m).ok()),
                mails: row.get(4)?,
                since_ms: row.get(5)?,
                cursor: row.get(6)?,
            })
        },
    )
    .optional()
}

pub(crate) fn save_folder(
    conn: &Connection,
    role: Role,
    state: &FolderState,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE folders SET uid_validity = ?2, uid_next = ?3, modseq = ?4, mails = ?5,
             since_ms = ?6, cursor = ?7 WHERE role = ?1",
        params![
            role,
            state.uid_validity,
            state.uid_next,
            state.modseq.and_then(|m| i64::try_from(m).ok()),
            state.mails,
            state.since_ms,
            state.cursor,
        ],
    )
    .map(drop)
}

/// The number the mail `id` goes by here, a new one if it has none yet.
pub(crate) fn number_of(conn: &Connection, id: &str) -> rusqlite::Result<u32> {
    if let Some(number) = known_number(conn, id)? {
        return Ok(number);
    }
    conn.prepare_cached("INSERT INTO remote_ids (id) VALUES (?1) RETURNING number")?
        .query_row([id], |row| row.get(0))
}

pub(crate) fn known_number(conn: &Connection, id: &str) -> rusqlite::Result<Option<u32>> {
    conn.prepare_cached("SELECT number FROM remote_ids WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()
}

/// The server's id for the mail that goes by `number` here.
pub(crate) fn remote_id(conn: &Connection, number: u32) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT id FROM remote_ids WHERE number = ?1")?
        .query_row([number], |row| row.get(0))
        .optional()
}

/// The server's ids for a mail: one for each copy of it.
pub(crate) fn remote_ids_of(conn: &Connection, message: i64) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT DISTINCT r.id FROM placements p JOIN remote_ids r ON r.number = p.uid
         WHERE p.message = ?1 ORDER BY r.number",
    )?
    .query_map([message], |row| row.get(0))?
    .collect()
}

/// Forgets the numbers of mails that are nowhere any more.
pub(crate) fn forget_remote_ids(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM remote_ids WHERE number NOT IN (SELECT uid FROM placements)",
        [],
    )
    .map(drop)
}

/// Where reading a folder goes on, and when the newest mail seen there came.
pub(crate) fn save_cursor(
    conn: &Connection,
    role: Role,
    cursor: &str,
    newest_ms: Option<i64>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE folders SET cursor = ?2, modseq = ?3 WHERE role = ?1",
        params![role, cursor, newest_ms],
    )
    .map(drop)
}

/// The server's flags of a mail in folder `role`, if it's known to be there.
pub(crate) fn flags(conn: &Connection, role: Role, uid: u32) -> rusqlite::Result<Option<Flags>> {
    conn.prepare_cached("SELECT is_seen, is_flagged FROM placements WHERE role = ?1 AND uid = ?2")?
        .query_row(params![role, uid], |row| {
            Ok(Flags {
                seen: row.get(0)?,
                flagged: row.get(1)?,
            })
        })
        .optional()
}

/// The mails in folder `role` from `since_ms` on, by when they were written.
pub(crate) fn uids_since(
    conn: &Connection,
    role: Role,
    since_ms: i64,
) -> rusqlite::Result<Vec<u32>> {
    conn.prepare_cached(
        "SELECT p.uid FROM placements p JOIN messages m ON m.id = p.message
         WHERE p.role = ?1 AND m.timestamp_ms >= ?2",
    )?
    .query_map(params![role, since_ms], |row| row.get(0))?
    .collect()
}

/// The server moved a mail to another folder, where it goes by `now`.
pub(crate) fn move_place(
    conn: &Connection,
    from: (Role, u32),
    to: (Role, u32),
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE OR REPLACE placements SET role = ?3, uid = ?4 WHERE role = ?1 AND uid = ?2",
        params![from.0, from.1, to.0, to.1],
    )
    .map(drop)
}

/// The server numbered the folder's mails anew: what was known about them is void.
pub(crate) fn forget_places(conn: &Connection, role: Role) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM placements WHERE role = ?1", [role])
        .map(drop)
}

pub(crate) fn known_uids(conn: &Connection, role: Role) -> rusqlite::Result<Vec<u32>> {
    conn.prepare_cached("SELECT uid FROM placements WHERE role = ?1 ORDER BY uid")?
        .query_map([role], |row| row.get(0))?
        .collect()
}

/// The mail is in folder `role` as `uid`. `None` if it isn't a mail known already.
pub(crate) fn place_known(
    conn: &Connection,
    role: Role,
    uid: u32,
    flags: Flags,
    message_id: &str,
) -> rusqlite::Result<Option<Stored>> {
    let Some((message, from_me)) = conn
        .prepare_cached("SELECT id, from_me FROM messages WHERE message_id = ?1")?
        .query_row([message_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?
    else {
        return Ok(None);
    };
    place(conn, role, uid, flags, message)?;
    refresh_message(conn, message)?;
    let thread = thread_of(conn, message)?;
    refresh_thread(conn, &thread)?;
    Ok(Some(Stored {
        message,
        thread,
        from_me,
    }))
}

fn place(
    conn: &Connection,
    role: Role,
    uid: u32,
    flags: Flags,
    message: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT OR REPLACE INTO placements (role, uid, message, is_seen, is_flagged)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![role, uid, message, flags.seen, flags.flagged])?;
    // The server has it: a mail being sent has arrived, whatever became of the connection.
    conn.prepare_cached(
        "UPDATE messages SET was_placed = 1, state = 0, error = NULL WHERE id = ?1",
    )?
    .execute([message])?;
    conn.prepare_cached("DELETE FROM outbox WHERE message = ?1")?
        .execute([message])?;
    Ok(())
}

/// The server's flags of the folder's mails. Returns the threads that changed.
pub(crate) fn set_flags(
    conn: &Connection,
    role: Role,
    flags: &[(u32, Flags)],
) -> rusqlite::Result<Vec<String>> {
    let mut messages = Vec::new();
    for (uid, flags) in flags {
        let changed: Option<i64> = conn
            .prepare_cached(
                "UPDATE placements SET is_seen = ?3, is_flagged = ?4
                 WHERE role = ?1 AND uid = ?2 AND (is_seen <> ?3 OR is_flagged <> ?4)
                 RETURNING message",
            )?
            .query_row(params![role, uid, flags.seen, flags.flagged], |row| {
                row.get(0)
            })
            .optional()?;
        messages.extend(changed);
    }
    refresh_messages(conn, &messages)
}

/// The folder no longer has these mails. Returns the threads that changed. The mails themselves
/// stay until [`delete_gone`]: they may have moved to another folder.
pub(crate) fn remove_places(
    conn: &Connection,
    role: Role,
    uids: &[u32],
) -> rusqlite::Result<Vec<String>> {
    let mut messages = Vec::new();
    for uid in uids {
        let message: Option<i64> = conn
            .prepare_cached(
                "DELETE FROM placements WHERE role = ?1 AND uid = ?2 RETURNING message",
            )?
            .query_row(params![role, uid], |row| row.get(0))
            .optional()?;
        messages.extend(message);
    }
    refresh_messages(conn, &messages)
}

/// Deletes the mails the server had and no longer has in any folder read here (call it when all
/// have been read). Returns them as thread and Message-ID.
pub(crate) fn delete_gone(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let gone: Vec<(i64, String, String)> = conn
        .prepare_cached(
            "SELECT id, thread, message_id FROM messages m
             WHERE was_placed AND NOT EXISTS (SELECT 1 FROM placements p WHERE p.message = m.id)",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    delete_messages(conn, gone.iter().map(|(id, ..)| *id))?;
    Ok(gone
        .into_iter()
        .map(|(_, thread, id)| (thread, id))
        .collect())
}

/// Deletes the mails from before `since_ms`, kept so far for a longer range of time.
pub(crate) fn delete_older(conn: &Connection, since_ms: i64) -> rusqlite::Result<()> {
    let old: Vec<i64> = conn
        .prepare("SELECT id FROM messages WHERE timestamp_ms < ?1 AND state = 0")?
        .query_map([since_ms], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    delete_messages(conn, old.into_iter())
}

pub(crate) fn delete_messages(
    conn: &Connection,
    messages: impl Iterator<Item = i64>,
) -> rusqlite::Result<()> {
    let mut threads = Vec::new();
    for message in messages {
        let thread: Option<String> = conn
            .prepare_cached("DELETE FROM messages WHERE id = ?1 RETURNING thread")?
            .query_row([message], |row| row.get(0))
            .optional()?;
        if let Some(thread) = thread
            && !threads.contains(&thread)
        {
            threads.push(thread);
        }
    }
    for thread in &threads {
        refresh_thread(conn, thread)?;
    }
    delete_empty_threads(conn, 0)
}

/// Deletes threads without mails, except those started after `since_ms` (or ever, for 0): a new
/// mail the user hasn't written yet.
pub(crate) fn delete_empty_threads(conn: &Connection, since_ms: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM threads WHERE merged_into IS NULL
             AND (recipients IS NULL OR created_ms < ?1)
             AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.thread = threads.id)",
        [since_ms],
    )?;
    conn.execute(
        "DELETE FROM threads WHERE merged_into IS NOT NULL
             AND merged_into NOT IN (SELECT id FROM threads)",
        [],
    )
    .map(drop)
}

// --- Mails and threads -------------------------------------------------------------------------

fn new_id() -> String {
    let mut bytes = [0u8; 10];
    if getrandom::fill(&mut bytes).is_err() {
        // Only ever compared with this account's other threads.
        bytes[..8].copy_from_slice(&now_ms().to_be_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn thread_of(conn: &Connection, message: i64) -> rusqlite::Result<String> {
    conn.prepare_cached("SELECT thread FROM messages WHERE id = ?1")?
        .query_row([message], |row| row.get(0))
}

/// The thread now known as `id` (threads can turn out to be one).
pub(crate) fn resolve(conn: &Connection, id: &str) -> rusqlite::Result<Option<String>> {
    let mut id = id.to_owned();
    for _ in 0..16 {
        let next: Option<Option<String>> = conn
            .prepare_cached("SELECT merged_into FROM threads WHERE id = ?1")?
            .query_row([&id], |row| row.get(0))
            .optional()?;
        match next {
            None => return Ok(None),
            Some(None) => return Ok(Some(id)),
            Some(Some(into)) => id = into,
        }
    }
    Ok(None)
}

/// A chat for a mail the user is about to write, or the one started for the same before.
pub(crate) fn start_thread(
    conn: &Connection,
    recipients: &EmailRecipients,
    subject: &str,
) -> rusqlite::Result<String> {
    let same: Option<String> = conn
        .query_row(
            "SELECT id FROM threads WHERE latest IS NULL AND merged_into IS NULL
                 AND recipients = ?1 AND subject = ?2",
            params![to_json(recipients), subject],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(thread) = same {
        return Ok(thread);
    }
    let thread = create_thread(conn, subject, now_ms())?;
    // As typed: "Re: x" is what a mail about "Re: x" is called.
    conn.execute(
        "UPDATE threads SET subject = ?2 WHERE id = ?1",
        params![thread, subject],
    )?;
    set_recipients(conn, &thread, Some(recipients))?;
    Ok(thread)
}

/// Unread mail in a thread, the reactions shown at its mails too.
pub(crate) fn unread(conn: &Connection, thread: &str) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(
        "SELECT id FROM messages WHERE thread = ?1 AND NOT is_seen AND NOT from_me
             AND (NOT is_hidden OR is_reaction)",
    )?
    .query_map([thread], |row| row.get(0))?
    .collect()
}

/// The thread's mails for which `condition` (on `messages`) holds, the reactions shown at them
/// too: what's done to a chat is done to all of it.
pub(crate) fn mails_where(
    conn: &Connection,
    thread: &str,
    condition: &'static str,
) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(&format!(
        "SELECT id FROM messages WHERE thread = ?1 AND (NOT is_hidden OR is_reaction) AND {condition}
         ORDER BY timestamp_ms, id"
    ))?
    .query_map([thread], |row| row.get(0))?
    .collect()
}

/// A mail and the reactions shown at it, which go with it.
pub(crate) fn with_reactions(conn: &Connection, message: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(
        "SELECT r.id FROM messages m JOIN messages r
             ON r.id = m.id OR (r.reacts_to = m.message_id AND r.is_reaction)
         WHERE m.id = ?1",
    )?
    .query_map([message], |row| row.get(0))?
    .collect()
}

/// What a chat's mails are about, without "Re:".
pub(crate) fn subject(conn: &Connection, thread: &str) -> rusqlite::Result<String> {
    conn.prepare_cached("SELECT subject FROM threads WHERE id = ?1")?
        .query_row([thread], |row| row.get(0))
}

/// What the next mail in a thread answers (`reply_to`, or the latest one there is) and who it
/// goes to.
pub(crate) fn next_mail(
    conn: &Connection,
    thread: &str,
    reply_to: Option<MessageRow>,
) -> rusqlite::Result<(Option<MessageRow>, EmailRecipients)> {
    let custom: Option<String> = conn
        .prepare_cached("SELECT recipients FROM threads WHERE id = ?1")?
        .query_row([thread], |row| row.get(0))
        .optional()?
        .flatten();
    let answered = match reply_to {
        Some(row) => Some(row),
        None => conn
            .prepare_cached(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages m
                 WHERE m.thread = ?1 AND NOT m.is_hidden AND m.state <> 2
                 ORDER BY m.timestamp_ms DESC, m.id DESC LIMIT 1"
            ))?
            .query_row([thread], message_row)
            .optional()?,
    };
    let recipients = match (custom, &answered) {
        (Some(custom), _) => {
            let mut chosen: EmailRecipients = serde_json::from_str(&custom).unwrap_or_default();
            name_people(conn, &mut chosen.to)?;
            name_people(conn, &mut chosen.cc)?;
            name_people(conn, &mut chosen.bcc)?;
            chosen
        }
        (None, Some(row)) => everyone_on(conn, row)?,
        (None, None) => EmailRecipients::default(),
    };
    Ok((answered, recipients))
}

/// Who an answer to `row` goes to, if the user doesn't choose.
pub(crate) fn everyone_on(
    conn: &Connection,
    row: &MessageRow,
) -> rusqlite::Result<EmailRecipients> {
    let answered = Answered {
        from_me: row.from_me,
        from: &row.from,
        reply_to: &row.reply_to,
        to: &row.to,
        cc: &row.cc,
        bcc: &row.bcc,
    };
    let mut recipients = recipients::reply_all(answered, &own_addresses(conn)?);
    name_people(conn, &mut recipients.to)?;
    name_people(conn, &mut recipients.cc)?;
    name_people(conn, &mut recipients.bcc)?;
    Ok(recipients)
}

/// What the user reacted to a mail with.
pub(crate) fn own_reactions(conn: &Connection, message_id: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT reaction FROM messages WHERE reacts_to = ?1 AND is_reaction AND from_me",
    )?
    .query_map([message_id], |row| row.get(0))?
    .collect()
}

/// What someone calls themselves in their mails.
pub(crate) fn name_of(conn: &Connection, address: &str) -> rusqlite::Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT name FROM people WHERE address = ?1")?
        .query_row([address], |row| row.get(0))
        .optional()?
        .flatten())
}

/// Names those of `people` who are there by their address alone, if their name is known.
pub(crate) fn name_people(conn: &Connection, people: &mut [EmailPerson]) -> rusqlite::Result<()> {
    for person in people.iter_mut().filter(|person| person.name.is_none()) {
        person.name = name_of(conn, &person.address)?;
    }
    Ok(())
}

/// Gives up on a mail that isn't sent yet; `false` if there's none.
pub(crate) fn discard(conn: &Connection, message: i64) -> rusqlite::Result<bool> {
    let waits: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND state <> 0)",
        [message],
        |row| row.get(0),
    )?;
    if waits {
        delete_messages(conn, std::iter::once(message))?;
    }
    Ok(waits)
}

pub(crate) fn create_thread(
    conn: &Connection,
    subject: &str,
    created_ms: i64,
) -> rusqlite::Result<String> {
    let id = new_id();
    conn.prepare_cached(
        "INSERT INTO threads (id, subject, base, created_ms) VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![
        id,
        parse::plain_subject(subject),
        parse::base_subject(subject),
        created_ms
    ])?;
    Ok(id)
}

/// The thread `mail` belongs in, made if there's none. The mails it names decide, as long as the
/// subject is still the same; a mail that names two threads makes them one.
fn thread_for(conn: &Connection, mail: &Mail, timestamp_ms: i64) -> rusqlite::Result<String> {
    let base = parse::base_subject(&mail.subject);
    let mut threads: Vec<(i64, String)> = Vec::new();
    // Its own id first: a later mail may have named it already.
    for id in std::iter::once(&mail.id).chain(&mail.links) {
        let found: Vec<(i64, String)> = conn
            .prepare_cached(
                "SELECT t.created_ms, t.id FROM refs r JOIN threads t ON t.id = r.thread
                 WHERE r.message_id = ?1 AND t.base = ?2 AND t.merged_into IS NULL",
            )?
            .query_map(params![id, base], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for thread in found {
            if !threads.contains(&thread) {
                threads.push(thread);
            }
        }
    }
    if threads.is_empty() && mail.links.is_empty() && parse::is_answer(&mail.subject) {
        threads.extend(by_subject(conn, mail, &base, timestamp_ms)?);
    }
    threads.sort_unstable();
    let mut threads = threads.into_iter().map(|(_, id)| id);
    let thread = match threads.next() {
        Some(thread) => thread,
        None => create_thread(conn, &mail.subject, now_ms())?,
    };
    for other in threads {
        merge(conn, &thread, &other)?;
    }
    for id in std::iter::once(&mail.id).chain(&mail.links) {
        conn.prepare_cached("INSERT OR IGNORE INTO refs (message_id, thread) VALUES (?1, ?2)")?
            .execute(params![id, thread])?;
    }
    Ok(thread)
}

/// For an answer that doesn't say to what: the thread of that subject with the same people.
fn by_subject(
    conn: &Connection,
    mail: &Mail,
    base: &str,
    timestamp_ms: i64,
) -> rusqlite::Result<Option<(i64, String)>> {
    let recent: Vec<(i64, String, String)> = conn
        .prepare_cached(
            "SELECT created_ms, id, people FROM threads
             WHERE base = ?1 AND merged_into IS NULL AND latest_ms BETWEEN ?2 AND ?3
             ORDER BY latest_ms DESC LIMIT 5",
        )?
        .query_map(
            params![
                base,
                timestamp_ms - SUBJECT_JOINS_MS,
                timestamp_ms + SUBJECT_JOINS_MS
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(recent.into_iter().find_map(|(created, id, people)| {
        let people: Vec<EmailPerson> = serde_json::from_str(&people).unwrap_or_default();
        mail.from
            .iter()
            .chain(&mail.to)
            .chain(&mail.cc)
            .any(|person| people.iter().any(|p| p.address == person.address))
            .then_some((created, id))
    }))
}

/// `gone` is the same conversation as `kept`.
fn merge(conn: &Connection, kept: &str, gone: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE messages SET thread = ?1 WHERE thread = ?2",
        params![kept, gone],
    )?;
    conn.execute(
        "UPDATE OR IGNORE refs SET thread = ?1 WHERE thread = ?2",
        params![kept, gone],
    )?;
    conn.execute("DELETE FROM refs WHERE thread = ?1", [gone])?;
    conn.execute(
        "UPDATE threads SET is_muted = max(threads.is_muted, o.is_muted),
             is_favourite = max(threads.is_favourite, o.is_favourite),
             is_kept = max(threads.is_kept, o.is_kept),
             recipients = coalesce(threads.recipients, o.recipients)
         FROM threads o WHERE threads.id = ?1 AND o.id = ?2",
        params![kept, gone],
    )?;
    conn.execute(
        "UPDATE threads SET merged_into = ?1, latest = NULL, recipients = NULL WHERE id = ?2",
        params![kept, gone],
    )
    .map(drop)
}

/// `address` is the user's.
fn own(conn: &Connection, address: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO own_addresses (address) VALUES (?1)",
        [address],
    )
    .map(drop)
}

pub(crate) fn own_addresses(conn: &Connection) -> rusqlite::Result<Own> {
    let own: Vec<String> = conn
        .prepare_cached("SELECT address FROM own_addresses")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Own::new(own.iter().map(String::as_str)))
}

/// When a mail counts as written: by its sender's clock, unless that's ahead of when it arrived.
fn timestamp(mail: &Mail, arrived_ms: Option<i64>) -> i64 {
    const TOO_OLD_MS: i64 = 631_152_000_000; // 1990
    let written = mail.date_ms.filter(|ms| *ms > TOO_OLD_MS);
    match (written, arrived_ms) {
        (Some(written), Some(arrived)) if written > arrived + 10 * 60 * 1000 => arrived,
        (Some(written), _) => written.min(now_ms()),
        (None, Some(arrived)) => arrived,
        (None, None) => now_ms(),
    }
}

/// Stores a mail found in folder `role`.
pub(crate) fn insert_mail(
    conn: &Connection,
    role: Role,
    uid: u32,
    flags: Flags,
    arrived_ms: Option<i64>,
    mail: &Mail,
) -> rusqlite::Result<Stored> {
    let known = own_addresses(conn)?;
    let sender = mail.from.as_ref().map_or("", |p| p.address.as_str());
    let from_me = role == Role::Sent || known.has(sender);
    if from_me && !sender.is_empty() && !known.has(sender) {
        // Sent by the user from another of their addresses.
        own(conn, sender)?;
        conn.execute(
            "UPDATE messages SET from_me = 1 WHERE from_address = ?1",
            [sender],
        )?;
    }
    let stored = insert(
        conn,
        mail,
        timestamp(mail, arrived_ms),
        from_me,
        None,
        State::Done,
    )?;
    place(conn, role, uid, flags, stored.message)?;
    refresh_message(conn, stored.message)?;
    // Reactions to it may have been read first.
    let reactions: Vec<i64> = conn
        .prepare_cached("SELECT id FROM messages WHERE reacts_to = ?1")?
        .query_map([&mail.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for reaction in reactions {
        refresh_message(conn, reaction)?;
    }
    refresh_thread(conn, &stored.thread)?;
    Ok(stored)
}

/// Stores a mail the user is sending, in the thread it's written in.
pub(crate) fn insert_outgoing(conn: &Connection, outgoing: &Outgoing) -> rusqlite::Result<Stored> {
    let mail = &outgoing.mail;
    let timestamp_ms = mail.date_ms.unwrap_or_else(now_ms);
    let stored = insert(
        conn,
        mail,
        timestamp_ms,
        true,
        Some(&outgoing.thread),
        State::Sending,
    )?;
    conn.execute(
        "INSERT INTO outbox (message, recipients, stage) VALUES (?1, ?2, 'send')",
        params![stored.message, to_json(&outgoing.recipients)],
    )?;
    if mail.reaction.is_none() {
        // The choice was for this mail.
        conn.execute(
            "UPDATE threads SET recipients = NULL WHERE id = ?1",
            [&stored.thread],
        )?;
    }
    refresh_message(conn, stored.message)?;
    refresh_thread(conn, &stored.thread)?;
    Ok(stored)
}

fn insert(
    conn: &Connection,
    mail: &Mail,
    timestamp_ms: i64,
    from_me: bool,
    thread: Option<&str>,
    state: State,
) -> rusqlite::Result<Stored> {
    let thread = match thread {
        Some(thread) => {
            for id in std::iter::once(&mail.id).chain(&mail.links) {
                conn.execute(
                    "INSERT OR IGNORE INTO refs (message_id, thread) VALUES (?1, ?2)",
                    params![id, thread],
                )?;
            }
            thread.to_owned()
        }
        None => thread_for(conn, mail, timestamp_ms)?,
    };
    let unknown = EmailPerson {
        address: String::new(),
        name: None,
    };
    let from = mail.from.as_ref().unwrap_or(&unknown);
    let mut kinds: Vec<&str> = mail
        .attachments
        .iter()
        .map(|file| match file.kind() {
            estuary_base::api::types::MediaKind::Image if file.mimetype == "image/gif" => "gif",
            estuary_base::api::types::MediaKind::Image => "photo",
            estuary_base::api::types::MediaKind::Video => "video",
            estuary_base::api::types::MediaKind::Audio => "audio",
            _ => "document",
        })
        .collect();
    if !mail.text.is_empty() {
        kinds.push("text");
    }
    let kinds = format!(",{},", kinds.join(","));
    conn.prepare_cached(
        "INSERT INTO messages (message_id, thread, from_address, from_name, from_me, reply_to,
             to_people, cc_people, timestamp_ms, subject, links, text, html, attachments, kinds,
             had_quote, is_designed, looks_bulk, state, bcc_people, is_list, reaction, reacts_to)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
             ?19, ?20, ?21, ?22, ?23)",
    )?
    .execute(params![
        mail.id,
        thread,
        from.address,
        from.name,
        from_me,
        to_json(&mail.reply_to),
        to_json(&mail.to),
        to_json(&mail.cc),
        timestamp_ms,
        mail.subject,
        to_json(&mail.links),
        mail.text,
        mail.html,
        to_json(&mail.attachments),
        kinds,
        mail.had_quote,
        mail.is_designed,
        !from_me && bulk::is_bulk(&mail.signs, &from.address),
        i64::from(state != State::Done),
        to_json(&mail.bcc),
        mail.signs.list || mail.signs.unsubscribe || mail.signs.discussion,
        mail.reaction,
        mail.reaction.as_ref().and(mail.links.first()),
    ])?;
    let message = conn.last_insert_rowid();
    let mut searched = mail.text.clone();
    for file in &mail.attachments {
        searched.push('\n');
        searched.push_str(&file.name);
    }
    conn.prepare_cached("INSERT INTO messages_fts (rowid, text) VALUES (?1, ?2)")?
        .execute(params![message, searched])?;
    let known = std::iter::once(from)
        .chain(&mail.to)
        .chain(&mail.cc)
        .chain(&mail.bcc);
    for person in known.filter(|p| !p.address.is_empty()) {
        conn.prepare_cached(
            "INSERT INTO people (address, name, last_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET
                 name = CASE WHEN excluded.name IS NOT NULL AND excluded.last_ms >= last_ms
                     THEN excluded.name ELSE coalesce(name, excluded.name) END,
                 last_ms = max(last_ms, excluded.last_ms)",
        )?
        .execute(params![person.address, person.name, timestamp_ms])?;
    }
    if from_me {
        for person in mail.to.iter().chain(&mail.cc).chain(&mail.bcc) {
            let first_time = conn
                .prepare_cached(
                    "UPDATE people SET is_written_to = 1 WHERE address = ?1 AND NOT is_written_to",
                )?
                .execute([&person.address])?
                > 0;
            if first_time {
                // Someone the user writes to belongs in Chats.
                refresh_threads_of(conn, &person.address)?;
            }
        }
    }
    Ok(Stored {
        message,
        thread,
        from_me,
    })
}

/// Works out threads with mail from `address` again.
fn refresh_threads_of(conn: &Connection, address: &str) -> rusqlite::Result<Vec<String>> {
    let threads: Vec<String> = conn
        .prepare_cached("SELECT DISTINCT thread FROM messages WHERE from_address = ?1")?
        .query_map([address], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for thread in &threads {
        refresh_thread(conn, thread)?;
    }
    Ok(threads)
}

/// Makes all mail from `address` low priority, or not.
pub(crate) fn choose_sender(conn: &Connection, address: &str, low: bool) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO people (address, choice) VALUES (?1, ?2)
         ON CONFLICT (address) DO UPDATE SET choice = excluded.choice",
        params![address, low],
    )?;
    if low {
        conn.execute(
            "UPDATE threads SET is_kept = 0
             WHERE id IN (SELECT thread FROM messages WHERE from_address = ?1)",
            [address],
        )?;
    }
    refresh_threads_of(conn, address).map(drop)
}

/// Keeps a thread from being low priority as mass mail or for the folder it's in, or no longer.
pub(crate) fn keep_in_chats(conn: &Connection, thread: &str, kept: bool) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE threads SET is_kept = ?2 WHERE id = ?1",
        params![thread, kept],
    )?;
    refresh_thread(conn, thread)
}

/// Whether a thread is low priority as mass mail.
pub(crate) fn is_bulk(conn: &Connection, thread: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT is_bulk FROM threads WHERE id = ?1",
        [thread],
        |row| row.get(0),
    )
}

/// Works out what's shown of a mail: what the user did last, else what the server says (the
/// inbox's word counts most: other folders can have copies of their own).
pub(crate) fn refresh_message(conn: &Connection, message: i64) -> rusqlite::Result<()> {
    // A reaction is shown at its mail once that's here, and stays so if the mail goes. One that
    // couldn't be sent shows as a mail, to be sent again or given up.
    conn.prepare_cached(
        "UPDATE messages SET is_reaction = reaction IS NOT NULL AND state <> 2
             AND NOT EXISTS (SELECT 1 FROM changes WHERE message = ?1 AND kind = 'trash')
             AND (is_reaction OR EXISTS (
                 SELECT 1 FROM messages t
                 WHERE t.message_id = messages.reacts_to AND t.reaction IS NULL))
         WHERE id = ?1 AND reaction IS NOT NULL",
    )?
    .execute([message])?;
    conn.prepare_cached(
        "UPDATE messages SET
             is_seen = coalesce(
                 (SELECT value FROM changes WHERE message = ?1 AND kind = 'seen'),
                 (SELECT is_seen FROM placements WHERE message = ?1
                  ORDER BY role <> 'inbox', is_seen DESC LIMIT 1),
                 is_seen),
             is_flagged = coalesce(
                 (SELECT value FROM changes WHERE message = ?1 AND kind = 'flagged'),
                 (SELECT is_flagged FROM placements WHERE message = ?1
                  ORDER BY role <> 'inbox', is_flagged DESC LIMIT 1),
                 is_flagged),
             in_inbox = coalesce(
                 (SELECT value FROM changes WHERE message = ?1 AND kind = 'inbox'),
                 EXISTS (SELECT 1 FROM placements WHERE message = ?1 AND role = 'inbox')),
             is_filed = coalesce(
                 (SELECT NOT max(role IN ('inbox', 'archive')) AND max(role GLOB 'own*')
                  FROM placements WHERE message = ?1), 0),
             is_hidden = is_reaction
                 OR EXISTS (SELECT 1 FROM changes WHERE message = ?1 AND kind = 'trash')
         WHERE id = ?1",
    )?
    .execute([message])
    .map(drop)
}

/// Works out mails and their threads again. Returns the threads.
fn refresh_messages(conn: &Connection, messages: &[i64]) -> rusqlite::Result<Vec<String>> {
    let mut threads = Vec::new();
    for message in messages {
        refresh_message(conn, *message)?;
        let thread = thread_of(conn, *message)?;
        if !threads.contains(&thread) {
            threads.push(thread);
        }
    }
    for thread in &threads {
        refresh_thread(conn, thread)?;
    }
    Ok(threads)
}

/// Works out a thread's line in the chat list from its mails.
pub(crate) fn refresh_thread(conn: &Connection, thread: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE threads SET
             latest = (SELECT id FROM messages WHERE thread = ?1 AND NOT is_hidden
                       ORDER BY timestamp_ms DESC, id DESC LIMIT 1),
             latest_ms = (SELECT max(timestamp_ms) FROM messages
                          WHERE thread = ?1 AND NOT is_hidden),
             unread = (SELECT count(*) FROM messages
                       WHERE thread = ?1 AND NOT is_hidden AND NOT is_seen AND NOT from_me),
             -- Archived: there was mail for the user, and none of it is in the inbox any more.
             -- What's in a folder of their own stays there when they want to see it in Chats.
             is_archived = coalesce(
                 (SELECT NOT max(in_inbox OR (is_kept AND is_filed)) FROM messages
                  WHERE thread = ?1 AND NOT is_hidden AND NOT from_me), 0),
             -- All of it is mass mail, and the user hasn't answered.
             is_bulk = NOT is_kept AND coalesce(
                 (SELECT NOT max(from_me OR NOT coalesce(
                      p.choice, m.looks_bulk AND NOT coalesce(p.is_written_to, 0)))
                  FROM messages m LEFT JOIN people p ON p.address = m.from_address
                  WHERE m.thread = ?1 AND NOT m.is_hidden), 0)
         WHERE id = ?1",
    )?
    .execute([thread])?;
    // Everyone in it but the user, who wrote first.
    let mut people: Vec<EmailPerson> = Vec::new();
    let mut names = conn.prepare_cached(
        "SELECT from_address, from_name, from_me, to_people, cc_people, bcc_people FROM messages
         WHERE thread = ?1 AND NOT is_hidden ORDER BY from_me, timestamp_ms",
    )?;
    let mut rows = names.query([thread])?;
    let mut mentioned = Vec::new();
    let mut unseen = Vec::new();
    while let Some(row) = rows.next()? {
        if people.len() >= MAX_PEOPLE {
            break;
        }
        let from_me: bool = row.get(2)?;
        if !from_me {
            add_person(
                &mut people,
                EmailPerson {
                    address: row.get(0)?,
                    name: row.get(1)?,
                },
            );
        }
        mentioned.extend(json::<Vec<EmailPerson>>(row, 3)?);
        mentioned.extend(json::<Vec<EmailPerson>>(row, 4)?);
        if from_me {
            unseen.extend(json::<Vec<EmailPerson>>(row, 5)?);
        }
    }
    let own = own_addresses(conn)?;
    let mut add_others = |group: Vec<EmailPerson>| {
        for person in group {
            if people.len() < MAX_PEOPLE && !own.has(&person.address) {
                add_person(&mut people, person);
            }
        }
        people.is_empty()
    };
    // Those who got a mail unseen are only the chat's people when nobody else is.
    if add_others(mentioned) {
        add_others(unseen);
    }
    name_people(conn, &mut people)?;
    conn.prepare_cached("UPDATE threads SET people = ?2 WHERE id = ?1")?
        .execute(params![thread, to_json(&people)])
        .map(drop)
}

fn add_person(people: &mut Vec<EmailPerson>, person: EmailPerson) {
    if person.address.is_empty() {
        return;
    }
    match people.iter_mut().find(|p| p.address == person.address) {
        Some(known) => known.name = known.name.take().or(person.name),
        None => people.push(person),
    }
}

// --- What the user changes ---------------------------------------------------------------------

/// Changes mails, here at once and on the server when it's reached. Returns their threads.
pub(crate) fn change(
    conn: &Connection,
    messages: &[i64],
    change: Change,
) -> rusqlite::Result<Vec<String>> {
    let (kind, value) = change.parts();
    for message in messages {
        conn.prepare_cached(
            "INSERT INTO changes (message, kind, value) VALUES (?1, ?2, ?3)
             ON CONFLICT (message, kind) DO UPDATE SET value = excluded.value",
        )?
        .execute(params![message, kind, value])?;
    }
    refresh_messages(conn, messages)
}

/// What the server still has to be told, for mails it has.
pub(crate) fn pending(conn: &Connection) -> rusqlite::Result<Vec<Pending>> {
    let mut pending: Vec<Pending> = Vec::new();
    let mut stmt = conn.prepare_cached(
        "SELECT c.id, c.message, c.kind, c.value, p.role, p.uid
         FROM changes c JOIN placements p ON p.message = c.message ORDER BY c.id, p.role",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let place = (row.get(4)?, row.get(5)?);
        match pending.last_mut().filter(|last| last.id == id) {
            Some(last) => last.places.push(place),
            None => pending.push(Pending {
                id,
                message: row.get(1)?,
                change: Change::of(row.get_ref(2)?.as_str()?, row.get(3)?),
                places: vec![place],
            }),
        }
    }
    Ok(pending)
}

/// The server has `done` (or, `refused`, won't). A change made anew meanwhile stays pending.
pub(crate) fn settle(
    conn: &Connection,
    done: &[Pending],
    refused: bool,
) -> rusqlite::Result<Vec<String>> {
    let mut messages = Vec::new();
    let mut trashed = Vec::new();
    for item in done {
        let (_, value) = item.change.parts();
        conn.execute(
            "DELETE FROM changes WHERE id = ?1 AND value = ?2",
            params![item.id, value],
        )?;
        if !refused {
            match item.change {
                Change::Seen(on) => {
                    conn.execute(
                        "UPDATE placements SET is_seen = ?2 WHERE message = ?1",
                        params![item.message, on],
                    )?;
                }
                Change::Flagged(on) => {
                    conn.execute(
                        "UPDATE placements SET is_flagged = ?2 WHERE message = ?1",
                        params![item.message, on],
                    )?;
                }
                // Its new place shows when that folder is read.
                Change::Inbox(false) => {
                    conn.execute(
                        "DELETE FROM placements WHERE message = ?1 AND role = 'inbox'",
                        [item.message],
                    )?;
                }
                Change::Inbox(true) => {}
                Change::Trash => {
                    trashed.push(item.message);
                    continue;
                }
            }
        }
        messages.push(item.message);
    }
    let threads = refresh_messages(conn, &messages)?;
    delete_messages(conn, trashed.into_iter())?;
    Ok(threads)
}

/// Who the next mail goes to; `None`: everyone on the latest one.
pub(crate) fn set_recipients(
    conn: &Connection,
    thread: &str,
    recipients: Option<&EmailRecipients>,
) -> rusqlite::Result<()> {
    // Before the first mail, they are the chat's people.
    let people = recipients.map(|r| recipients::everyone(r).cloned().collect::<Vec<_>>());
    conn.execute(
        "UPDATE threads SET recipients = ?2,
             people = CASE WHEN latest IS NULL THEN coalesce(?3, people) ELSE people END
         WHERE id = ?1",
        params![
            thread,
            recipients.map(to_json),
            people.as_ref().map(to_json)
        ],
    )
    .map(drop)
}

// --- Outbox ------------------------------------------------------------------------------------

pub(crate) fn outbox(conn: &Connection) -> rusqlite::Result<Vec<OutboxRow>> {
    conn.prepare_cached(
        "SELECT o.message, m.message_id, m.thread, o.recipients, o.stage, o.attempts, o.next_ms,
             m.bcc_people
         FROM outbox o JOIN messages m ON m.id = o.message
         WHERE m.state <> 2 AND o.stage <> 'done' ORDER BY o.message",
    )?
    .query_map([], |row| {
        Ok(OutboxRow {
            message: row.get(0)?,
            message_id: row.get(1)?,
            thread: row.get(2)?,
            recipients: json(row, 3)?,
            stage: Stage::of(row.get_ref(4)?.as_str()?),
            attempts: row.get(5)?,
            next_ms: row.get(6)?,
            bcc: json(row, 7)?,
        })
    })?
    .collect()
}

pub(crate) fn set_stage(conn: &Connection, message: i64, stage: Stage) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE outbox SET stage = ?2, attempts = 0, next_ms = 0 WHERE message = ?1",
        params![message, stage.name()],
    )?;
    if matches!(stage, Stage::Append | Stage::Done) {
        conn.execute(
            "UPDATE messages SET state = 0, error = NULL WHERE id = ?1",
            [message],
        )?;
    }
    Ok(())
}

/// Try again at `next_ms`.
pub(crate) fn postpone(conn: &Connection, message: i64, next_ms: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE outbox SET attempts = attempts + 1, next_ms = ?2 WHERE message = ?1",
        params![message, next_ms],
    )
    .map(drop)
}

pub(crate) fn fail(conn: &Connection, message: i64, why: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE messages SET state = 2, error = ?2 WHERE id = ?1",
        params![message, why],
    )?;
    refresh_messages(conn, &[message]).map(drop)
}

/// The mails a thread names that aren't here.
pub(crate) fn missing_mails(conn: &Connection, thread: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT r.message_id FROM refs r
         WHERE r.thread = ?1 AND NOT EXISTS (
             SELECT 1 FROM messages m WHERE m.message_id = r.message_id)",
    )?
    .query_map([thread], |row| row.get(0))?
    .collect()
}

/// Where the server has a mail, the place it's likeliest to still be first: folder and UID.
pub(crate) fn places(conn: &Connection, message: i64) -> rusqlite::Result<Vec<(String, u32)>> {
    conn.prepare_cached(
        "SELECT f.name, p.uid FROM placements p JOIN folders f ON f.role = p.role
         WHERE p.message = ?1 ORDER BY p.role <> 'archive', p.role",
    )?
    .query_map([message], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// The connection is back: mail that waits goes now.
pub(crate) fn hurry_outbox(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("UPDATE outbox SET next_ms = 0", []).map(drop)
}

/// Sends a mail that failed again; `false` if there's none.
pub(crate) fn retry(conn: &Connection, message: i64) -> rusqlite::Result<bool> {
    let failed = conn.execute(
        "UPDATE messages SET state = 1, error = NULL WHERE id = ?1 AND state = 2",
        [message],
    )? > 0;
    if failed {
        conn.execute(
            "UPDATE outbox SET stage = 'send', attempts = 0, next_ms = 0 WHERE message = ?1",
            [message],
        )?;
        refresh_messages(conn, &[message])?;
    }
    Ok(failed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn open() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for migration in MIGRATIONS {
            conn.execute_batch(migration).unwrap();
        }
        let folder = |name: &str, role| Folder {
            name: name.to_owned(),
            role,
        };
        let main = vec![
            folder("INBOX", Role::Inbox),
            folder("Sent", Role::Sent),
            folder("Archive", Role::Archive),
        ];
        let folders = Folders {
            main,
            ..Folders::default()
        };
        save_folders(&conn, &folders).unwrap();
        own(&conn, ME).unwrap();
        conn
    }

    fn person(address: &str) -> EmailPerson {
        EmailPerson {
            address: address.to_owned(),
            name: None,
        }
    }

    pub(crate) fn mail(id: &str, from: &str, to: &str, subject: &str, links: &[&str]) -> Mail {
        Mail {
            id: id.to_owned(),
            links: links.iter().map(|l| (*l).to_owned()).collect(),
            subject: subject.to_owned(),
            from: Some(person(from)),
            to: vec![person(to)],
            text: format!("text of {id}"),
            ..Mail::default()
        }
    }

    pub(crate) const ME: &str = "me@example.org";
    const NEW: Flags = Flags {
        seen: false,
        flagged: false,
    };

    fn store(conn: &Connection, role: Role, uid: u32, mail: &Mail) -> Stored {
        let arrived = 1_700_000_000_000 + i64::from(uid) * 60_000;
        insert_mail(conn, role, uid, NEW, Some(arrived), mail).unwrap()
    }

    fn column<T: rusqlite::types::FromSql>(conn: &Connection, thread: &str, name: &str) -> T {
        conn.query_row(
            &format!("SELECT {name} FROM threads WHERE id = ?1"),
            [thread],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn answers_join_their_thread_in_any_order() {
        let conn = open();
        let answer = store(
            &conn,
            Role::Inbox,
            2,
            &mail("2", "asha@x.org", ME, "Re: Lunch", &["1"]),
        );
        // The first mail arrives after the answer to it.
        let first = store(
            &conn,
            Role::Inbox,
            3,
            &mail("1", "ravi@x.org", ME, "Lunch", &[]),
        );
        assert_eq!(first.thread, answer.thread);
        // Another conversation about lunch, and another subject in the same one.
        let other = store(
            &conn,
            Role::Inbox,
            4,
            &mail("9", "zoe@x.org", ME, "Lunch", &[]),
        );
        assert_ne!(other.thread, first.thread);
        let renamed = store(
            &conn,
            Role::Inbox,
            5,
            &mail("5", "asha@x.org", ME, "Dinner", &["2", "1"]),
        );
        assert_ne!(renamed.thread, first.thread);
        assert_eq!(column::<String>(&conn, &first.thread, "subject"), "Lunch");
    }

    #[test]
    fn a_late_mail_joins_two_threads() {
        let conn = open();
        let a = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Plan", &[]),
        );
        let b = store(
            &conn,
            Role::Inbox,
            2,
            &mail("3", "ravi@x.org", ME, "Re: Plan", &["2"]),
        );
        assert_ne!(a.thread, b.thread);
        let link = store(
            &conn,
            Role::Inbox,
            3,
            &mail("2", "asha@x.org", ME, "Re: Plan", &["1"]),
        );
        let one = resolve(&conn, &a.thread).unwrap().unwrap();
        assert_eq!(resolve(&conn, &b.thread).unwrap().unwrap(), one);
        assert_eq!(link.thread, one);
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM messages WHERE thread = ?1",
                [&one],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 3);
        assert_eq!(column::<u32>(&conn, &one, "unread"), 3);
    }

    #[test]
    fn answers_that_name_no_mail_go_by_subject_and_people() {
        let conn = open();
        let first = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        let answer = store(
            &conn,
            Role::Inbox,
            2,
            &mail("2", "asha@x.org", ME, "RE: Lunch", &[]),
        );
        assert_eq!(answer.thread, first.thread);
        let stranger = store(
            &conn,
            Role::Inbox,
            3,
            &mail("3", "spam@y.org", "x@y.org", "RE: Lunch", &[]),
        );
        assert_ne!(stranger.thread, first.thread);
    }

    #[test]
    fn archived_is_out_of_the_inbox() {
        let conn = open();
        let stored = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        assert!(!column::<bool>(&conn, &stored.thread, "is_archived"));
        // Archived elsewhere: it shows in the archive, then is gone from the inbox.
        assert!(
            place_known(&conn, Role::Archive, 7, NEW, "1")
                .unwrap()
                .is_some()
        );
        assert!(!column::<bool>(&conn, &stored.thread, "is_archived"));
        remove_places(&conn, Role::Inbox, &[1]).unwrap();
        assert!(column::<bool>(&conn, &stored.thread, "is_archived"));
        assert!(delete_gone(&conn).unwrap().is_empty());
        // What the user only wrote isn't archived.
        let sent = store(
            &conn,
            Role::Sent,
            1,
            &mail("s", ME, "ravi@x.org", "Hello", &[]),
        );
        assert!(!column::<bool>(&conn, &sent.thread, "is_archived"));
        // Gone from every folder.
        remove_places(&conn, Role::Archive, &[7]).unwrap();
        assert_eq!(
            delete_gone(&conn).unwrap(),
            [(stored.thread.clone(), "1".to_owned())]
        );
        assert_eq!(resolve(&conn, &stored.thread).unwrap(), None);
    }

    #[test]
    fn what_the_user_did_holds_until_the_server_knows() {
        let conn = open();
        let stored = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        let unread = || column::<u32>(&conn, &stored.thread, "unread");
        assert_eq!(unread(), 1);
        change(&conn, &[stored.message], Change::Seen(true)).unwrap();
        assert_eq!(unread(), 0);
        // The server, not told yet, still says unread.
        set_flags(
            &conn,
            Role::Inbox,
            &[(
                1,
                Flags {
                    seen: false,
                    flagged: true,
                },
            )],
        )
        .unwrap();
        assert_eq!(unread(), 0);
        let waiting = pending(&conn).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].places, [(Role::Inbox, 1)]);
        settle(&conn, &waiting, false).unwrap();
        assert_eq!(unread(), 0);
        assert!(pending(&conn).unwrap().is_empty());
        // Marked unread elsewhere, later.
        set_flags(&conn, Role::Inbox, &[(1, NEW)]).unwrap();
        assert_eq!(unread(), 1);
    }

    #[test]
    fn changing_ones_mind_isnt_lost() {
        let conn = open();
        let stored = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        change(&conn, &[stored.message], Change::Seen(true)).unwrap();
        let telling = pending(&conn).unwrap();
        // While the server is being told, the user marks it unread again.
        change(&conn, &[stored.message], Change::Seen(false)).unwrap();
        settle(&conn, &telling, false).unwrap();
        assert_eq!(column::<u32>(&conn, &stored.thread, "unread"), 1);
        assert_eq!(pending(&conn).unwrap()[0].change, Change::Seen(false));
    }

    #[test]
    fn deleting_hides_at_once_and_comes_back_if_refused() {
        let conn = open();
        let stored = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        let latest = || column::<Option<i64>>(&conn, &stored.thread, "latest");
        change(&conn, &[stored.message], Change::Trash).unwrap();
        assert_eq!(latest(), None);
        settle(&conn, &pending(&conn).unwrap(), true).unwrap();
        assert_eq!(latest(), Some(stored.message));
    }

    #[test]
    fn deleted_mail_is_gone_once_the_server_agrees() {
        let conn = open();
        let stored = store(
            &conn,
            Role::Inbox,
            1,
            &mail("1", "asha@x.org", ME, "Lunch", &[]),
        );
        change(&conn, &[stored.message], Change::Trash).unwrap();
        settle(&conn, &pending(&conn).unwrap(), false).unwrap();
        assert_eq!(resolve(&conn, &stored.thread).unwrap(), None);
    }

    #[test]
    fn mass_mail_is_low_priority_until_the_user_says_otherwise() {
        let conn = open();
        let news = |id: &str, from: &str| {
            let mut news = mail(id, from, ME, id, &[]);
            news.signs.unsubscribe = true;
            news.signs.one_click = true;
            news
        };
        let stored = store(&conn, Role::Inbox, 1, &news("1", "shop@x.org"));
        let other = store(&conn, Role::Inbox, 2, &news("2", "shop@x.org"));
        let low = |thread: &str| is_bulk(&conn, thread).unwrap();
        assert!(low(&stored.thread) && low(&other.thread));
        // One thread, or everything from its sender.
        keep_in_chats(&conn, &stored.thread, true).unwrap();
        assert!(!low(&stored.thread) && low(&other.thread));
        choose_sender(&conn, "shop@x.org", false).unwrap();
        assert!(!low(&other.thread));
        choose_sender(&conn, "shop@x.org", true).unwrap();
        assert!(low(&stored.thread) && low(&other.thread));
        // A person whose mail program adds such marks, once the user has written to them.
        let odd = store(&conn, Role::Inbox, 3, &news("3", "asha@x.org"));
        assert!(low(&odd.thread));
        store(
            &conn,
            Role::Sent,
            1,
            &mail("4", ME, "asha@x.org", "Something else", &[]),
        );
        assert!(!low(&odd.thread));
    }

    #[test]
    fn learns_the_users_other_addresses() {
        let conn = open();
        store(
            &conn,
            Role::Sent,
            1,
            &mail("1", "me@work.org", "asha@x.org", "Lunch", &[]),
        );
        let copy = store(
            &conn,
            Role::Inbox,
            1,
            &mail("2", "me@work.org", "asha@x.org", "Dinner", &[]),
        );
        assert!(copy.from_me);
        let people: String = column(&conn, &copy.thread, "people");
        assert!(
            people.contains("asha@x.org") && !people.contains("me@work.org"),
            "{people}"
        );
    }

    #[test]
    fn a_sent_mail_found_on_the_server_is_sent() {
        let conn = open();
        let thread = create_thread(&conn, "Hello", now_ms()).unwrap();
        let outgoing = Outgoing {
            thread: thread.clone(),
            mail: mail("out", ME, "asha@x.org", "Hello", &[]),
            recipients: vec!["asha@x.org".to_owned()],
        };
        let stored = insert_outgoing(&conn, &outgoing).unwrap();
        assert_eq!(outbox(&conn).unwrap()[0].stage, Stage::Send);
        fail(&conn, stored.message, "no connection").unwrap();
        assert!(outbox(&conn).unwrap().is_empty());
        assert!(retry(&conn, stored.message).unwrap());
        assert_eq!(outbox(&conn).unwrap().len(), 1);
        assert_eq!(
            place_known(&conn, Role::Sent, 4, NEW, "out")
                .unwrap()
                .unwrap()
                .thread,
            thread
        );
        assert!(outbox(&conn).unwrap().is_empty());
        let state: i64 = conn
            .query_row(
                "SELECT state FROM messages WHERE id = ?1",
                [stored.message],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, 0);
        // Sent but not in any folder yet: it doesn't count as gone.
        assert!(delete_gone(&conn).unwrap().is_empty());
    }

    #[test]
    fn a_clock_that_is_ahead_doesnt_put_mail_in_the_future() {
        let mut early = mail("1", "asha@x.org", ME, "x", &[]);
        early.date_ms = Some(2_000_000_000_000);
        assert_eq!(
            timestamp(&early, Some(1_700_000_000_000)),
            1_700_000_000_000
        );
        early.date_ms = Some(1_600_000_000_000);
        assert_eq!(
            timestamp(&early, Some(1_700_000_000_000)),
            1_600_000_000_000
        );
        early.date_ms = Some(0);
        assert_eq!(
            timestamp(&early, Some(1_700_000_000_000)),
            1_700_000_000_000
        );
    }
}
