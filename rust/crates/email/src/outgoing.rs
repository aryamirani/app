//! Writing mails: plain text and HTML, with the mail they answer quoted below for people whose
//! mail apps show one mail at a time.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeZone};
use estuary_base::{
    api::{
        email::{EmailPerson, EmailRecipients},
        types::{FormattedText, MediaUpload},
    },
    error::CoreError,
};
use lettre::{
    Address, Message,
    message::{
        Attachment, Mailbox, Mailboxes, MessageBuilder, MultiPart, SinglePart,
        header::{Bcc, ContentType, HeaderName, HeaderValue, Headers},
    },
};

use crate::{
    html,
    parse::{self, Mail},
    recipients,
    store::MessageRow,
};

/// What the files of one mail may add up to: most providers refuse mails over 25 MB, which files
/// reach at three quarters of that.
const MAX_FILES: u64 = 18 * 1024 * 1024;
/// Marks Message-IDs made up here for mails that had none ([`parse::read_header`]).
const MADE_UP: &str = "@without-id.invalid";
/// How many of a thread's mails a reply names, at most.
const MAX_REFERENCES: usize = 30;

/// A file to send, read already.
#[derive(Debug, Clone)]
pub(crate) struct File {
    pub(crate) name: String,
    pub(crate) mimetype: String,
    pub(crate) data: Vec<u8>,
}

/// A mail as the user wrote it.
#[derive(Debug)]
pub(crate) struct Draft<'a> {
    pub(crate) from: EmailPerson,
    pub(crate) recipients: &'a EmailRecipients,
    /// The chat's, without "Re:".
    pub(crate) subject: &'a str,
    pub(crate) text: String,
    /// The same, formatted.
    pub(crate) html: Option<String>,
    /// The mail it follows.
    pub(crate) answered: Option<&'a MessageRow>,
    pub(crate) files: Vec<File>,
}

/// A mail ready to go.
#[derive(Debug)]
pub(crate) struct Written {
    /// As its readers get it.
    pub(crate) raw: Vec<u8>,
    pub(crate) mail: Mail,
    pub(crate) recipients: Vec<String>,
}

/// Reads the files the user attached.
pub(crate) async fn read_files(uploads: &[MediaUpload]) -> Result<Vec<File>, CoreError> {
    let failed =
        |e: std::io::Error| CoreError::invalid_argument(format!("cannot read the file: {e}"));
    let mut total = 0;
    for upload in uploads {
        total += tokio::fs::metadata(&upload.path)
            .await
            .map_err(failed)?
            .len();
    }
    if total > MAX_FILES {
        return Err(CoreError::invalid_argument(format!(
            "too big for email: files can have {} MB together",
            MAX_FILES / 1024 / 1024
        )));
    }
    let mut files = Vec::with_capacity(uploads.len());
    for upload in uploads {
        files.push(File {
            name: upload.filename.clone(),
            mimetype: upload.mimetype.clone(),
            data: tokio::fs::read(&upload.path).await.map_err(failed)?,
        });
    }
    Ok(files)
}

/// What the composer wrote, as text and (if it's formatted) HTML.
pub(crate) fn typed(text: FormattedText) -> (String, Option<String>) {
    let html = text
        .html
        .map(|html| ammonia::clean(&html))
        .filter(|html| !html.trim().is_empty());
    (text.body, html)
}

/// Where a mail waits until it's in the Sent folder. Only for Message-IDs made here.
pub(crate) fn file_of(account_dir: &Path, message_id: &str) -> Option<PathBuf> {
    let (local, _) = message_id.rsplit_once('@')?;
    let ours = local.len() == 32 && local.bytes().all(|b| b.is_ascii_hexdigit());
    ours.then(|| outbox_dir(account_dir).join(format!("{local}.eml")))
}

pub(crate) fn outbox_dir(account_dir: &Path) -> PathBuf {
    account_dir.join("outbox")
}

fn new_message_id(address: &str) -> Result<String, CoreError> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)
        .map_err(|e| CoreError::storage(format!("no random numbers: {e}")))?;
    let local: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let domain = address.rsplit_once('@').map_or("localhost", |(_, d)| d);
    Ok(format!("{local}@{domain}"))
}

pub(crate) fn address(address: &str) -> Result<Address, CoreError> {
    address
        .parse()
        .map_err(|_| CoreError::invalid_argument(format!("{address} isn't an email address")))
}

fn mailbox(person: &EmailPerson) -> Result<Mailbox, CoreError> {
    let name = person
        .name
        .as_deref()
        .map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|name| !name.is_empty());
    Ok(Mailbox::new(name, address(&person.address)?))
}

/// "On Mon, 28 Dec 2026 at 14:05, Asha Rao" and their address: what mail apps, Estuary's too,
/// know a quote by.
fn introduction(answered: &MessageRow) -> (String, &str) {
    let written: DateTime<Local> = Local
        .timestamp_millis_opt(answered.timestamp_ms)
        .single()
        .unwrap_or_else(Local::now);
    let when = written.format("%a, %-d %b %Y at %H:%M");
    let name = answered.from.name.as_deref().unwrap_or_default();
    (
        format!("On {when}, {name}").trim_end().to_owned(),
        &answered.from.address,
    )
}

fn with_quote(text: &str, answered: &MessageRow) -> String {
    let (introduction, address) = introduction(answered);
    let mut whole = format!("{text}\n\n{introduction} <{address}> wrote:\n");
    for line in answered.text.lines() {
        whole.push_str(if line.starts_with('>') || line.is_empty() {
            ">"
        } else {
            "> "
        });
        whole.push_str(line);
        whole.push('\n');
    }
    whole
}

fn html_of(text: &str) -> String {
    html::escape(text)
        .replace("\r\n", "\n")
        .replace('\n', "<br>")
}

fn html_with_quote(html: &str, answered: &MessageRow) -> String {
    let (introduction, address) = introduction(answered);
    let address = html::escape(address);
    let quoted = answered
        .html
        .clone()
        .unwrap_or_else(|| html_of(&answered.text));
    // The marks other mail apps fold a quote by are Gmail's.
    format!(
        "<div dir=\"auto\">{html}</div><br><div class=\"gmail_quote\">\
         <div dir=\"ltr\" class=\"gmail_attr\">{} &lt;<a href=\"mailto:{address}\">{address}</a>&gt; \
         wrote:<br></div><blockquote class=\"gmail_quote\" style=\"margin:0 0 0 .8ex;\
         border-left:1px solid #ccc;padding-left:1ex\">{quoted}</blockquote></div>",
        html::escape(&introduction)
    )
}

fn in_brackets<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    ids.map(|id| format!("<{id}>"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Message-ID its sender gave it, that can stand in a header as it is.
pub(crate) fn is_real_id(id: &str) -> bool {
    !id.ends_with(MADE_UP)
        && id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
}

/// What a mail in a chat is about, as its readers see it. `chat`: what the chat's mails are.
pub(crate) fn subject(chat: &str, is_answer: bool) -> String {
    if is_answer && !chat.is_empty() {
        format!("Re: {}", parse::plain_subject(chat))
    } else {
        chat.to_owned()
    }
}

/// What's quoted below `text`: nothing below files alone.
pub(crate) fn quoted<'a>(text: &str, answered: Option<&'a MessageRow>) -> Option<&'a MessageRow> {
    answered.filter(|answered| !text.trim().is_empty() && !answered.text.is_empty())
}

/// A mail with everything but its content.
fn begin(
    from: &EmailPerson,
    people: &EmailRecipients,
    subject: String,
    answered: Option<&MessageRow>,
) -> Result<MessageBuilder, CoreError> {
    if recipients::everyone(people).next().is_none() {
        return Err(CoreError::invalid_argument(
            "say who the mail goes to first",
        ));
    }
    let id = new_message_id(&from.address)?;
    let mut builder = Message::builder()
        .message_id(Some(format!("<{id}>")))
        .date_now()
        .from(mailbox(from)?)
        .subject(subject);
    for person in &people.to {
        builder = builder.to(mailbox(person)?);
    }
    for person in &people.cc {
        builder = builder.cc(mailbox(person)?);
    }
    for person in &people.bcc {
        // Left out again when it's written.
        builder = builder.bcc(mailbox(person)?);
    }
    if let Some(answered) = answered.filter(|a| is_real_id(&a.message_id)) {
        // The oldest first, as each mail app before added itself at the end.
        let mut thread: Vec<&str> = answered
            .links
            .iter()
            .rev()
            .map(String::as_str)
            .filter(|id| is_real_id(id))
            .collect();
        thread.push(&answered.message_id);
        if thread.len() > MAX_REFERENCES {
            thread.drain(1..=thread.len() - MAX_REFERENCES);
        }
        builder = builder
            .in_reply_to(in_brackets(std::iter::once(answered.message_id.as_str())))
            .references(in_brackets(thread.into_iter()));
    }
    Ok(builder)
}

fn finish(
    message: Result<Message, lettre::error::Error>,
    people: &EmailRecipients,
) -> Result<Written, CoreError> {
    let mut message =
        message.map_err(|e| CoreError::invalid_argument(format!("cannot write this mail: {e}")))?;
    if people.to.is_empty() && people.cc.is_empty() {
        // What mail apps write when everyone got it unseen.
        message.headers_mut().insert_raw(HeaderValue::new(
            HeaderName::new_from_ascii_str("To"),
            "undisclosed-recipients:;".to_owned(),
        ));
    }
    let raw = message.formatted();
    // Read as others will, so the files have the places the server will give them.
    let mut mail = parse::read(&raw, None)
        .ok_or_else(|| CoreError::invalid_argument("cannot write this mail"))?;
    mail.bcc.clone_from(&people.bcc);
    Ok(Written {
        raw,
        recipients: recipients::everyone(people)
            .map(|person| person.address.clone())
            .collect(),
        mail,
    })
}

/// A sent mail as the user keeps it: with who got it unseen.
pub(crate) fn with_bcc(raw: Vec<u8>, bcc: &[EmailPerson]) -> Vec<u8> {
    let people: Mailboxes = bcc
        .iter()
        .filter_map(|person| mailbox(person).ok())
        .collect();
    if people.iter().next().is_none() {
        return raw;
    }
    let mut header = Headers::new();
    header.set(Bcc::from(people));
    let mut copy = header.to_string().into_bytes();
    copy.extend(raw);
    copy
}

/// Takes a mail that was written here apart: itself without its files, and those.
pub(crate) fn without_files(raw: &[u8]) -> Option<(Vec<u8>, Vec<File>)> {
    let content = parse::content(raw)?;
    let mut mail = parse::header_alone(raw);
    mail.extend_from_slice(b"MIME-Version: 1.0\r\n");
    // Its parts begin with fields of their own.
    mail.extend(match content.html {
        Some(html) => MultiPart::alternative_plain_html(content.text, html).formatted(),
        None => SinglePart::plain(content.text).formatted(),
    });
    let files = content
        .files
        .into_iter()
        .map(|(name, mimetype, data)| File {
            name,
            mimetype,
            data,
        });
    Some((mail, files.collect()))
}

/// Writes a reaction to `mail`: Gmail shows the emoji at the mail, other apps a short mail.
pub(crate) fn react(
    from: &EmailPerson,
    people: &EmailRecipients,
    chat_subject: &str,
    mail: &MessageRow,
    emoji: &str,
) -> Result<Written, CoreError> {
    let name = from.name.as_deref().unwrap_or(&from.address);
    let kind = ContentType::parse(&format!("text/{}; charset=utf-8", parse::GOOGLE_REACTION))
        .map_err(|e| CoreError::invalid_argument(format!("cannot write this reaction: {e}")))?;
    let reaction = serde_json::json!({ "emoji": emoji, "version": 1 }).to_string();
    // In this order: apps take the last kind they know, and some the first or last there is.
    let body = MultiPart::alternative()
        .singlepart(SinglePart::plain(format!("{name} reacted with {emoji}")))
        .singlepart(SinglePart::builder().header(kind).body(reaction))
        .singlepart(SinglePart::html(format!(
            "<div style=\"font-size:2em\">{emoji}</div><div>{} reacted with {emoji}</div>",
            html::escape(name)
        )));
    let builder = begin(from, people, subject(chat_subject, true), Some(mail))?;
    finish(builder.multipart(body), people)
}

/// Writes the mail.
pub(crate) fn write(draft: Draft<'_>) -> Result<Written, CoreError> {
    let people = draft.recipients;
    if draft.text.trim().is_empty() && draft.files.is_empty() {
        return Err(CoreError::invalid_argument("write something first"));
    }
    let builder = begin(
        &draft.from,
        people,
        subject(draft.subject, draft.answered.is_some()),
        draft.answered,
    )?;
    let text = draft.text.trim_end().to_owned();
    // Files alone need no text, and so no quote.
    let body = (!text.is_empty()).then(|| {
        let html = draft.html.clone().unwrap_or_else(|| html_of(&text));
        match quoted(&text, draft.answered) {
            Some(answered) => MultiPart::alternative_plain_html(
                with_quote(&text, answered),
                html_with_quote(&html, answered),
            ),
            None => MultiPart::alternative_plain_html(
                text.clone(),
                format!("<div dir=\"auto\">{html}</div>"),
            ),
        }
    });
    let message = if draft.files.is_empty() {
        match body {
            Some(body) => builder.multipart(body),
            None => builder.body(String::new()),
        }
    } else {
        let mut files = draft.files.into_iter().map(|file| -> SinglePart {
            let kind = ContentType::parse(&file.mimetype)
                .or_else(|_| ContentType::parse("application/octet-stream"))
                .unwrap_or(ContentType::TEXT_PLAIN);
            Attachment::new(file.name).body(file.data, kind)
        });
        let mixed = MultiPart::mixed();
        let first = match body {
            Some(body) => Some(mixed.multipart(body)),
            None => files.next().map(|file| mixed.singlepart(file)),
        };
        match first {
            Some(first) => builder.multipart(files.fold(first, MultiPart::singlepart)),
            None => builder.body(String::new()),
        }
    };
    let mut written = finish(message, people)?;
    // The text is what the user typed, whatever it looks like.
    let shown = draft.html.as_deref().map(|html| html::shown(html, true));
    let mail = &mut written.mail;
    mail.html = shown.and_then(|shown| shown.html);
    mail.text = text;
    mail.had_quote = false;
    mail.is_designed = false;
    mail.reaction = None;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::State;

    fn person(address: &str, name: Option<&str>) -> EmailPerson {
        EmailPerson {
            address: address.to_owned(),
            name: name.map(ToOwned::to_owned),
        }
    }

    fn answered() -> MessageRow {
        MessageRow {
            id: 1,
            message_id: "two@x.org".to_owned(),
            thread: "t".to_owned(),
            from: person("asha@x.org", Some("Asha Rão")),
            from_me: false,
            reply_to: Vec::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            timestamp_ms: 1_700_000_000_000,
            subject: "Lunch".to_owned(),
            links: vec!["one@x.org".to_owned(), "abc@without-id.invalid".to_owned()],
            text: "Noon?\n\nOr one?".to_owned(),
            html: None,
            attachments: Vec::new(),
            had_quote: false,
            is_designed: false,
            is_seen: true,
            is_flagged: false,
            is_list: false,
            state: State::Done,
        }
    }

    fn recipients() -> EmailRecipients {
        EmailRecipients {
            to: vec![person("asha@x.org", Some("Asha Rão"))],
            cc: vec![person("ravi@x.org", None)],
            ..EmailRecipients::default()
        }
    }

    fn draft<'a>(recipients: &'a EmailRecipients, answered: Option<&'a MessageRow>) -> Draft<'a> {
        Draft {
            from: person("me@example.org", Some("Zoë")),
            recipients,
            subject: "Lunch",
            text: "One is fine.\nSee you <there>".to_owned(),
            html: None,
            answered,
            files: Vec::new(),
        }
    }

    #[test]
    fn an_answer_quotes_and_names_what_it_answers() {
        let (recipients, answered) = (recipients(), answered());
        let written = write(draft(&recipients, Some(&answered))).unwrap();
        let read = parse::read(&written.raw, None).unwrap();
        assert_eq!(read.subject, "Re: Lunch");
        assert_eq!(read.id, written.mail.id);
        assert_eq!(read.links, ["two@x.org", "one@x.org"]);
        assert_eq!(read.from, Some(person("me@example.org", Some("Zoë"))));
        assert_eq!(
            (read.to, read.cc),
            (recipients.to.clone(), recipients.cc.clone())
        );
        // Others' apps find the quote, and show what the user wrote.
        assert!(read.had_quote);
        assert_eq!(read.text, "One is fine.\nSee you <there>");
        assert_eq!(written.mail.text, read.text);
        assert!(!written.mail.had_quote);
        assert_eq!(written.recipients, ["asha@x.org", "ravi@x.org"]);
        let raw = String::from_utf8_lossy(&written.raw).into_owned();
        assert!(!raw.contains("without-id"), "{raw}");
        assert!(raw.lines().all(|line| line.len() < 998));
    }

    #[test]
    fn the_first_mail_has_no_quote_or_re() {
        let recipients = recipients();
        let written = write(draft(&recipients, None)).unwrap();
        let read = parse::read(&written.raw, None).unwrap();
        assert_eq!(read.subject, "Lunch");
        assert!(read.links.is_empty() && !read.had_quote);
        assert!(file_of(Path::new("a"), &written.mail.id).is_some());
        assert_eq!(file_of(Path::new("a"), "../../evil@x.org"), None);
    }

    #[test]
    fn formatting_and_files_survive() {
        let recipients = recipients();
        let mut draft = draft(&recipients, None);
        draft.html = Some("One is <b>fine</b>.".to_owned());
        draft.text = "One is fine.".to_owned();
        draft.files = vec![
            File {
                name: "grüße \"1\".pdf".to_owned(),
                mimetype: "application/pdf".to_owned(),
                data: vec![1, 2, 3, 0, 255],
            },
            File {
                name: "a.jpg".to_owned(),
                mimetype: "nonsense".to_owned(),
                data: vec![9; 5000],
            },
        ];
        let written = write(draft).unwrap();
        assert_eq!(written.mail.html.as_deref(), Some("One is <b>fine</b>."));
        let files = &written.mail.attachments;
        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0].section.as_str(), files[0].name.as_str()),
            ("2", "grüße 1.pdf")
        );
        assert_eq!(files[1].mimetype, "image/jpeg");
        assert_eq!(parse::file(&written.raw, "2").unwrap(), [1, 2, 3, 0, 255]);
        assert_eq!(parse::file(&written.raw, "3").unwrap().len(), 5000);
        assert_eq!(parse::file(&written.raw, "4"), None);
    }

    #[test]
    fn what_looks_like_a_quote_stays_when_the_user_typed_it() {
        let recipients = recipients();
        let mut draft = draft(&recipients, None);
        draft.text =
            "Look:\n\nOn Mon, 1 Jan 2024 at 10:00, Asha <asha@x.org> wrote:\n> hi".to_owned();
        let text = draft.text.clone();
        assert_eq!(write(draft).unwrap().mail.text, text);
    }

    #[test]
    fn who_got_it_unseen_is_only_in_the_users_copy() {
        let mut people = recipients();
        people.bcc = vec![person("zoe@x.org", Some("Zoé")), person("mia@x.org", None)];
        let written = write(draft(&people, None)).unwrap();
        assert_eq!(
            written.recipients,
            ["asha@x.org", "ravi@x.org", "zoe@x.org", "mia@x.org"]
        );
        assert_eq!(written.mail.bcc, people.bcc);
        let raw = String::from_utf8(written.raw.clone()).unwrap();
        for word in ["bcc", "zoe", "mia"] {
            assert!(!raw.to_lowercase().contains(word), "{word} in {raw}");
        }
        let copy = parse::read(&with_bcc(written.raw.clone(), &people.bcc), None).unwrap();
        assert_eq!((copy.id, copy.bcc), (written.mail.id, people.bcc.clone()));
        assert_eq!((copy.text, copy.to), (written.mail.text, people.to.clone()));
        assert_eq!(with_bcc(written.raw.clone(), &[]), written.raw);

        // Nobody but them.
        (people.to, people.cc) = (Vec::new(), Vec::new());
        let written = write(draft(&people, None)).unwrap();
        assert_eq!(written.recipients, ["zoe@x.org", "mia@x.org"]);
        let raw = String::from_utf8(written.raw).unwrap();
        assert!(raw.contains("To: undisclosed-recipients:;\r\n"), "{raw}");
        assert!(written.mail.to.is_empty() && written.mail.cc.is_empty());
    }

    #[test]
    fn a_reaction_is_one_to_gmail_and_a_short_mail_to_others() {
        let (recipients, answered) = (recipients(), answered());
        let me = person("me@example.org", Some("Zoë <3"));
        let written = react(&me, &recipients, "Lunch", &answered, "👍🏽").unwrap();
        let mail = &written.mail;
        assert_eq!(mail.reaction.as_deref(), Some("👍🏽"));
        assert_eq!(mail.links, ["two@x.org", "one@x.org"]);
        assert_eq!(mail.subject, "Re: Lunch");
        assert!(mail.attachments.is_empty() && !mail.is_designed);
        assert!(
            mail.text.ends_with("Zoë <3 reacted with 👍🏽"),
            "{}",
            mail.text
        );
        let raw = String::from_utf8(written.raw).unwrap();
        let place = |kind: &str| raw.find(kind).unwrap_or_else(|| panic!("{kind} in {raw}"));
        assert!(place("text/plain") < place("text/vnd.google.email-reaction+json"));
        assert!(place("text/vnd.google.email-reaction+json") < place("text/html"));
        assert!(raw.contains("In-Reply-To: <two@x.org>\r\n"), "{raw}");
    }

    #[test]
    fn refuses_what_cant_be_sent() {
        let someone = recipients();
        let mut nothing = draft(&someone, None);
        nothing.text = " \n".to_owned();
        assert!(write(nothing).is_err());
        let nobody = EmailRecipients::default();
        assert!(write(draft(&nobody, None)).is_err());
        let wrong = EmailRecipients {
            to: vec![person("a@x.org\r\nBcc: b@x.org", None)],
            ..EmailRecipients::default()
        };
        assert!(write(draft(&wrong, None)).is_err());
        // Line breaks in a name or subject can't add headers.
        let sly = EmailRecipients {
            to: vec![person("a@x.org", Some("A\r\nBcc: b@x.org"))],
            ..EmailRecipients::default()
        };
        let mut sly = draft(&sly, None);
        sly.subject = "Hi\r\nBcc: c@x.org";
        let raw = String::from_utf8(write(sly).unwrap().raw).unwrap();
        assert!(!raw.contains("\nBcc:"), "{raw}");
    }
}
