//! Sending what the user wrote, however long it takes and without sending anything twice.

use std::{collections::HashSet, sync::Arc, time::Duration};

use estuary_base::{api::email::EmailProvider, error::CoreError};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::{
    graph::Graph,
    imap::{Imap, Role},
    outgoing,
    settings::{Failure, Login},
    smtp::{NotSent, Smtp},
    store::{self, OutboxRow, Stage, Stored, now_ms},
    sync::{self, Mailbox},
};

/// After this long without success a mail counts as failed; the user can still send it again.
const GIVE_UP_MS: i64 = 24 * 60 * 60 * 1000;
const LONGEST_PAUSE_MS: i64 = 15 * 60 * 1000;
/// How often putting a copy in Sent is tried.
const APPEND_TRIES: u32 = 10;
/// How often a mail that may have been sent is looked for: Microsoft takes a while to put it in
/// Sent.
const SENT_TRIES: u32 = 3;

/// Stores a mail and has it sent.
pub(crate) async fn put(
    mailbox: &Mailbox,
    thread: String,
    written: outgoing::Written,
) -> Result<Stored, CoreError> {
    let failed = |e: std::io::Error| CoreError::storage(format!("cannot keep the mail: {e}"));
    let file = outgoing::file_of(&mailbox.dir, &written.mail.id)
        .ok_or_else(|| CoreError::storage("cannot keep the mail"))?;
    tokio::fs::create_dir_all(outgoing::outbox_dir(&mailbox.dir))
        .await
        .map_err(failed)?;
    tokio::fs::write(&file, &written.raw)
        .await
        .map_err(failed)?;
    let outgoing = store::Outgoing {
        thread,
        mail: written.mail,
        recipients: written.recipients,
    };
    let stored = mailbox
        .store
        .write(move |conn| store::insert_outgoing(conn, &outgoing))
        .await?;
    mailbox.store.changed(&stored.thread);
    mailbox.wake.outbox.notify_one();
    Ok(stored)
}

/// Deletes the files of mails that are in Sent by now, or that the user gave up.
pub(crate) async fn sweep(mailbox: &Mailbox) {
    let Ok(waiting) = mailbox
        .store
        .read(|conn| {
            conn.prepare_cached(
                "SELECT m.message_id FROM outbox o JOIN messages m ON m.id = o.message",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await
    else {
        return;
    };
    let waiting: HashSet<_> = waiting
        .iter()
        .filter_map(|id| outgoing::file_of(&mailbox.dir, id))
        .collect();
    let Ok(mut files) = tokio::fs::read_dir(outgoing::outbox_dir(&mailbox.dir)).await else {
        return;
    };
    while let Ok(Some(file)) = files.next_entry().await {
        // One just written may not be in the database yet.
        let is_new = file.metadata().await.is_ok_and(|data| {
            data.modified()
                .is_ok_and(|time| time.elapsed().is_ok_and(|age| age.as_secs() < 60))
        });
        if !is_new && !waiting.contains(&file.path()) {
            let _ = tokio::fs::remove_file(file.path()).await;
        }
    }
}

/// Sends what waits to be sent, until dropped.
pub(crate) async fn run(mailbox: Arc<Mailbox>) {
    loop {
        let rows = match mailbox.store.read(store::outbox).await {
            Ok(rows) => rows,
            Err(e) => {
                warn!("cannot read the outbox: {e}");
                Vec::new()
            }
        };
        let now = now_ms();
        let (due, later): (Vec<OutboxRow>, Vec<OutboxRow>) =
            rows.into_iter().partition(|row| row.next_ms <= now);
        if !due.is_empty() {
            let login = mailbox.login.borrow().clone();
            let mut sender = Sender {
                mailbox: &mailbox,
                login,
                smtp: None,
                imap: None,
            };
            for row in due {
                if let Err(e) = sender.go_on_with(row).await {
                    // The database: don't go round in circles.
                    warn!("cannot go on sending: {e}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
            sender.close().await;
            // Each may have a next step.
            continue;
        }
        let next = later.iter().map(|row| row.next_ms).min();
        let pause = next.map_or(3600 * 1000, |next| (next - now).clamp(0, 3600 * 1000));
        let until = Instant::now() + Duration::from_millis(pause.unsigned_abs());
        tokio::select! {
            () = mailbox.wake.outbox.notified() => {}
            () = tokio::time::sleep_until(until) => {}
        }
    }
}

struct Sender<'a> {
    mailbox: &'a Mailbox,
    login: Arc<Login>,
    smtp: Option<Smtp>,
    imap: Option<Imap>,
}

impl Sender<'_> {
    async fn close(self) {
        if let Some(smtp) = self.smtp {
            smtp.close().await;
        }
        if let Some(imap) = self.imap {
            imap.close().await;
        }
    }

    /// The provider puts what it sends in Sent itself.
    fn keeps_sent(&self) -> bool {
        matches!(
            self.login.settings.provider,
            EmailProvider::Google | EmailProvider::Microsoft
        )
    }

    async fn go_on_with(&mut self, row: OutboxRow) -> Result<(), CoreError> {
        let stage = match row.stage {
            Stage::Send => self.send(&row).await?,
            Stage::Check => self.check(&row).await?,
            Stage::Append => self.append(&row).await?,
            Stage::Done => None,
        };
        if let Some(stage) = stage {
            let message = row.message;
            self.mailbox
                .store
                .write(move |conn| store::set_stage(conn, message, stage))
                .await?;
            if stage == Stage::Done {
                // Its place in Sent is known once that's read.
                self.mailbox.wake.all.notify_one();
            }
        }
        self.mailbox.store.changed(&row.thread);
        Ok(())
    }

    async fn later(&self, row: &OutboxRow, why: &Failure) -> Result<Option<Stage>, CoreError> {
        info!("cannot send a mail now: {}", why.text());
        let message = row.message;
        let pause = (5000i64 << row.attempts.min(10)).min(LONGEST_PAUSE_MS);
        let give_up = now_ms() - GIVE_UP_MS;
        let reason = why.text().to_owned();
        self.mailbox
            .store
            .write(move |conn| {
                let written: i64 = conn.query_row(
                    "SELECT timestamp_ms FROM messages WHERE id = ?1",
                    [message],
                    |row| row.get(0),
                )?;
                if written < give_up {
                    store::fail(conn, message, &reason)
                } else {
                    store::postpone(conn, message, now_ms() + pause)
                }
            })
            .await?;
        Ok(None)
    }

    async fn failed(&self, row: &OutboxRow, why: String) -> Result<Option<Stage>, CoreError> {
        let message = row.message;
        self.mailbox
            .store
            .write(move |conn| store::fail(conn, message, &why))
            .await?;
        Ok(None)
    }

    async fn send(&mut self, row: &OutboxRow) -> Result<Option<Stage>, CoreError> {
        let file = outgoing::file_of(&self.mailbox.dir, &row.message_id);
        let raw = match file {
            Some(file) => tokio::fs::read(file).await.ok(),
            None => None,
        };
        let Some(raw) = raw else {
            return self
                .failed(row, "the mail is no longer here".to_owned())
                .await;
        };
        if let Some(graph) = &self.mailbox.graph {
            return match graph.send(raw, &row.message_id, &row.bcc).await {
                Ok(()) => Ok(Some(Stage::Done)),
                Err(why) => self.not_sent(row, why).await,
            };
        }
        let from = outgoing::address(&self.login.address)?;
        let to: Vec<_> = row
            .recipients
            .iter()
            .filter_map(|address| outgoing::address(address).ok())
            .collect();
        let mut smtp = match self.smtp.take() {
            Some(smtp) => smtp,
            None => match Smtp::open(&self.login).await {
                Ok(smtp) => smtp,
                Err(failure) => return self.later(row, &failure).await,
            },
        };
        match smtp.send(&from, &to, &raw).await {
            Ok(()) => {
                self.smtp = Some(smtp);
                Ok(Some(if self.keeps_sent() {
                    Stage::Done
                } else {
                    Stage::Append
                }))
            }
            Err(why) => self.not_sent(row, why).await,
        }
    }

    async fn not_sent(&self, row: &OutboxRow, why: NotSent) -> Result<Option<Stage>, CoreError> {
        match why {
            NotSent::Rejected(why) => self.failed(row, why).await,
            NotSent::Later(failure) => self.later(row, &failure).await,
            NotSent::Unknown => Ok(Some(Stage::Check)),
        }
    }

    /// The user has to find out for themselves whether a mail was sent.
    async fn unclear(&self, row: &OutboxRow) -> Result<Option<Stage>, CoreError> {
        let why = "The connection was lost while sending, so it may have been sent. Ask before you \
                   send it again.";
        self.failed(row, why.to_owned()).await
    }

    /// [`Self::check`] in a Microsoft mailbox.
    async fn check_at_microsoft(
        &self,
        graph: &Graph,
        row: &OutboxRow,
    ) -> Result<Option<Stage>, CoreError> {
        let copies = match graph.find(&row.message_id).await {
            Ok(copies) => copies,
            Err(trouble) => return self.later(row, &trouble.into()).await,
        };
        if copies.iter().any(|copy| !copy.is_draft()) {
            return Ok(Some(Stage::Done));
        }
        if !copies.is_empty() {
            // Sending turns the draft into the sent mail: this one never went out.
            for draft in &copies {
                graph.delete(&draft.id).await;
            }
            return Ok(Some(Stage::Send));
        }
        if row.attempts < SENT_TRIES {
            let (message, pause) = (row.message, 3000i64 << row.attempts);
            self.mailbox
                .store
                .write(move |conn| store::postpone(conn, message, now_ms() + pause))
                .await?;
            return Ok(None);
        }
        self.unclear(row).await
    }

    /// The Sent folder opened, and whether the mail is in it.
    async fn find_in_sent(&mut self, row: &OutboxRow) -> Result<(String, bool), Failure> {
        let mut imap = match self.imap.take() {
            Some(imap) => imap,
            None => Imap::open(&self.login).await?,
        };
        let known = self
            .mailbox
            .store
            .read(|conn| store::folder(conn, Role::Sent))
            .await?;
        let sent = match known {
            Some(folder) => folder.name,
            None => {
                let folders = sync::create_folder(&mut imap, Role::Sent).await?;
                let sent = folders
                    .name(Role::Sent)
                    .map(str::to_owned)
                    .ok_or_else(|| Failure::Refused("there's no Sent folder".to_owned()))?;
                self.mailbox
                    .store
                    .write(move |conn| store::save_folders(conn, &folders))
                    .await?;
                sent
            }
        };
        imap.select(&sent).await?;
        let found = imap
            .search(&format!("HEADER Message-ID \"<{}>\"", row.message_id))
            .await?;
        self.imap = Some(imap);
        Ok((sent, !found.is_empty()))
    }

    /// Finds out whether a mail was sent when the connection ended right then.
    async fn check(&mut self, row: &OutboxRow) -> Result<Option<Stage>, CoreError> {
        if let Some(graph) = &self.mailbox.graph {
            return self.check_at_microsoft(graph, row).await;
        }
        match self.find_in_sent(row).await {
            Ok((_, true)) => Ok(Some(Stage::Done)),
            // Gmail recognizes a mail it already has: sending it again is safe.
            Ok((_, false)) if self.login.settings.provider == EmailProvider::Google => {
                Ok(Some(Stage::Send))
            }
            Ok((_, false)) => self.unclear(row).await,
            Err(failure) => self.later(row, &failure).await,
        }
    }

    async fn append(&mut self, row: &OutboxRow) -> Result<Option<Stage>, CoreError> {
        let result = match self.find_in_sent(row).await {
            Ok((_, true)) => Ok(()),
            Ok((sent, false)) => {
                let file = outgoing::file_of(&self.mailbox.dir, &row.message_id);
                match (self.imap.as_mut(), file) {
                    (Some(imap), Some(file)) => match tokio::fs::read(file).await {
                        Ok(raw) => {
                            let copy = outgoing::with_bcc(raw, &row.bcc);
                            imap.append(&sent, &copy).await
                        }
                        Err(_) => Ok(()),
                    },
                    _ => Ok(()),
                }
            }
            Err(failure) => Err(failure),
        };
        match result {
            Ok(()) => Ok(Some(Stage::Done)),
            Err(failure) => {
                if matches!(failure, Failure::Connection(_)) {
                    self.imap = None;
                }
                if row.attempts >= APPEND_TRIES {
                    // It was sent; only the copy on the server is missing.
                    warn!("cannot put a sent mail in Sent: {}", failure.text());
                    return Ok(Some(Stage::Done));
                }
                let (message, pause) = (row.message, 10_000i64 << row.attempts.min(7));
                self.mailbox
                    .store
                    .write(move |conn| store::postpone(conn, message, now_ms() + pause))
                    .await?;
                Ok(None)
            }
        }
    }
}
