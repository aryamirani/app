//! A small mail server for the tests, on this device: as much of IMAP and SMTP as Estuary uses,
//! and ways to make it misbehave.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicI64, Ordering},
    },
};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use estuary_base::{
    api::email::{EmailProvider, EmailSecurity, EmailServer, EmailSettings},
    runtime::{self, AbortOnDrop},
};
use mail_parser::{MessageParser, MessagePart};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, tcp::OwnedWriteHalf},
    sync::watch,
};

use crate::parse::{self, Coding};

pub(crate) mod graph;

pub(crate) const PASSWORD: &str = "right-password";

#[derive(Debug, Clone)]
pub(crate) struct Stored {
    pub(crate) uid: u32,
    pub(crate) raw: Vec<u8>,
    pub(crate) flags: BTreeSet<String>,
    arrived: DateTime<Utc>,
    modseq: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Folder {
    pub(crate) name: String,
    /// As in the answer to LIST: "\\Sent".
    mark: &'static str,
    validity: u32,
    next_uid: u32,
    /// Counts everything that happens in it.
    version: u64,
    pub(crate) mails: Vec<Stored>,
}

/// A mail handed over for sending.
#[derive(Debug, Clone)]
pub(crate) struct Sent {
    pub(crate) from: String,
    pub(crate) to: Vec<String>,
    pub(crate) raw: String,
}

/// What goes wrong when a mail is handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// It's sent, but the connection ends before the server says so.
    LostAfter,
    /// The connection ends before the server has it all.
    LostBefore,
}

#[derive(Debug)]
pub(crate) struct State {
    pub(crate) password: String,
    /// The password for sending, if it's another one.
    pub(crate) sending_password: Option<String>,
    pub(crate) abilities: String,
    pub(crate) folders: Vec<Folder>,
    pub(crate) sent: Vec<Sent>,
    /// Puts what it sends in the Sent folder.
    pub(crate) keeps_sent: bool,
    /// An address nothing can be sent to.
    pub(crate) unknown: Option<String>,
    pub(crate) trouble: Option<Trouble>,
    /// So many times mails can be fetched before the next has to wait.
    pub(crate) fetches_left: Option<u32>,
    /// The IMAP commands received, without their tags and the password.
    pub(crate) commands: Vec<String>,
    modseq: u64,
}

pub(crate) struct Server {
    state: Arc<Mutex<State>>,
    /// Something happened in a folder.
    news: watch::Sender<u64>,
    /// Ends all connections when it changes.
    epoch: watch::Sender<u64>,
    imap: u16,
    smtp: u16,
    _tasks: [AbortOnDrop<()>; 2],
}

/// A mail as text. `fields`: more of its header, "Name: value" lines.
pub(crate) fn mail(
    id: &str,
    from: &str,
    to: &str,
    subject: &str,
    fields: &[&str],
    text: &str,
) -> String {
    static COUNT: AtomicI64 = AtomicI64::new(0);
    let more: String = fields.iter().map(|field| format!("{field}\r\n")).collect();
    // Dates have only seconds: each mail is one later than the one before.
    let date = Utc::now() + Duration::seconds(COUNT.fetch_add(1, Ordering::Relaxed) - 3600);
    format!(
        "Message-ID: <{id}>\r\nDate: {}\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n{more}\r\n{text}\r\n",
        date.to_rfc2822()
    )
}

impl State {
    fn gmail(&self) -> bool {
        self.abilities.contains("X-GM-EXT-1")
    }

    pub(crate) fn folder(&mut self, name: &str) -> &mut Folder {
        self.folders
            .iter_mut()
            .find(|folder| folder.name == name)
            .unwrap_or_else(|| panic!("no folder {name}"))
    }

    fn may_fetch(&mut self) -> bool {
        match &mut self.fetches_left {
            None => true,
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                true
            }
        }
    }

    fn create(&mut self, name: String) {
        self.folders.push(Folder {
            name,
            mark: "",
            validity: 1,
            next_uid: 1,
            version: 0,
            mails: Vec::new(),
        });
    }

    /// The Message-IDs of a folder's mails.
    pub(crate) fn ids(&mut self, folder: &str) -> Vec<String> {
        self.folder(folder)
            .mails
            .iter()
            .map(|mail| parse::read_header(&mail.raw).unwrap().id)
            .collect()
    }

    pub(crate) fn has_flag(&mut self, folder: &str, id: &str, flag: &str) -> bool {
        self.folder(folder)
            .mails
            .iter()
            .find(|mail| parse::read_header(&mail.raw).unwrap().id == id)
            .unwrap_or_else(|| panic!("no mail {id} in {folder}"))
            .flags
            .contains(flag)
    }

    fn put(&mut self, folder: &str, raw: &[u8], flags: BTreeSet<String>, arrived: DateTime<Utc>) {
        self.modseq += 1;
        let modseq = self.modseq;
        let folder = self.folder(folder);
        folder.version += 1;
        folder.mails.push(Stored {
            uid: folder.next_uid,
            raw: raw.to_vec(),
            flags,
            arrived,
            modseq,
        });
        folder.next_uid += 1;
    }

    fn set_flag(&mut self, folder: &str, uids: &[u32], flag: &str, on: bool) {
        self.modseq += 1;
        let (modseq, gmail) = (self.modseq, self.gmail());
        let raws: Vec<Vec<u8>> = self
            .folder(folder)
            .mails
            .iter()
            .filter(|mail| uids.contains(&mail.uid))
            .map(|mail| mail.raw.clone())
            .collect();
        for other in &mut self.folders {
            // With labels it's the same mail everywhere.
            if other.name != folder && !gmail {
                continue;
            }
            for mail in &mut other.mails {
                let is_meant = if other.name == folder {
                    uids.contains(&mail.uid)
                } else {
                    raws.contains(&mail.raw)
                };
                if is_meant {
                    if on {
                        mail.flags.insert(flag.to_owned());
                    } else {
                        mail.flags.remove(flag);
                    }
                    mail.modseq = modseq;
                    other.version += 1;
                }
            }
        }
    }

    /// Takes mails out of a folder.
    fn take(&mut self, folder: &str, uids: &[u32]) -> Vec<Stored> {
        self.modseq += 1;
        let folder = self.folder(folder);
        folder.version += 1;
        let (taken, kept) = std::mem::take(&mut folder.mails)
            .into_iter()
            .partition(|mail| uids.contains(&mail.uid));
        folder.mails = kept;
        taken
    }

    /// Another app copies the mails `ids` to a folder (or, with labels, adds one).
    pub(crate) fn copy_mails(&mut self, from: &str, ids: &[&str], to: &str) {
        let uids = uids_of(self, from, ids);
        let mails: Vec<Stored> = self
            .folder(from)
            .mails
            .iter()
            .filter(|mail| uids.contains(&mail.uid))
            .cloned()
            .collect();
        self.copy(&mails, to);
    }

    fn copy(&mut self, mails: &[Stored], to: &str) {
        let gmail = self.gmail();
        for mail in mails {
            if gmail
                && self
                    .folder(to)
                    .mails
                    .iter()
                    .any(|there| there.raw == mail.raw)
            {
                continue;
            }
            self.put(to, &mail.raw, mail.flags.clone(), mail.arrived);
        }
    }

    fn move_to(&mut self, folder: &str, uids: &[u32], to: &str) {
        let taken = self.take(folder, uids);
        self.copy(&taken, to);
        if self.gmail() && self.folder(to).mark == "\\Trash" {
            let others: Vec<String> = self
                .folders
                .iter()
                .map(|folder| folder.name.clone())
                .filter(|name| name != to)
                .collect();
            for other in &others {
                let uids: Vec<u32> = self
                    .folder(other)
                    .mails
                    .iter()
                    .filter(|mail| taken.iter().any(|gone| gone.raw == mail.raw))
                    .map(|mail| mail.uid)
                    .collect();
                self.take(other, &uids);
            }
        }
    }
}

impl Server {
    async fn start(folders: &[(&str, &'static str)], abilities: &str) -> Self {
        let state = Arc::new(Mutex::new(State {
            password: PASSWORD.to_owned(),
            sending_password: None,
            abilities: abilities.to_owned(),
            folders: folders
                .iter()
                .enumerate()
                .map(|(i, (name, mark))| Folder {
                    name: (*name).to_owned(),
                    mark,
                    validity: 1000 + u32::try_from(i).unwrap(),
                    next_uid: 1,
                    version: 0,
                    mails: Vec::new(),
                })
                .collect(),
            sent: Vec::new(),
            keeps_sent: false,
            unknown: None,
            trouble: None,
            fetches_left: None,
            commands: Vec::new(),
            modseq: 1,
        }));
        let news = watch::channel(0).0;
        let epoch = watch::channel(0).0;
        let (imap, serve_imap) = listen(epoch.clone(), {
            let (state, news) = (state.clone(), news.clone());
            move |stream| imap(stream, state.clone(), news.clone())
        })
        .await;
        let (smtp, serve_smtp) = listen(epoch.clone(), {
            let (state, news) = (state.clone(), news.clone());
            move |stream| smtp(stream, state.clone(), news.clone())
        })
        .await;
        Self {
            state,
            news,
            epoch,
            imap,
            smtp,
            _tasks: [serve_imap, serve_smtp],
        }
    }

    /// One like most providers run.
    pub(crate) async fn usual() -> Self {
        Self::start(
            &[
                ("INBOX", ""),
                ("Sent", "\\Sent"),
                ("Archive", "\\Archive"),
                ("Trash", "\\Trash"),
                ("Drafts", "\\Drafts"),
            ],
            "IMAP4rev1 IDLE MOVE UIDPLUS CONDSTORE",
        )
        .await
    }

    /// An old one that marks nothing and has only an inbox.
    pub(crate) async fn bare() -> Self {
        Self::start(&[("INBOX", "")], "IMAP4rev1 IDLE").await
    }

    /// One whose folders are labels.
    pub(crate) async fn gmail() -> Self {
        let server = Self::start(
            &[
                ("INBOX", ""),
                ("All", "\\All"),
                ("Sent", "\\Sent"),
                ("Trash", "\\Trash"),
            ],
            "IMAP4rev1 IDLE MOVE UIDPLUS CONDSTORE X-GM-EXT-1",
        )
        .await;
        server.state().keeps_sent = true;
        server
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        // A test that failed says so itself.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes something the way another app or the world would, and tells who's waiting.
    pub(crate) fn act(&self, act: impl FnOnce(&mut State)) {
        act(&mut self.state());
        self.news.send_modify(|n| *n += 1);
    }

    /// The user has folders of their own.
    pub(crate) fn add_folders(&self, names: &[&str]) {
        self.act(|state| {
            for name in names {
                state.create((*name).to_owned());
            }
        });
    }

    /// A mail arrives in a folder.
    pub(crate) fn deliver(&self, folder: &str, raw: &str) {
        self.deliver_flagged(folder, raw, &[], 0);
    }

    /// A mail that came `days` ago is in a folder.
    pub(crate) fn deliver_flagged(&self, folder: &str, raw: &str, flags: &[&str], days: i64) {
        self.act(|state| {
            let flags: BTreeSet<String> = flags.iter().map(|flag| (*flag).to_owned()).collect();
            let arrived = Utc::now() - Duration::days(days);
            state.put(folder, raw.as_bytes(), flags.clone(), arrived);
            if state.gmail() && folder != "All" && folder != "Trash" {
                state.put("All", raw.as_bytes(), flags, arrived);
            }
        });
    }

    /// Another app moves the mails `ids` to a folder.
    pub(crate) fn move_mails(&self, from: &str, ids: &[&str], to: &str) {
        self.act(|state| {
            let uids = uids_of(state, from, ids);
            state.move_to(from, &uids, to);
        });
    }

    /// Another app changes a flag.
    pub(crate) fn flag(&self, folder: &str, id: &str, flag: &str, on: bool) {
        self.act(|state| {
            let uids = uids_of(state, folder, &[id]);
            state.set_flag(folder, &uids, flag, on);
        });
    }

    /// Numbers a folder's mails anew, the other way round, as after a move to another machine.
    pub(crate) fn renumber(&self, folder: &str) {
        self.act(|state| {
            let folder = state.folder(folder);
            folder.validity += 1;
            folder.version += 1;
            for (mail, uid) in folder.mails.iter_mut().rev().zip(1..) {
                mail.uid = uid;
            }
            folder.mails.sort_by_key(|mail| mail.uid);
        });
    }

    /// Ends all connections.
    pub(crate) fn hang_up(&self) {
        self.epoch.send_modify(|n| *n += 1);
    }

    pub(crate) fn settings(&self) -> EmailSettings {
        let server = |port| EmailServer {
            host: "127.0.0.1".to_owned(),
            port,
            security: EmailSecurity::None,
        };
        EmailSettings {
            provider: if self.state().gmail() {
                EmailProvider::Google
            } else {
                EmailProvider::Other
            },
            username: "me@example.org".to_owned(),
            incoming: server(self.imap),
            outgoing: server(self.smtp),
        }
    }
}

fn uids_of(state: &mut State, folder: &str, ids: &[&str]) -> Vec<u32> {
    state
        .folder(folder)
        .mails
        .iter()
        .filter(|mail| ids.contains(&parse::read_header(&mail.raw).unwrap().id.as_str()))
        .map(|mail| mail.uid)
        .collect()
}

async fn listen<F>(
    epoch: watch::Sender<u64>,
    serve: impl Fn(TcpStream) -> F + Send + 'static,
) -> (u16, AbortOnDrop<()>)
where
    F: Future<Output = std::io::Result<()>> + Send + 'static,
{
    // On the core's own runtime, as the tests' ones end with each test.
    let (told, port) = tokio::sync::oneshot::channel();
    let task = runtime::spawn_guarded(async move {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        told.send(listener.local_addr().unwrap().port()).unwrap();
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((stream, _)) = listener.accept().await {
            let mut ended = epoch.subscribe();
            let serving = serve(stream);
            connections.spawn(async move {
                tokio::select! {
                    _ = serving => {}
                    _ = ended.changed() => {}
                }
            });
        }
    });
    (port.await.unwrap(), task)
}

type Lines = tokio::io::Lines<BufReader<tokio::net::tcp::OwnedReadHalf>>;

fn split(stream: TcpStream) -> (Lines, OwnedWriteHalf) {
    let (read, write) = stream.into_split();
    (BufReader::new(read).lines(), write)
}

// --- IMAP --------------------------------------------------------------------------------------

/// Splits off the next word, quoted or not.
fn word(text: &str) -> (String, &str) {
    let text = text.trim_start();
    if let Some(quoted) = text.strip_prefix('"') {
        let end = quoted.find('"').unwrap();
        return (quoted[..end].to_owned(), &quoted[end + 1..]);
    }
    let end = text.find(' ').unwrap_or(text.len());
    (text[..end].to_owned(), &text[end..])
}

fn in_set(set: &str, uid: u32, newest: u32) -> bool {
    let number = |text: &str| {
        if text == "*" {
            newest
        } else {
            text.parse().unwrap()
        }
    };
    set.split(',').any(|range| match range.split_once(':') {
        Some((a, b)) => {
            let (a, b) = (number(a), number(b));
            (a.min(b)..=a.max(b)).contains(&uid)
        }
        None => number(range) == uid,
    })
}

async fn imap(
    stream: TcpStream,
    state: Arc<Mutex<State>>,
    news: watch::Sender<u64>,
) -> std::io::Result<()> {
    let (mut lines, mut write) = split(stream);
    write.write_all(b"* OK ready\r\n").await?;
    let mut signed_in = false;
    // The folder that's open, and its version when the client last heard of it.
    let mut open: Option<(String, u64)> = None;
    let mut changes = news.subscribe();
    while let Some(line) = lines.next_line().await? {
        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let upper = rest.to_uppercase();
        while upper.contains("BODY.PEEK[])") && !state.lock().unwrap().may_fetch() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        state
            .lock()
            .unwrap()
            .commands
            .push(if upper.starts_with("LOGIN") {
                "LOGIN".to_owned()
            } else {
                rest.to_owned()
            });
        let mut out: Vec<u8> = Vec::new();
        let mut done = "OK done".to_owned();
        if let Some(rest) = rest.strip_prefix("LOGIN ") {
            let (user, rest) = word(rest);
            let (password, _) = word(rest);
            signed_in = user == "me@example.org" && password == state.lock().unwrap().password;
            if !signed_in {
                done = "NO [AUTHENTICATIONFAILED] Invalid credentials".to_owned();
            }
        } else if upper == "CAPABILITY" {
            let abilities = state.lock().unwrap().abilities.clone();
            out.extend(format!("* CAPABILITY {abilities}\r\n").bytes());
        } else if upper == "LOGOUT" {
            write
                .write_all(format!("* BYE\r\n{tag} OK bye\r\n").as_bytes())
                .await?;
            return Ok(());
        } else if !signed_in {
            done = "BAD sign in first".to_owned();
        } else if upper.starts_with("LIST ") {
            for folder in &state.lock().unwrap().folders {
                let line = format!(
                    "* LIST (\\HasNoChildren {}) \"/\" \"{}\"\r\n",
                    folder.mark, folder.name
                );
                out.extend(line.replace(" )", ")").bytes());
            }
        } else if let Some(name) = rest.strip_prefix("CREATE ") {
            state.lock().unwrap().create(word(name).0);
        } else if let Some(name) = rest.strip_prefix("SELECT ") {
            let name = word(name).0;
            let mut state = state.lock().unwrap();
            let modseq = state.modseq;
            let condstore = state.abilities.contains("CONDSTORE");
            if state.folders.iter().any(|folder| folder.name == name) {
                let folder = state.folder(&name);
                let mut answer = format!(
                    "* {} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Seen \\Flagged \\Deleted)\r\n\
                     * OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\n",
                    folder.mails.len(),
                    folder.validity,
                    folder.next_uid
                );
                if condstore {
                    let _ = write!(answer, "* OK [HIGHESTMODSEQ {modseq}] ok\r\n");
                }
                out.extend(answer.bytes());
                done = "OK [READ-WRITE] done".to_owned();
                open = Some((name, folder.version));
            } else {
                done = "NO [NONEXISTENT] no such folder".to_owned();
                open = None;
            }
        } else if upper == "IDLE" {
            write.write_all(b"+ idling\r\n").await?;
            loop {
                if let Some((name, seen)) = &mut open {
                    let (version, count) = {
                        let mut state = state.lock().unwrap();
                        let folder = state.folder(name);
                        (folder.version, folder.mails.len())
                    };
                    if version != *seen {
                        *seen = version;
                        write
                            .write_all(format!("* {count} EXISTS\r\n").as_bytes())
                            .await?;
                    }
                }
                tokio::select! {
                    line = lines.next_line() => match line? {
                        Some(line) if line == "DONE" => break,
                        Some(line) => panic!("{line} while idling"),
                        None => return Ok(()),
                    },
                    _ = changes.changed() => {}
                }
            }
        } else if let Some(rest) = rest.strip_prefix("APPEND ") {
            let (name, rest) = word(rest);
            let size: usize = rest
                .rsplit_once('{')
                .unwrap()
                .1
                .trim_end_matches('}')
                .parse()
                .unwrap();
            write.write_all(b"+ go on\r\n").await?;
            let mut raw = vec![0; size];
            lines.get_mut().read_exact(&mut raw).await?;
            lines.next_line().await?;
            let flags = BTreeSet::from(["\\Seen".to_owned()]);
            state.lock().unwrap().put(&name, &raw, flags, Utc::now());
            news.send_modify(|n| *n += 1);
        } else if let Some(rest) = rest.strip_prefix("UID ") {
            let Some((name, _)) = &open else {
                write
                    .write_all(format!("{tag} BAD open a folder first\r\n").as_bytes())
                    .await?;
                continue;
            };
            let (command, rest) = word(rest);
            uid_command(
                &mut state.lock().unwrap(),
                name,
                &command,
                rest.trim(),
                &mut out,
            );
            news.send_modify(|n| *n += 1);
        } else {
            done = format!("BAD {rest} isn't known here");
        }
        out.extend(format!("{tag} {done}\r\n").bytes());
        write.write_all(&out).await?;
    }
    Ok(())
}

fn uid_command(state: &mut State, open: &str, command: &str, rest: &str, out: &mut Vec<u8>) {
    if command == "SEARCH" {
        let found: Vec<String> = search(state.folder(open), rest)
            .iter()
            .map(ToString::to_string)
            .collect();
        out.extend(
            format!("* SEARCH {}\r\n", found.join(" "))
                .replace(" \r", "\r")
                .bytes(),
        );
        return;
    }
    let (set, rest) = word(rest);
    let folder = state.folder(open);
    let newest = folder.mails.last().map_or(0, |mail| mail.uid);
    let uids: Vec<u32> = folder
        .mails
        .iter()
        .map(|mail| mail.uid)
        .filter(|uid| in_set(&set, *uid, newest))
        .collect();
    match command {
        "FETCH" => {
            let since: u64 = rest
                .split_once("(CHANGEDSINCE ")
                .map_or(0, |(_, since)| since.trim_end_matches(')').parse().unwrap());
            let items = rest.split(" (CHANGEDSINCE").next().unwrap().trim();
            for (mail, number) in folder.mails.iter().zip(1..) {
                if uids.contains(&mail.uid) && mail.modseq > since {
                    fetch(mail, number, items, out);
                }
            }
        }
        "STORE" => {
            let (change, flag) = rest.trim().split_once(' ').unwrap();
            let flag = flag.trim_matches(['(', ')']);
            state.set_flag(open, &uids, flag, change.starts_with('+'));
        }
        "COPY" => {
            let copied: Vec<Stored> = folder
                .mails
                .iter()
                .filter(|mail| uids.contains(&mail.uid))
                .cloned()
                .collect();
            state.copy(&copied, &word(rest).0);
        }
        "MOVE" => {
            assert!(state.abilities.contains("MOVE"));
            state.move_to(open, &uids, &word(rest).0);
        }
        "EXPUNGE" => {
            let gone: Vec<u32> = folder
                .mails
                .iter()
                .filter(|mail| uids.contains(&mail.uid) && mail.flags.contains("\\Deleted"))
                .map(|mail| mail.uid)
                .collect();
            state.take(open, &gone);
        }
        _ => panic!("UID {command} isn't known here"),
    }
}

fn search(folder: &Folder, query: &str) -> Vec<u32> {
    let newest = folder.mails.last().map_or(0, |mail| mail.uid);
    let (what, rest) = word(query);
    folder
        .mails
        .iter()
        .filter(|mail| match what.as_str() {
            "ALL" => true,
            "UID" => {
                let (uids, gmail) = word(rest);
                // What Gmail would say is in the mail itself.
                let is_wanted = || String::from_utf8_lossy(&mail.raw).contains("X-Test-Wanted:");
                in_set(uids.trim(), mail.uid, newest)
                    && (gmail.trim().is_empty()
                        || gmail.trim_start().starts_with("X-GM-RAW") && is_wanted())
            }
            "SINCE" => {
                let day = NaiveDate::parse_from_str(rest.trim(), "%d-%b-%Y").unwrap();
                mail.arrived.date_naive() >= day
            }
            "HEADER" => {
                let id = rest.split('"').nth(1).unwrap().trim_matches(['<', '>']);
                parse::read_header(&mail.raw).unwrap().id == id
            }
            _ => panic!("SEARCH {query} isn't known here"),
        })
        .map(|mail| mail.uid)
        .collect()
}

fn header_of(raw: &[u8]) -> &[u8] {
    let end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map_or(raw.len(), |end| end + 4);
    &raw[..end]
}

fn some_fields(raw: &[u8], wanted: &str) -> Vec<u8> {
    let wanted: Vec<String> = wanted
        .split_whitespace()
        .map(|name| format!("{}:", name.to_lowercase()))
        .collect();
    let mut taking = false;
    let mut found = Vec::new();
    for line in header_of(raw).split_inclusive(|byte| *byte == b'\n') {
        if !line[0].is_ascii_whitespace() {
            let line = String::from_utf8_lossy(line).to_lowercase();
            taking = wanted.iter().any(|name| line.starts_with(name.as_str()));
        }
        if taking && line != b"\r\n" {
            found.extend_from_slice(line);
        }
    }
    found.extend(b"\r\n");
    found
}

/// The part of a mail at a section, encoded as it is.
fn section(part: MessagePart<'_>, section: &str) -> Option<Vec<u8>> {
    if !part.is_multipart() {
        return (section.is_empty() || section == "1").then(|| part.raw_body().to_vec());
    }
    let (index, rest) = section.split_once('.').unwrap_or((section, ""));
    self::section(part.children().nth(index.parse::<usize>().ok()? - 1)?, rest)
}

fn structure(part: MessagePart<'_>) -> String {
    let quoted = |text: Option<&str>| text.map_or("NIL".to_owned(), |text| format!("\"{text}\""));
    let kind = part.content_type();
    let subtype = kind.and_then(|kind| kind.subtype()).unwrap_or("plain");
    if part.is_multipart() {
        let inner: String = part.children().map(structure).collect();
        return format!("({inner} \"{subtype}\" NIL NIL NIL)");
    }
    let ctype = kind.map_or("text", |kind| kind.ctype());
    let coding = match part.encoding() {
        mail_parser::Encoding::Base64 => "base64",
        mail_parser::Encoding::QuotedPrintable => "quoted-printable",
        mail_parser::Encoding::None => "8bit",
    };
    let body = part.raw_body();
    let lines = if ctype.eq_ignore_ascii_case("text") {
        format!(" {}", body.iter().filter(|byte| **byte == b'\n').count())
    } else {
        String::new()
    };
    let disposition = part
        .content_disposition()
        .map_or("NIL".to_owned(), |disposition| {
            let name = part.attachment_name().map_or("NIL".to_owned(), |name| {
                format!("(\"filename\" \"{name}\")")
            });
            format!("(\"{}\" {name})", disposition.ctype())
        });
    let id = part
        .content_id()
        .map(|id| format!("<{}>", id.trim_matches(['<', '>'])));
    format!(
        "(\"{ctype}\" \"{subtype}\" (\"charset\" \"utf-8\") {} NIL \"{coding}\" {}{lines} NIL {disposition} NIL NIL)",
        quoted(id.as_deref()),
        body.len()
    )
}

/// Writes what was asked for of a mail.
fn fetch(mail: &Stored, number: u32, items: &str, out: &mut Vec<u8>) {
    fn literal(name: &str, data: &[u8], answers: &mut Vec<Vec<u8>>) {
        let mut answer = format!("{name} {{{}}}\r\n", data.len()).into_bytes();
        answer.extend_from_slice(data);
        answers.push(answer);
    }
    let parsed = MessageParser::new().parse(&mail.raw).unwrap();
    let mut answers: Vec<Vec<u8>> = vec![format!("UID {}", mail.uid).into_bytes()];
    let mut rest = items.strip_prefix('(').unwrap().strip_suffix(')').unwrap();
    while !rest.is_empty() {
        if let Some(body) = rest.strip_prefix("BODY.PEEK[") {
            let (what, after) = body.split_once(']').unwrap();
            let (most, after) = match after.strip_prefix("<0.") {
                Some(partial) => {
                    let (most, after) = partial.split_once('>').unwrap();
                    (most.parse().unwrap(), after)
                }
                None => (usize::MAX, after),
            };
            rest = after.trim_start();
            let data = match what {
                "" => Some(mail.raw.clone()),
                "HEADER" => Some(header_of(&mail.raw).to_vec()),
                _ => match what.strip_prefix("HEADER.FIELDS ") {
                    Some(fields) => Some(some_fields(&mail.raw, fields.trim_matches(['(', ')']))),
                    None => section(parsed.root_part(), what),
                },
            };
            let origin = if most == usize::MAX { "" } else { "<0>" };
            match data {
                Some(data) => {
                    let data = &data[..data.len().min(most)];
                    literal(&format!("BODY[{what}]{origin}"), data, &mut answers);
                }
                None => answers.push(format!("BODY[{what}]{origin} NIL").into_bytes()),
            }
            continue;
        }
        let (item, after) = word(rest);
        rest = after.trim_start();
        let answer = match item.as_str() {
            "UID" => continue,
            "FLAGS" => {
                let flags: Vec<&str> = mail.flags.iter().map(String::as_str).collect();
                format!("FLAGS ({})", flags.join(" "))
            }
            "INTERNALDATE" => {
                format!(
                    "INTERNALDATE \"{}\"",
                    mail.arrived.format("%d-%b-%Y %H:%M:%S +0000")
                )
            }
            "RFC822.SIZE" => format!("RFC822.SIZE {}", mail.raw.len()),
            "BODYSTRUCTURE" => format!("BODYSTRUCTURE {}", structure(parsed.root_part())),
            _ => panic!("FETCH {item} isn't known here"),
        };
        answers.push(answer.into_bytes());
    }
    out.extend(format!("* {number} FETCH (").bytes());
    out.extend(answers.join(&b' '));
    out.extend(b")\r\n");
}

// --- SMTP --------------------------------------------------------------------------------------

async fn smtp(
    stream: TcpStream,
    state: Arc<Mutex<State>>,
    news: watch::Sender<u64>,
) -> std::io::Result<()> {
    let (mut lines, mut write) = split(stream);
    write.write_all(b"220 ready\r\n").await?;
    let mut mail = Sent {
        from: String::new(),
        to: Vec::new(),
        raw: String::new(),
    };
    let address = |rest: &str| {
        let start = rest.find('<').unwrap() + 1;
        rest[start..rest.find('>').unwrap()].to_owned()
    };
    while let Some(line) = lines.next_line().await? {
        let answer = if line.starts_with("EHLO") {
            "250-here\r\n250-SMTPUTF8\r\n250 AUTH PLAIN".to_owned()
        } else if let Some(credentials) = line.strip_prefix("AUTH PLAIN ") {
            let state = state.lock().unwrap();
            let password = state.sending_password.as_ref().unwrap_or(&state.password);
            let right = format!("\0me@example.org\0{password}");
            if parse::decode(Coding::Base64, credentials.as_bytes()) == right.as_bytes() {
                "235 welcome".to_owned()
            } else {
                "535 5.7.8 Username and password not accepted".to_owned()
            }
        } else if line.starts_with("MAIL FROM") {
            mail.from = address(&line);
            mail.to.clear();
            "250 ok".to_owned()
        } else if line.starts_with("RCPT TO") {
            let to = address(&line);
            if state.lock().unwrap().unknown.as_ref() == Some(&to) {
                "550 5.1.1 No such user here".to_owned()
            } else {
                mail.to.push(to);
                "250 ok".to_owned()
            }
        } else if line == "DATA" {
            write.write_all(b"354 go on\r\n").await?;
            mail.raw.clear();
            while let Some(line) = lines.next_line().await? {
                if line == "." {
                    break;
                }
                mail.raw.push_str(line.strip_prefix('.').unwrap_or(&line));
                mail.raw.push_str("\r\n");
            }
            let trouble = state.lock().unwrap().trouble.take();
            if trouble != Some(Trouble::LostBefore) {
                let mut state = state.lock().unwrap();
                state.sent.push(mail.clone());
                if state.keeps_sent {
                    let folders: &[&str] = if state.gmail() {
                        &["Sent", "All"]
                    } else {
                        &["Sent"]
                    };
                    for folder in folders {
                        let flags = BTreeSet::from(["\\Seen".to_owned()]);
                        state.put(folder, mail.raw.as_bytes(), flags, Utc::now());
                    }
                }
                drop(state);
                news.send_modify(|n| *n += 1);
            }
            if trouble.is_some() {
                return Ok(());
            }
            "250 on its way".to_owned()
        } else if line == "QUIT" {
            write.write_all(b"221 bye\r\n").await?;
            return Ok(());
        } else {
            "250 ok".to_owned()
        };
        write.write_all(format!("{answer}\r\n").as_bytes()).await?;
    }
    Ok(())
}
