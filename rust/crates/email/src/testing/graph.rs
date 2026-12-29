//! As much of Microsoft's mail API as Estuary uses, and of the server people sign in at.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use chrono::{DateTime, Duration, Utc};
use estuary_base::{
    api::email::{EmailProvider, EmailSecurity, EmailServer, EmailSettings},
    runtime::AbortOnDrop,
};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::watch,
};

use super::listen;
use crate::parse;

/// The folders there are from the beginning, by their well-known names.
const FOLDERS: &[(&str, &str)] = &[
    ("inbox", "Inbox"),
    ("sentitems", "Sent Items"),
    ("archive", "Archive"),
    ("deleteditems", "Deleted Items"),
    ("drafts", "Drafts"),
    ("junkemail", "Junk Email"),
];

#[derive(Debug, Clone)]
pub(crate) struct File {
    id: String,
    pub(crate) name: String,
    kind: String,
    cid: Option<String>,
    is_inline: bool,
    pub(crate) data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct Stored {
    pub(crate) id: String,
    pub(crate) message_id: String,
    pub(crate) folder: String,
    pub(crate) raw: Vec<u8>,
    pub(crate) files: Vec<File>,
    pub(crate) bcc: Vec<String>,
    pub(crate) read: bool,
    pub(crate) flagged: bool,
    draft: bool,
    received: DateTime<Utc>,
    /// When it came into the folder, and when it last changed.
    entered: u64,
    changed: u64,
}

struct Folder {
    id: String,
    name: String,
    parent: Option<String>,
}

/// What goes wrong when a mail is to be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// It's sent, but the connection ends before the server says so.
    LostAfter,
    /// The connection ends without anything having been sent.
    LostBefore,
    Refused,
}

pub(crate) struct State {
    folders: Vec<Folder>,
    pub(crate) mails: Vec<Stored>,
    /// Mails that left a folder: their id, the folder and when.
    left: Vec<(String, String, u64)>,
    /// Counts everything that happens.
    version: u64,
    /// Who signs in.
    pub(crate) person: (String, String),
    /// The tokens that work now.
    pub(crate) access: String,
    pub(crate) refresh: Option<String>,
    pub(crate) trouble: Option<Trouble>,
    /// So many requests are answered with "too many".
    pub(crate) busy: u32,
    /// Older cursors than this are no longer known.
    pub(crate) forgotten: u64,
    /// Mails in one answer.
    pub(crate) page: usize,
    /// So many mails may be fetched before the next has to wait.
    pub(crate) mails_left: Option<u32>,
    /// Files being uploaded in pieces: the draft, the name and what's there.
    uploads: Vec<(String, String, usize, Vec<u8>)>,
    /// "GET /messages/m1/$value"
    pub(crate) requests: Vec<String>,
}

pub(crate) struct Server {
    state: Arc<Mutex<State>>,
    epoch: watch::Sender<u64>,
    port: u16,
    _task: AbortOnDrop<()>,
}

impl State {
    fn next(&mut self) -> u64 {
        self.version += 1;
        self.version
    }

    fn put(&mut self, folder: &str, raw: &[u8], received: DateTime<Utc>, draft: bool) -> String {
        let version = self.next();
        let id = format!("m{version}=");
        let mail = parse::read(raw, None);
        let files = mail.iter().flat_map(|mail| &mail.attachments);
        let mut files: Vec<File> = files
            .map(|file| File {
                id: format!("f{version}-{}=", file.section),
                name: file.name.clone(),
                kind: file.mimetype.clone(),
                cid: None,
                is_inline: false,
                data: parse::file(raw, &file.section).unwrap(),
            })
            .collect();
        if String::from_utf8_lossy(raw).contains("Content-ID: <pic@x>") {
            files.push(File {
                id: format!("p{version}="),
                name: "pic.png".to_owned(),
                kind: "image/png".to_owned(),
                cid: Some("pic@x".to_owned()),
                is_inline: true,
                data: b"\x89PNG\r\n\x1a\n".to_vec(),
            });
        }
        let header = parse::read_header(raw).unwrap();
        self.mails.push(Stored {
            id: id.clone(),
            message_id: header.id,
            folder: folder.to_owned(),
            raw: raw.to_vec(),
            files,
            bcc: header
                .bcc
                .into_iter()
                .map(|person| person.address)
                .collect(),
            read: draft,
            flagged: false,
            draft,
            received,
            entered: version,
            changed: version,
        });
        id
    }

    pub(crate) fn by_id(&mut self, message_id: &str) -> Option<&mut Stored> {
        self.mails
            .iter_mut()
            .find(|mail| mail.message_id == message_id)
    }

    /// The Message-IDs of the mails in a folder.
    pub(crate) fn ids(&self, folder: &str) -> Vec<String> {
        self.mails
            .iter()
            .filter(|mail| mail.folder == folder)
            .map(|mail| mail.message_id.clone())
            .collect()
    }

    fn move_mail(&mut self, id: &str, to: &str) {
        let version = self.next();
        let mail = self.mails.iter_mut().find(|mail| mail.id == id).unwrap();
        let from = std::mem::replace(&mut mail.folder, to.to_owned());
        (mail.entered, mail.changed) = (version, version);
        self.left.push((id.to_owned(), from, version));
    }

    fn delete(&mut self, id: &str) {
        let version = self.next();
        if let Some(at) = self.mails.iter().position(|mail| mail.id == id) {
            let mail = self.mails.remove(at);
            self.left.push((mail.id, mail.folder, version));
        }
    }

    fn change(&mut self, id: &str, what: &Value) {
        let version = self.next();
        let mail = self.mails.iter_mut().find(|mail| mail.id == id).unwrap();
        mail.changed = version;
        if let Some(read) = what["isRead"].as_bool() {
            mail.read = read;
        }
        if let Some(status) = what["flag"]["flagStatus"].as_str() {
            mail.flagged = status == "flagged";
        }
        if let Some(id) = what["internetMessageId"].as_str() {
            assert!(mail.draft);
            mail.message_id = id.trim_matches(['<', '>']).to_owned();
        }
        for person in what["bccRecipients"].as_array().into_iter().flatten() {
            assert!(mail.draft);
            let address = person["emailAddress"]["address"].as_str().unwrap();
            mail.bcc.push(address.to_owned());
        }
    }

    fn send(&mut self, id: &str) {
        self.move_mail(id, "sentitems");
        let mail = self.mails.iter_mut().find(|mail| mail.id == id).unwrap();
        assert!(std::mem::take(&mut mail.draft));
        mail.received = Utc::now();
    }

    fn count(&mut self) -> bool {
        match &mut self.mails_left {
            None => true,
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                true
            }
        }
    }
}

fn item(mail: &Stored) -> Value {
    json!({
        "@odata.etag": "W/\"x\"",
        "id": mail.id,
        "internetMessageId": format!("<{}>", mail.message_id),
        "isRead": mail.read,
        "flag": { "flagStatus": if mail.flagged { "flagged" } else { "notFlagged" } },
        "receivedDateTime": mail.received.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "isDraft": mail.draft,
        "parentFolderId": mail.folder,
    })
}

impl Server {
    pub(crate) async fn start() -> Self {
        let folder = |(id, name): &(&str, &str)| Folder {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            parent: None,
        };
        let state = Arc::new(Mutex::new(State {
            folders: FOLDERS.iter().map(folder).collect(),
            mails: Vec::new(),
            left: Vec::new(),
            version: 0,
            person: ("me@example.org".to_owned(), "Asha Rao".to_owned()),
            access: "access-0".to_owned(),
            refresh: None,
            trouble: None,
            busy: 0,
            forgotten: 0,
            page: 50,
            mails_left: None,
            uploads: Vec::new(),
            requests: Vec::new(),
        }));
        let epoch = watch::channel(0).0;
        let (port, task) = listen(epoch.clone(), {
            let state = state.clone();
            move |stream| serve(stream, state.clone())
        })
        .await;
        Self {
            state,
            epoch,
            port,
            _task: task,
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn settings(&self) -> EmailSettings {
        let server = EmailServer {
            host: "127.0.0.1".to_owned(),
            port: self.port,
            security: EmailSecurity::None,
        };
        EmailSettings {
            provider: EmailProvider::Microsoft,
            username: String::new(),
            incoming: server.clone(),
            outgoing: server,
        }
    }

    /// Ends all connections.
    pub(crate) fn hang_up(&self) {
        self.epoch.send_modify(|n| *n += 1);
    }

    pub(crate) fn add_folder(&self, id: &str, name: &str, parent: Option<&str>) {
        self.state().folders.push(Folder {
            id: id.to_owned(),
            name: name.to_owned(),
            parent: parent.map(ToOwned::to_owned),
        });
    }

    pub(crate) fn remove_folder(&self, id: &str) {
        self.state().folders.retain(|folder| folder.id != id);
    }

    pub(crate) fn deliver(&self, folder: &str, raw: &str) {
        self.deliver_old(folder, raw, 0);
    }

    pub(crate) fn deliver_old(&self, folder: &str, raw: &str, days: i64) {
        let received = Utc::now() - Duration::days(days);
        self.state().put(folder, raw.as_bytes(), received, false);
    }

    /// Another app changes a mail.
    pub(crate) fn change(&self, message_id: &str, what: &Value) {
        let mut state = self.state();
        let id = state.by_id(message_id).unwrap().id.clone();
        state.change(&id, what);
    }

    pub(crate) fn move_mail(&self, message_id: &str, to: &str) {
        let mut state = self.state();
        let id = state.by_id(message_id).unwrap().id.clone();
        state.move_mail(&id, to);
    }

    pub(crate) fn delete(&self, message_id: &str) {
        let mut state = self.state();
        let id = state.by_id(message_id).unwrap().id.clone();
        state.delete(&id);
    }
}

struct Request {
    method: String,
    url: Url,
    header: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut BufReader<TcpStream>) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if stream.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    let mut words = line.split_whitespace();
    let method = words.next().unwrap().to_owned();
    let url = Url::parse("http://here").unwrap();
    let url = url.join(words.next().unwrap()).unwrap();
    let mut header = HashMap::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await?;
        let Some((name, value)) = line.trim().split_once(':') else {
            break;
        };
        header
            .entry(name.to_lowercase())
            .and_modify(|all: &mut String| {
                all.push_str(", ");
                all.push_str(value.trim());
            })
            .or_insert_with(|| value.trim().to_owned());
    }
    let length = header
        .get("content-length")
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    Ok(Some(Request {
        method,
        url,
        header,
        body,
    }))
}

enum Answer {
    Json(u16, Value),
    Raw(Vec<u8>),
    /// The connection ends instead.
    None,
}

/// Ids can have any character.
fn decoded(part: &str) -> String {
    let mut pieces = part.split('%');
    let mut whole = pieces.next().unwrap().to_owned();
    for piece in pieces {
        whole.push(char::from(u8::from_str_radix(&piece[..2], 16).unwrap()));
        whole.push_str(&piece[2..]);
    }
    whole
}

fn error(status: u16, code: &str) -> Answer {
    let what =
        json!({ "error": { "code": code, "message": format!("{code}!"), "innerError": {} } });
    Answer::Json(status, what)
}

async fn serve(stream: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    while let Some(request) = read_request(&mut stream).await? {
        let path = request.url.path().to_owned();
        if path.starts_with("/v1.0/me/messages/") && path.ends_with("/$value") {
            while !state.lock().unwrap().count() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        let host = request.header["host"].clone();
        let answer = answer(&mut state.lock().unwrap(), &request, &host);
        let (status, kind, body) = match answer {
            Answer::Json(status, value) => (status, "application/json", value.to_string().into()),
            Answer::Raw(raw) => (200, "text/plain", raw),
            Answer::None => return Ok(()),
        };
        let retry = if status == 429 {
            "Retry-After: 0\r\n"
        } else {
            ""
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n{retry}Content-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&body).await?;
        stream.flush().await?;
    }
    Ok(())
}

fn answer(state: &mut State, request: &Request, host: &str) -> Answer {
    let path = request.url.path();
    if path == "/common/oauth2/v2.0/token" {
        assert!(!request.header.contains_key("authorization"));
        return tokens(state, &request.body);
    }
    if let Some(upload) = path.strip_prefix("/upload/") {
        // Whoever knows the address may: the token isn't theirs to see.
        assert!(!request.header.contains_key("authorization"));
        return take_piece(state, upload.parse().unwrap(), request);
    }
    let path = path.strip_prefix("/v1.0/me").unwrap().to_owned();
    state.requests.push(format!("{} {path}", request.method));
    if request.header["authorization"] != format!("Bearer {}", state.access) {
        return error(401, "InvalidAuthenticationToken");
    }
    assert!(request.header["prefer"].contains("IdType=\"ImmutableId\""));
    if state.busy > 0 {
        state.busy -= 1;
        return error(429, "ApplicationThrottled");
    }
    let path: Vec<String> = path.split('/').skip(1).map(decoded).collect();
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let query: HashMap<String, String> = request.url.query_pairs().into_owned().collect();
    let base = format!("http://{host}/v1.0/me");
    match (request.method.as_str(), &path[..]) {
        ("GET", ["mailFolders", rest @ ..]) => folders(state, rest, &query, &base),
        ("POST", ["mailFolders"]) => {
            let what: Value = serde_json::from_slice(&request.body).unwrap();
            let name = what["displayName"].as_str().unwrap().to_owned();
            state.folders.push(Folder {
                id: format!("made-{name}"),
                name,
                parent: None,
            });
            Answer::Json(201, json!({}))
        }
        ("GET", ["messages"]) => {
            let filter = &query["$filter"];
            let wanted = filter
                .strip_prefix("internetMessageId eq '<")
                .and_then(|rest| rest.strip_suffix(">'"))
                .unwrap();
            let found = state.mails.iter().filter(|mail| mail.message_id == wanted);
            Answer::Json(200, json!({ "value": found.map(item).collect::<Vec<_>>() }))
        }
        ("POST", ["messages"]) => {
            assert_eq!(request.header["content-type"], "text/plain");
            let raw = parse::decode(parse::Coding::Base64, &request.body);
            let id = state.put("drafts", &raw, Utc::now(), true);
            let mail = state.mails.last().unwrap();
            assert_eq!(mail.id, id);
            Answer::Json(201, item(mail))
        }
        ("POST", ["sendMail"]) => {
            assert_eq!(request.header["content-type"], "text/plain");
            match state.trouble.take() {
                Some(Trouble::LostBefore) => return Answer::None,
                Some(Trouble::Refused) => return error(400, "ErrorInvalidRecipients"),
                after => {
                    let raw = parse::decode(parse::Coding::Base64, &request.body);
                    let id = state.put("drafts", &raw, Utc::now(), true);
                    state.send(&id);
                    if after.is_some() {
                        return Answer::None;
                    }
                }
            }
            Answer::Raw(Vec::new())
        }
        (method, ["messages", id, rest @ ..]) => {
            if !state.mails.iter().any(|mail| mail.id == *id) {
                return error(404, "ErrorItemNotFound");
            }
            mail(state, method, id, rest, request, host)
        }
        other => panic!("{other:?}"),
    }
}

fn tokens(state: &mut State, form: &[u8]) -> Answer {
    let form = Url::parse(&format!("x:?{}", std::str::from_utf8(form).unwrap())).unwrap();
    let form: HashMap<String, String> = form.query_pairs().into_owned().collect();
    let version = state.next();
    let refused = |code: &str, why: &str| {
        Answer::Json(400, json!({ "error": code, "error_description": why }))
    };
    match form["grant_type"].as_str() {
        "authorization_code" => {
            assert_eq!(form["code"], "the-code");
            assert!(!form["code_verifier"].is_empty() && !form["redirect_uri"].is_empty());
        }
        "refresh_token" if state.refresh.as_ref() == Some(&form["refresh_token"]) => {}
        "refresh_token" => return refused("invalid_grant", "AADSTS700082: Expired."),
        other => panic!("{other}"),
    }
    state.access = format!("access-{version}");
    state.refresh = Some(format!("refresh-{version}"));
    let claims = json!({ "preferred_username": state.person.0, "name": state.person.1 });
    let claims = parse::base64(claims.to_string().as_bytes());
    Answer::Json(
        200,
        json!({
            "access_token": state.access,
            "refresh_token": state.refresh,
            "expires_in": 3600,
            "id_token": format!("e30.{}.x", claims.trim_end_matches('=')),
        }),
    )
}

fn folders(state: &State, path: &[&str], query: &HashMap<String, String>, base: &str) -> Answer {
    let list = |parent: Option<&str>| {
        let children = |id: &str| {
            let is_child = |folder: &&Folder| folder.parent.as_deref() == Some(id);
            state.folders.iter().filter(is_child).count()
        };
        let folders: Vec<Value> = state
            .folders
            .iter()
            .filter(|folder| folder.parent.as_deref() == parent)
            .map(|folder| {
                json!({
                    "id": folder.id,
                    "displayName": folder.name,
                    "childFolderCount": children(&folder.id),
                })
            })
            .collect();
        Answer::Json(200, json!({ "value": folders }))
    };
    let Some((id, rest)) = path.split_first() else {
        return list(None);
    };
    if !state.folders.iter().any(|folder| folder.id == *id) {
        return error(404, "ErrorItemNotFound");
    }
    match rest {
        [] => Answer::Json(200, json!({ "id": id })),
        ["childFolders"] => list(Some(id)),
        ["messages"] => {
            // "receivedDateTime ge …" and maybe " and receivedDateTime le …"
            let (from, to) = range(&query["$filter"]);
            let mut mails = in_folder(state, id, from);
            mails.retain(|mail| to.is_none_or(|to| mail.received <= to));
            mails.truncate(query["$top"].parse().unwrap());
            Answer::Json(
                200,
                json!({ "value": mails.iter().map(|m| item(m)).collect::<Vec<_>>() }),
            )
        }
        ["messages", "delta"] => delta(state, id, query, &format!("{base}/mailFolders/{id}")),
        other => panic!("{other:?}"),
    }
}

type Range = (DateTime<Utc>, Option<DateTime<Utc>>);

fn range(filter: &str) -> Range {
    let time = |text: &str| -> DateTime<Utc> { text.parse().unwrap() };
    let mut parts = filter.split(" and ");
    let from = parts.next().unwrap().strip_prefix("receivedDateTime ge ");
    let to = parts
        .next()
        .map(|part| time(part.strip_prefix("receivedDateTime le ").unwrap()));
    (time(from.unwrap()), to)
}

/// A folder's mails, the newest first.
fn in_folder<'a>(state: &'a State, folder: &str, from: DateTime<Utc>) -> Vec<&'a Stored> {
    let mut mails: Vec<&Stored> = state
        .mails
        .iter()
        .filter(|mail| mail.folder == folder && mail.received >= from)
        .collect();
    mails.sort_by_key(|mail| std::cmp::Reverse((mail.received, mail.entered)));
    mails
}

/// Cursors say which state of the mailbox they are from, where the list was, and since when mails
/// matter.
fn delta(state: &State, folder: &str, query: &HashMap<String, String>, base: &str) -> Answer {
    let link = |kind: &str, version: u64, offset: usize, from: DateTime<Utc>| {
        format!(
            "{base}/messages/delta?{kind}={version}_{offset}_{}",
            from.timestamp()
        )
    };
    let read = |token: &String| {
        let mut parts = token.split('_').map(|part| part.parse::<i64>().unwrap());
        let mut part = || parts.next().unwrap();
        let (version, offset, from) = (part(), part(), part());
        (
            u64::try_from(version).unwrap(),
            usize::try_from(offset).unwrap(),
            DateTime::from_timestamp(from, 0).unwrap(),
        )
    };
    if let Some(token) = query.get("$deltatoken") {
        let (version, _, from) = read(token);
        if version < state.forgotten {
            return error(410, "SyncStateNotFound");
        }
        let mut items = Vec::new();
        for (id, left, when) in &state.left {
            if left == folder && *when > version {
                items.push(json!({ "id": id, "@removed": { "reason": "deleted" } }));
            }
        }
        for mail in in_folder(state, folder, from) {
            if mail.entered > version {
                // It may have been away.
                items.retain(|item| item["id"] != mail.id.as_str());
                items.push(item(mail));
            } else if mail.changed > version {
                items.push(json!({
                    "id": mail.id,
                    "isRead": mail.read,
                    "flag": item(mail)["flag"],
                }));
            }
        }
        let next = link("$deltatoken", state.version, 0, from);
        return Answer::Json(200, json!({ "value": items, "@odata.deltaLink": next }));
    }
    let (version, offset, from) = match query.get("$skiptoken") {
        Some(token) => read(token),
        None => {
            assert!(query["$select"].contains("receivedDateTime"));
            let from = query
                .get("$filter")
                .map_or(DateTime::UNIX_EPOCH, |filter| range(filter).0);
            (state.version, 0, from)
        }
    };
    if version < state.forgotten {
        return error(410, "SyncStateNotFound");
    }
    // What came since is told in the next round.
    let mut all = in_folder(state, folder, from);
    all.retain(|mail| mail.entered <= version);
    let end = (offset + state.page).min(all.len());
    let items: Vec<Value> = all[offset.min(end)..end].iter().map(|m| item(m)).collect();
    let mut answer = json!({ "value": items });
    if end < all.len() {
        answer["@odata.nextLink"] = link("$skiptoken", version, end, from).into();
    } else {
        answer["@odata.deltaLink"] = link("$deltatoken", version, 0, from).into();
    }
    Answer::Json(200, answer)
}

fn mail(
    state: &mut State,
    method: &str,
    id: &str,
    path: &[&str],
    request: &Request,
    host: &str,
) -> Answer {
    let what = || -> Value { serde_json::from_slice(&request.body).unwrap() };
    let at = state.mails.iter().position(|mail| mail.id == id).unwrap();
    let mail = &mut state.mails[at];
    match (method, path) {
        ("GET", ["$value"]) => Answer::Raw(mail.raw.clone()),
        ("GET", ["attachments"]) => {
            let files: Vec<Value> = mail
                .files
                .iter()
                .map(|file| {
                    json!({
                        "@odata.type": "#microsoft.graph.fileAttachment",
                        "id": file.id,
                        "name": file.name,
                        "contentType": file.kind,
                        "size": file.data.len(),
                        "isInline": file.is_inline,
                        "contentId": file.cid,
                    })
                })
                .collect();
            Answer::Json(200, json!({ "value": files }))
        }
        ("GET", ["attachments", file, "$value"]) => {
            match mail.files.iter().find(|other| other.id == *file) {
                Some(file) => Answer::Raw(file.data.clone()),
                None => error(404, "ErrorItemNotFound"),
            }
        }
        ("POST", ["attachments"]) => {
            let what = what();
            let data = what["contentBytes"].as_str().unwrap().as_bytes();
            mail.files.push(File {
                id: String::new(),
                name: what["name"].as_str().unwrap().to_owned(),
                kind: what["contentType"].as_str().unwrap().to_owned(),
                cid: None,
                is_inline: false,
                data: parse::decode(parse::Coding::Base64, data),
            });
            Answer::Json(201, json!({}))
        }
        ("POST", ["attachments", "createUploadSession"]) => {
            let what = what();
            let file = &what["AttachmentItem"];
            state.uploads.push((
                id.to_owned(),
                file["name"].as_str().unwrap().to_owned(),
                usize::try_from(file["size"].as_u64().unwrap()).unwrap(),
                Vec::new(),
            ));
            let url = format!("http://{host}/upload/{}", state.uploads.len() - 1);
            Answer::Json(201, json!({ "uploadUrl": url }))
        }
        ("PATCH", []) => {
            state.change(id, &what());
            Answer::Json(200, json!({}))
        }
        ("DELETE", []) => {
            state.delete(id);
            Answer::Raw(Vec::new())
        }
        ("POST", ["move"]) => {
            let to = what()["destinationId"].as_str().unwrap().to_owned();
            assert!(state.folders.iter().any(|folder| folder.id == to), "{to}");
            state.move_mail(id, &to);
            Answer::Json(201, json!({ "id": id }))
        }
        ("POST", ["send"]) => match state.trouble.take() {
            Some(Trouble::LostBefore) => Answer::None,
            Some(Trouble::Refused) => error(400, "ErrorInvalidRecipients"),
            after => {
                state.send(id);
                if after.is_some() {
                    return Answer::None;
                }
                Answer::Raw(Vec::new())
            }
        },
        other => panic!("{other:?}"),
    }
}

fn take_piece(state: &mut State, upload: usize, request: &Request) -> Answer {
    let (draft, name, size, data) = &mut state.uploads[upload];
    let from = data.len();
    let to = from + request.body.len();
    assert!(request.body.len() < 4 * 1024 * 1024);
    assert_eq!(
        request.header["content-range"],
        format!("bytes {from}-{}/{size}", to - 1)
    );
    data.extend_from_slice(&request.body);
    if to < *size {
        return Answer::Json(200, json!({ "nextExpectedRanges": [format!("{to}-")] }));
    }
    let file = File {
        id: String::new(),
        name: name.clone(),
        kind: String::new(),
        cid: None,
        is_inline: false,
        data: std::mem::take(data),
    };
    let draft = draft.clone();
    let mail = state.mails.iter_mut().find(|mail| mail.id == draft);
    mail.unwrap().files.push(file);
    Answer::Json(201, json!({}))
}
