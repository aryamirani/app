//! Reading a mail: who, when, what it answers, what it says and the files it came with.
//!
//! Small mails are fetched whole. Of big ones only the header and the text parts are, and put
//! together into a mail again ([`assemble`]), so there's one way of reading them.

use async_imap::imap_proto::{BodyStructure, ContentEncoding};
use estuary_base::api::{email::EmailPerson, types::MediaKind};
use mail_parser::{AddressList, HeaderName, Message, MessageParser, MessagePart, TextList};
use serde::{Deserialize, Serialize};

use crate::{
    bulk::Signs,
    html::{self, Shown},
    quotes,
};

/// Pictures inside a mail smaller than this are icons, not something to look at.
const ICON_BYTES: u64 = 5 * 1024;
/// The most text parts read of one mail.
const MAX_TEXTS: usize = 6;
/// Longer lists of recipients are cut: replies to that many go nowhere good.
const MAX_PEOPLE: usize = 200;
/// A plain version shorter than this only says to look at the other one.
const LEAST_PLAIN: u64 = 300;
/// The kind of part (under "text") that Gmail's reactions are in.
pub(crate) const GOOGLE_REACTION: &str = "vnd.google.email-reaction+json";

/// The fields fetched first, for all new mails at once: enough to know a mail again and to
/// decide how much of it to fetch.
pub(crate) const FIRST_FIELDS: &str =
    "MESSAGE-ID DATE FROM SUBJECT LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST LIST-POST";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Coding {
    Plain,
    Base64,
    QuotedPrintable,
}

/// A file a mail came with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Attachment {
    /// Its place in the mail, as IMAP numbers parts ("2", "1.3").
    pub(crate) section: String,
    pub(crate) name: String,
    pub(crate) mimetype: String,
    pub(crate) size: u64,
    pub(crate) coding: Coding,
}

impl Attachment {
    pub(crate) fn kind(&self) -> MediaKind {
        match self.mimetype.split('/').next() {
            // Drawings can hold scripts, and few pictures of other kinds can be shown.
            Some("image")
                if matches!(
                    self.mimetype.as_str(),
                    "image/jpeg"
                        | "image/png"
                        | "image/gif"
                        | "image/webp"
                        | "image/bmp"
                        | "image/heic"
                        | "image/heif"
                        | "image/avif"
                ) =>
            {
                MediaKind::Image
            }
            Some("video") => MediaKind::Video,
            Some("audio") => MediaKind::Audio,
            _ => MediaKind::File,
        }
    }
}

/// What a mail says and has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Mail {
    /// Its Message-ID, without the brackets; made up from the rest if it has none.
    pub(crate) id: String,
    /// The mails it answers or follows, the closest first.
    pub(crate) links: Vec<String>,
    pub(crate) subject: String,
    pub(crate) from: Option<EmailPerson>,
    pub(crate) reply_to: Vec<EmailPerson>,
    pub(crate) to: Vec<EmailPerson>,
    pub(crate) cc: Vec<EmailPerson>,
    /// Only in the user's own copies of what they sent.
    pub(crate) bcc: Vec<EmailPerson>,
    /// When it was written, by the sender's clock (Unix ms).
    pub(crate) date_ms: Option<i64>,
    pub(crate) signs: Signs,
    pub(crate) text: String,
    pub(crate) html: Option<String>,
    pub(crate) had_quote: bool,
    pub(crate) is_designed: bool,
    pub(crate) attachments: Vec<Attachment>,
    /// It's a reaction to the mail it answers: the emoji, or several with spaces between.
    pub(crate) reaction: Option<String>,
}

/// `subject` without "Re:" and the like, to compare subjects by.
pub(crate) fn base_subject(subject: &str) -> String {
    estuary_base::search::fold(mail_parser::thread_name(subject).trim())
}

/// `subject` without "Re:" and the like, to name a chat with.
pub(crate) fn plain_subject(subject: &str) -> String {
    mail_parser::thread_name(subject).trim().to_owned()
}

pub(crate) fn is_answer(subject: &str) -> bool {
    base_subject(subject).len() < estuary_base::search::fold(subject.trim()).len()
}

fn one_line(text: &str, max: usize) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    html::truncate(&mut line, max);
    line
}

fn people(list: Option<AddressList<'_>>) -> Vec<EmailPerson> {
    let mut people: Vec<EmailPerson> = Vec::new();
    for mailbox in list.iter().flat_map(AddressList::mailboxes) {
        let Some(address) = mailbox.address().map(|a| a.trim().to_lowercase()) else {
            continue;
        };
        if !address.contains('@') || people.iter().any(|p| p.address == address) {
            continue;
        }
        let name = mailbox
            .name()
            .map(|name| one_line(name.trim().trim_matches(['"', '\'']), 100))
            .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(&address));
        people.push(EmailPerson { address, name });
        if people.len() == MAX_PEOPLE {
            break;
        }
    }
    people
}

fn ids(list: Option<TextList<'_>>) -> Vec<String> {
    list.iter()
        .flat_map(TextList::iter)
        .map(|id| id.trim().trim_matches(['<', '>']).to_owned())
        .filter(|id| !id.is_empty() && id.len() < 1000)
        .collect()
}

/// A number for `text` that's the same everywhere (FNV-1a).
fn number(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Reads a header (of a whole mail, or [`FIRST_FIELDS`] of one).
pub(crate) fn read_header(raw: &[u8]) -> Option<Mail> {
    let message = MessageParser::new().parse_headers(raw)?;
    let headers = message.headers();
    let field = |name: &str| {
        headers
            .get(name)
            .map(|h| String::from_utf8_lossy(h.raw_value()).trim().to_owned())
    };
    let subject = one_line(message.subject().unwrap_or_default(), 500);
    let from = people(message.from())
        .into_iter()
        .next()
        .or_else(|| people(message.sender()).into_iter().next());
    let date_ms = message.date().map(|date| date.to_timestamp() * 1000);
    let id = message
        .message_id()
        .map(|id| id.trim().trim_matches(['<', '>']).to_owned())
        .filter(|id| !id.is_empty() && id.len() < 1000)
        .unwrap_or_else(|| {
            let from = from.as_ref().map_or("", |p| p.address.as_str());
            let what = format!("{from}\n{}\n{subject}", field("Date").unwrap_or_default());
            format!("{:016x}@without-id.invalid", number(&what))
        });
    let mut links = ids(message.in_reply_to());
    for reference in ids(message.references()).into_iter().rev() {
        if !links.contains(&reference) {
            links.push(reference);
        }
    }
    links.retain(|link| *link != id);
    links.truncate(100);
    Some(Mail {
        id,
        links,
        from,
        reply_to: people(message.reply_to()),
        to: people(message.to()),
        cc: people(message.cc()),
        bcc: people(message.bcc()),
        date_ms,
        signs: Signs {
            unsubscribe: headers.contains(HeaderName::ListUnsubscribe),
            one_click: headers.contains("List-Unsubscribe-Post"),
            // "NO", or a web page, on newsletters.
            discussion: field("List-Post")
                .is_some_and(|post| post.to_lowercase().contains("mailto:")),
            list: headers.contains(HeaderName::ListId),
            wanted: false,
        },
        subject,
        ..Mail::default()
    })
}

/// A part of a mail that isn't made of others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Leaf {
    pub(crate) section: String,
    pub(crate) mimetype: String,
    pub(crate) charset: Option<String>,
    pub(crate) flowed: bool,
    pub(crate) name: Option<String>,
    pub(crate) coding: Coding,
    /// As it is in the mail, encoded.
    pub(crate) size: u64,
    /// "attachment", rather than shown in the text.
    pub(crate) attached: bool,
    pub(crate) id: Option<String>,
    /// The section of the "multipart/alternative" it's one version in.
    pub(crate) version_of: Option<String>,
}

impl Leaf {
    fn is_text(&self) -> bool {
        !self.attached
            && self.name.is_none()
            && matches!(self.mimetype.as_str(), "text/plain" | "text/html")
    }

    fn decoded_size(&self) -> u64 {
        match self.coding {
            Coding::Base64 => self.size / 4 * 3,
            _ => self.size,
        }
    }
}

fn child(section: &str, index: usize) -> String {
    if section.is_empty() {
        (index + 1).to_string()
    } else {
        format!("{section}.{}", index + 1)
    }
}

/// The parts of a whole mail.
fn leaves(part: MessagePart<'_>, section: &str, version_of: Option<&str>, found: &mut Vec<Leaf>) {
    let kind = part.content_type();
    if part.is_multipart() {
        let alternative = part.is_content_type("multipart", "alternative");
        for (i, inner) in part.children().enumerate() {
            let own = section.to_owned();
            let version_of = if alternative {
                Some(own.as_str())
            } else {
                version_of
            };
            leaves(inner, &child(section, i), version_of, found);
        }
        return;
    }
    let mimetype = kind.map_or_else(
        || "text/plain".to_owned(),
        |kind| {
            let subtype = kind.subtype().unwrap_or("plain");
            format!("{}/{subtype}", kind.ctype()).to_lowercase()
        },
    );
    let attached = part
        .content_disposition()
        .is_some_and(|disposition| disposition.ctype().eq_ignore_ascii_case("attachment"));
    let name = part.attachment_name().map(ToOwned::to_owned).or_else(|| {
        let subject = part.nested()?.headers().subject()?.to_owned();
        Some(format!("{subject}.eml"))
    });
    found.push(Leaf {
        // A mail of one part: IMAP calls it "1".
        section: if section.is_empty() { "1" } else { section }.to_owned(),
        mimetype,
        charset: None,
        flowed: false,
        name,
        coding: match part.encoding() {
            mail_parser::Encoding::Base64 => Coding::Base64,
            mail_parser::Encoding::QuotedPrintable => Coding::QuotedPrintable,
            mail_parser::Encoding::None => Coding::Plain,
        },
        size: part.raw_body().len() as u64,
        attached,
        id: part
            .content_id()
            .map(|id| id.trim_matches(['<', '>']).to_owned()),
        version_of: version_of.map(ToOwned::to_owned),
    });
}

/// The parts of a mail as the server describes it.
pub(crate) fn described_leaves(structure: &BodyStructure<'_>) -> Vec<Leaf> {
    let mut found = Vec::new();
    described(structure, "", None, &mut found);
    found
}

fn described(
    structure: &BodyStructure<'_>,
    section: &str,
    version_of: Option<&str>,
    found: &mut Vec<Leaf>,
) {
    let (common, other) = match structure {
        BodyStructure::Multipart { common, bodies, .. } => {
            let alternative = common.ty.subtype.eq_ignore_ascii_case("alternative");
            for (i, inner) in bodies.iter().enumerate() {
                let version_of = if alternative {
                    Some(section)
                } else {
                    version_of
                };
                described(inner, &child(section, i), version_of, found);
            }
            return;
        }
        BodyStructure::Basic { common, other, .. }
        | BodyStructure::Text { common, other, .. }
        | BodyStructure::Message { common, other, .. } => (common, other),
    };
    let parameter = |name: &str| {
        common
            .ty
            .params
            .iter()
            .flatten()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then(|| value.to_string()))
    };
    // Names come as they are in the header, encoded in one of three ways: read them as one.
    let disposition = common.disposition.as_ref();
    let mut header = String::from("Content-Disposition: attachment");
    for (key, value) in disposition
        .iter()
        .flat_map(|d| d.params.iter().flatten())
        .chain(common.ty.params.iter().flatten())
    {
        let key = key.to_lowercase();
        let key = if key.starts_with("name") {
            format!("file{key}")
        } else {
            key
        };
        if key.starts_with("filename") && !header.contains(&format!("; {key}=")) {
            let value = value.replace(['"', '\r', '\n', '\\'], "");
            if key.ends_with('*') {
                header.push_str(&format!("; {key}={value}"));
            } else {
                header.push_str(&format!("; {key}=\"{value}\""));
            }
        }
    }
    header.push_str("\r\n\r\n");
    let name = MessageParser::new()
        .parse(header.as_bytes())
        .and_then(|part| part.attachment_name().map(ToOwned::to_owned));
    found.push(Leaf {
        section: if section.is_empty() { "1" } else { section }.to_owned(),
        mimetype: format!("{}/{}", common.ty.ty, common.ty.subtype).to_lowercase(),
        charset: parameter("charset"),
        flowed: parameter("format").is_some_and(|f| f.eq_ignore_ascii_case("flowed")),
        name,
        coding: match &other.transfer_encoding {
            ContentEncoding::Base64 => Coding::Base64,
            ContentEncoding::QuotedPrintable => Coding::QuotedPrintable,
            _ => Coding::Plain,
        },
        size: u64::from(other.octets),
        attached: disposition.is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment")),
        id: other
            .id
            .as_ref()
            .map(|id| id.trim_matches(['<', '>']).to_owned()),
        version_of: version_of.map(ToOwned::to_owned),
    });
}

/// The text parts to fetch of a big mail: its designed version, or for mass mail the plain
/// one, which is much smaller (if it says anything).
pub(crate) fn wanted_texts(leaves: &[Leaf], bulk: bool) -> Vec<&Leaf> {
    let has = |mimetype: &str, group: &str, least: u64| {
        leaves.iter().any(|leaf| {
            leaf.is_text()
                && leaf.mimetype == mimetype
                && leaf.size >= least
                && leaf.version_of.as_deref() == Some(group)
        })
    };
    leaves
        .iter()
        .filter(|leaf| leaf.is_text())
        .filter(|leaf| {
            let Some(group) = leaf.version_of.as_deref() else {
                return true;
            };
            let wanted = if bulk && has("text/plain", group, LEAST_PLAIN) {
                "text/plain"
            } else {
                "text/html"
            };
            leaf.mimetype == wanted || !has(wanted, group, 0)
        })
        .take(MAX_TEXTS)
        .collect()
}

/// The header of a mail (or of the whole one that `raw` is), without what it says about how the
/// content is written.
pub(crate) fn header_alone(raw: &[u8]) -> Vec<u8> {
    let mut mail = Vec::with_capacity(1024);
    let mut skipping = false;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line.trim_ascii().is_empty() {
            break;
        }
        if !line[0].is_ascii_whitespace() {
            let lower = line[..line.len().min(16)].to_ascii_lowercase();
            skipping = lower.starts_with(b"content-") || lower.starts_with(b"mime-version");
        }
        if !skipping {
            mail.extend_from_slice(line);
        }
    }
    if !mail.is_empty() && !mail.ends_with(b"\n") {
        mail.extend_from_slice(b"\r\n");
    }
    mail
}

/// A mail of only the parts fetched, with the header of the whole one.
pub(crate) fn assemble(header: &[u8], texts: &[(&Leaf, &[u8])]) -> Vec<u8> {
    const BOUNDARY: &str = "=_estuary_parts_5b1f0c";
    let mut mail = header_alone(header);
    mail.extend_from_slice(
        format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"{BOUNDARY}\"\r\n\r\n"
        )
        .as_bytes(),
    );
    for (leaf, data) in texts {
        let charset = leaf
            .charset
            .as_deref()
            .unwrap_or("utf-8")
            .replace(['"', '\r', '\n'], "");
        let flowed = if leaf.flowed { "; format=flowed" } else { "" };
        let coding = match leaf.coding {
            Coding::Plain => "8bit",
            Coding::Base64 => "base64",
            Coding::QuotedPrintable => "quoted-printable",
        };
        mail.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Type: {}; charset=\"{charset}\"{flowed}\r\n\
                 Content-Transfer-Encoding: {coding}\r\n\r\n",
                leaf.mimetype
            )
            .as_bytes(),
        );
        mail.extend_from_slice(data);
        mail.extend_from_slice(b"\r\n");
    }
    mail.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    mail
}

/// Other kinds of text (calendars, AMP pages, what mail apps tell each other) aren't for reading.
fn is_plain(part: &MessagePart<'_>) -> bool {
    part.content_type().is_none_or(|kind| {
        kind.ctype().eq_ignore_ascii_case("text")
            && kind
                .subtype()
                .is_none_or(|subtype| subtype.eq_ignore_ascii_case("plain"))
    })
}

fn is_html(part: &MessagePart<'_>) -> bool {
    part.is_content_type("text", "html")
}

/// Reads a whole mail. `described`: the parts of the mail this one was assembled from, or `None`
/// if it's complete.
pub(crate) fn read(raw: &[u8], described: Option<&[Leaf]>) -> Option<Mail> {
    let mut mail = read_header(raw)?;
    let message = MessageParser::new().parse(raw)?;
    let mut parts = Vec::new();
    let complete = match described {
        Some(described) => {
            parts.extend_from_slice(described);
            false
        }
        None => {
            leaves(message.root_part(), "", None, &mut parts);
            true
        }
    };

    let plain = |part: &MessagePart<'_>| {
        let text = part.text().unwrap_or_default();
        let kind = part.content_type();
        let is = |name: &str, value: &str| {
            kind.and_then(|kind| kind.attribute(name))
                .is_some_and(|given| given.eq_ignore_ascii_case(value))
        };
        if is("format", "flowed") {
            quotes::unwrap_flowed(&text, is("delsp", "yes"))
        } else {
            text.into_owned()
        }
    };
    let all_plain: Vec<String> = message
        .text_body()
        .filter(is_plain)
        .map(|part| plain(&part))
        .take(MAX_TEXTS)
        .collect();
    let whole = quotes::is_forward(&mail.subject, "")
        || all_plain.iter().any(|text| quotes::is_forward("", text));
    let show_plain = |text: &str| {
        if whole {
            Shown {
                text: quotes::tidy(text),
                ..Shown::default()
            }
        } else {
            let visible = quotes::visible_text(text);
            Shown {
                text: visible.text,
                had_quote: visible.had_quote,
                ..Shown::default()
            }
        }
    };
    let mut pieces: Vec<Shown> = message
        .html_body()
        .filter(|part| is_plain(part) || is_html(part))
        .take(MAX_TEXTS)
        .map(|part| {
            if is_html(&part) {
                let source = part.text().unwrap_or_default();
                let whole = whole || (all_plain.is_empty() && quotes::is_forward("", &source));
                html::shown(&source, whole)
            } else {
                show_plain(&plain(&part))
            }
        })
        .collect();
    if pieces
        .iter()
        .all(|piece| piece.text.is_empty() && piece.pictures.is_empty())
    {
        pieces.extend(all_plain.iter().map(|text| show_plain(text)));
    }
    let mut pictures: Vec<String> = pieces.iter().flat_map(|p| p.pictures.clone()).collect();
    pictures.dedup();
    pieces.retain(|piece| !piece.text.is_empty());
    mail.had_quote = pieces.iter().any(|piece| piece.had_quote);
    mail.is_designed = pieces.iter().any(|piece| piece.is_designed)
        || (!complete
            && parts
                .iter()
                .any(|leaf| leaf.is_text() && leaf.mimetype == "text/html")
            && !message.html_body().any(|part| is_html(&part)));
    if pieces.iter().any(|piece| piece.html.is_some()) {
        let html: Vec<String> = pieces
            .iter()
            .map(|piece| {
                piece
                    .html
                    .clone()
                    .unwrap_or_else(|| html::escape(&piece.text).replace('\n', "<br>"))
            })
            .collect();
        mail.html = Some(html.join("<br><br>"));
    }
    let texts: Vec<&str> = pieces.iter().map(|piece| piece.text.as_str()).collect();
    mail.text = texts.join("\n\n");
    if mail.text.len() > html::MAX_TEXT {
        mail.html = None;
        mail.is_designed = true;
        html::truncate(&mut mail.text, html::MAX_TEXT);
    }
    mail.attachments = files(&parts, &pictures);
    if complete {
        mail.reaction = reaction(&message, &parts, &mail);
    }
    Some(mail)
}

/// `text` as emojis write it, if it's exactly one.
pub(crate) fn one_emoji(text: &str) -> Option<&'static str> {
    emojis::get(text.trim()).map(emojis::Emoji::as_str)
}

/// What `mail` reacts with, if it's a reaction: Gmail's kind, the standard's (RFC 9078), or what
/// Outlook writes to people whose mail isn't at Microsoft.
fn reaction(message: &Message<'_>, parts: &[Leaf], mail: &Mail) -> Option<String> {
    #[derive(Deserialize)]
    struct Google {
        emoji: String,
        version: i64,
    }
    if mail.links.is_empty() || !mail.attachments.is_empty() {
        return None;
    }
    let is_placed = |part: &MessagePart<'_>, how: &str| {
        part.content_disposition()
            .is_some_and(|disposition| disposition.ctype().eq_ignore_ascii_case(how))
    };
    if let Some(part) = message.parts().find(|part| {
        part.is_content_type("text", GOOGLE_REACTION) && !is_placed(part, "attachment")
    }) {
        let reaction: Google = serde_json::from_str(part.text()?.trim()).ok()?;
        return (reaction.version == 1)
            .then(|| one_emoji(&reaction.emoji))
            .flatten()
            .map(ToOwned::to_owned);
    }
    if let Some(part) = message
        .parts()
        .find(|part| is_plain(part) && is_placed(part, "reaction"))
    {
        // With text of its own beside it, it's more than a reaction.
        let is_all = parts.iter().filter(|leaf| leaf.is_text()).count() == 1
            || message
                .root_part()
                .is_content_type("multipart", "alternative");
        let text = part.text()?;
        let emojis: Vec<&str> = text
            .split_whitespace()
            .map(one_emoji)
            .collect::<Option<_>>()?;
        return (is_all && !emojis.is_empty() && emojis.len() <= 5).then(|| emojis.join(" "));
    }
    if mail.text.contains(html::OUTLOOK_REACTED) {
        let part = message.html_body().find(is_html)?;
        return html::outlook_reaction(&part.text()?).map(ToOwned::to_owned);
    }
    None
}

/// The files among a mail's parts. `pictures`: the ones its text shows.
fn files(parts: &[Leaf], pictures: &[String]) -> Vec<Attachment> {
    let mut files = Vec::new();
    for leaf in parts {
        // Proof of who wrote it, and what a program says about delivering it.
        let is_paperwork = matches!(
            leaf.mimetype.as_str(),
            "application/pgp-signature"
                | "application/pkcs7-signature"
                | "application/x-pkcs7-signature"
                | "message/delivery-status"
                | "message/disposition-notification"
                | "text/rfc822-headers"
                | "text/x-amp-html"
                | "text/vnd.google.email-reaction+json"
                | "application/ms-tnef"
        );
        if leaf.is_text() || is_paperwork {
            continue;
        }
        let size = leaf.decoded_size();
        if !leaf.attached
            && leaf.mimetype.starts_with("image/")
            && let Some(id) = &leaf.id
        {
            // One of the text's pictures: only what is there to be looked at.
            let shown = pictures
                .iter()
                .any(|p| p == id || p.replace("%40", "@") == *id);
            if !shown || size < ICON_BYTES {
                continue;
            }
        }
        let name = leaf
            .name
            .as_deref()
            .map(file_name)
            .filter(|n| !n.is_empty());
        let mimetype = match (leaf.mimetype.as_str(), &name) {
            ("application/octet-stream", Some(name)) => kind_by_name(name)
                .unwrap_or("application/octet-stream")
                .to_owned(),
            (known, _) => known.to_owned(),
        };
        files.push(Attachment {
            name: name.unwrap_or_else(|| unnamed(&mimetype)),
            section: leaf.section.clone(),
            mimetype,
            size,
            coding: leaf.coding,
        });
    }
    files
}

/// A file's name without anything that would put it in another folder.
fn file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        // Characters that turn the writing direction around, to pass "exe.gpj" off as a picture.
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    let mut clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.len() > 150 {
        let ending = clean.rfind('.').map(|dot| clean[dot..].to_owned());
        html::truncate(&mut clean, 130);
        clean.push_str(
            ending
                .as_deref()
                .filter(|e| e.len() < 16)
                .unwrap_or_default(),
        );
    }
    clean
}

fn unnamed(mimetype: &str) -> String {
    let ending = match mimetype {
        "text/calendar" => return "invite.ics".to_owned(),
        "message/rfc822" => return "mail.eml".to_owned(),
        "image/jpeg" => "jpg",
        "text/plain" => "txt",
        other => match other.split_once('/') {
            Some((_, sub)) if sub.len() <= 5 && sub.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                sub
            }
            _ => return "file".to_owned(),
        },
    };
    format!("file.{ending}")
}

/// The kind of a file by its ending, for files sent as "just bytes".
pub(crate) fn kind_by_name(name: &str) -> Option<&'static str> {
    let ending = name.rsplit_once('.')?.1.to_lowercase();
    Some(match ending.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => return None,
    })
}

/// A part's bytes as they were before they were encoded for the mail.
pub(crate) fn decode(coding: Coding, data: &[u8]) -> Vec<u8> {
    let coding = match coding {
        Coding::Plain => return data.to_vec(),
        Coding::Base64 => "base64",
        Coding::QuotedPrintable => "quoted-printable",
    };
    let mut part = format!(
        "Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: {coding}\r\n\r\n"
    )
    .into_bytes();
    part.extend_from_slice(data);
    MessageParser::new()
        .parse(&part)
        .map(|part| part.root_part().decoded().into_owned())
        .unwrap_or_default()
}

/// The file at `section` of a whole mail.
pub(crate) fn file(raw: &[u8], section: &str) -> Option<Vec<u8>> {
    fn find(part: MessagePart<'_>, section: &str) -> Option<Vec<u8>> {
        if !part.is_multipart() {
            return (section.is_empty() || section == "1").then(|| part.decoded().into_owned());
        }
        let (index, rest) = section.split_once('.').unwrap_or((section, ""));
        let index = index.parse::<usize>().ok()?.checked_sub(1)?;
        find(part.children().nth(index)?, rest)
    }
    find(MessageParser::new().parse(raw)?.root_part(), section)
}

/// What's in a mail that was written here.
pub(crate) struct Content {
    pub(crate) text: String,
    pub(crate) html: Option<String>,
    /// Name, kind and data.
    pub(crate) files: Vec<(String, String, Vec<u8>)>,
}

pub(crate) fn content(raw: &[u8]) -> Option<Content> {
    let mut parts = Vec::new();
    leaves(
        MessageParser::new().parse(raw)?.root_part(),
        "",
        None,
        &mut parts,
    );
    let text = |mimetype: &str| {
        let part = parts
            .iter()
            .find(|part| part.is_text() && part.mimetype == mimetype)?;
        Some(String::from_utf8_lossy(&file(raw, &part.section)?).into_owned())
    };
    Some(Content {
        text: text("text/plain").unwrap_or_default(),
        html: text("text/html"),
        files: parts
            .iter()
            .filter(|part| part.attached)
            .filter_map(|part| {
                let name = part.name.clone().unwrap_or_default();
                Some((name, part.mimetype.clone(), file(raw, &part.section)?))
            })
            .collect(),
    })
}

/// A mail's pictures by their Content-ID, as data URLs.
pub(crate) type OwnPictures = Vec<(String, String)>;

/// A mail's own HTML and pictures, to show it as it was sent; its text (`Err`) if it has no HTML.
pub(crate) fn original(raw: &[u8]) -> Option<(Result<String, String>, OwnPictures)> {
    /// All of a mail's pictures together may be this big; the rest stay out.
    const MAX_PICTURES: usize = 16 * 1024 * 1024;
    let message = MessageParser::new().parse(raw)?;
    let html: Vec<String> = message
        .html_body()
        .filter(|part| part.is_content_type("text", "html"))
        .filter_map(|part| part.text().map(std::borrow::Cow::into_owned))
        .collect();
    if html.is_empty() {
        let text: Vec<String> = message
            .text_body()
            .filter_map(|part| part.text().map(std::borrow::Cow::into_owned))
            .collect();
        return Some((Err(text.join("\n\n")), Vec::new()));
    }
    let mut pictures = Vec::new();
    let mut total = 0;
    for part in message.parts() {
        let (Some(id), Some(kind)) = (part.content_id(), part.content_type()) else {
            continue;
        };
        if !kind.ctype().eq_ignore_ascii_case("image") {
            continue;
        }
        total += part.decoded_len();
        if total > MAX_PICTURES {
            break;
        }
        let mimetype = format!("image/{}", kind.subtype().unwrap_or_default());
        if let Some(url) = picture_url(&mimetype, &part.decoded()) {
            pictures.push((id.trim_matches(['<', '>']).to_owned(), url));
        }
    }
    Some((Ok(html.join("<hr>")), pictures))
}

/// A picture as a data URL, if it's of a kind that is nothing but a picture.
pub(crate) fn picture_url(mimetype: &str, data: &[u8]) -> Option<String> {
    let mimetype = mimetype.to_lowercase();
    matches!(
        mimetype.strip_prefix("image/")?,
        "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp"
    )
    .then(|| format!("data:{mimetype};base64,{}", base64(data)))
}

pub(crate) fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bits = u32::from(chunk[0]) << 16
            | u32::from(chunk.get(1).copied().unwrap_or(0)) << 8
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(LETTERS[(bits >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(text: &str) -> Mail {
        read(text.replace('\n', "\r\n").as_bytes(), None).unwrap()
    }

    /// A mail made of `parts` (their headers and content), one version each.
    fn versions(fields: &str, parts: &[&str]) -> Vec<u8> {
        let parts: String = parts
            .iter()
            .map(|part| format!("--b\r\n{part}\r\n"))
            .collect();
        format!(
            "Message-ID: <r@x.org>\r\nFrom: Asha <asha@x.org>\r\nSubject: Re: Lunch\r\n{fields}\
             MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n\
             {parts}--b--\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn knows_reactions() {
        const TO: &str = "In-Reply-To: <1@x.org>\r\n";
        let plain = "Content-Type: text/plain; charset=utf-8\r\n\r\nAsha reacted via Gmail";
        let html = "Content-Type: text/html; charset=utf-8\r\n\r\n<p>Asha reacted via Gmail</p>";
        let google = |json: &str| {
            format!(
                "Content-Type: text/vnd.google.email-reaction+json; charset=utf-8\r\n\r\n{json}"
            )
        };
        let read_one = |fields: &str, json: &str| {
            read(&versions(fields, &[plain, &google(json), html]), None).unwrap()
        };
        let mail = read_one(TO, "{\"emoji\":\"👍\",\"version\":1}");
        assert_eq!(mail.reaction.as_deref(), Some("👍"));
        // Shown like this when its mail isn't here.
        assert_eq!(mail.text, "Asha reacted via Gmail");
        assert!(mail.attachments.is_empty());
        for json in [
            "{\"emoji\":\"👍\",\"version\":2}",
            "{\"emoji\":\"👍👍\",\"version\":1}",
            "{\"emoji\":\"yes\",\"version\":1}",
            "👍",
        ] {
            assert_eq!(read_one(TO, json).reaction, None, "{json}");
        }
        let valid = "{\"emoji\":\"❤\",\"version\":1}";
        assert_eq!(read_one("", valid).reaction, None);
        assert_eq!(read_one(TO, valid).reaction.as_deref(), Some("❤️"));

        // The standard's way.
        let standard = |body: &str| {
            let mail = format!(
                "Message-ID: <r@x.org>\r\n{TO}Content-Type: text/plain; charset=utf-8\r\n\
                 Content-Disposition: reaction\r\n\r\n{body}\r\n"
            );
            read(mail.as_bytes(), None).unwrap().reaction
        };
        assert_eq!(standard("👍 🎉").as_deref(), Some("👍 🎉"));
        assert_eq!(standard("👍 thanks"), None);

        // Outlook's, for those elsewhere.
        let outlook = "Content-Type: text/html; charset=utf-8\r\n\r\n<div><img alt=\"heart\" \
             src=\"cid:a\"> Asha Rao reacted to your message:</div>";
        let mail = read(&versions(TO, &[outlook]), None).unwrap();
        assert_eq!(mail.reaction.as_deref(), Some("❤️"));
    }

    /// Calendars, AMP pages and the like come beside the text for reading.
    #[test]
    fn reads_only_what_is_for_reading() {
        let amp =
            "Content-Type: text/x-amp-html; charset=utf-8\r\n\r\n<!doctype html><html amp4email>";
        let html =
            "Content-Type: text/html; charset=utf-8\r\n\r\n<h1>Your order</h1><p>It's here.</p>";
        for parts in [vec![amp, html], vec![html, amp], vec![html]] {
            let mail = read(&versions("", &parts), None).unwrap();
            assert_eq!(mail.text, "Your order\n\nIt's here.");
            assert!(mail.attachments.is_empty());
        }
    }

    #[test]
    fn a_plain_version_that_says_nothing_isnt_fetched() {
        let leaf = |section: &str, mimetype: &str, size: u64| Leaf {
            section: section.to_owned(),
            mimetype: mimetype.to_owned(),
            charset: None,
            flowed: false,
            name: None,
            coding: Coding::Plain,
            size,
            attached: false,
            id: None,
            version_of: Some(String::new()),
        };
        let wanted = |plain: u64, bulk: bool| -> Vec<String> {
            let leaves = [
                leaf("1", "text/plain", plain),
                leaf("2", "text/html", 90_000),
            ];
            let wanted = wanted_texts(&leaves, bulk);
            wanted.iter().map(|leaf| leaf.section.clone()).collect()
        };
        assert_eq!(wanted(5000, true), ["1"]);
        assert_eq!(wanted(40, true), ["2"]);
        assert_eq!(wanted(5000, false), ["2"]);
        assert_eq!(wanted_texts(&[leaf("1", "text/plain", 4)], true).len(), 1);
    }

    #[test]
    fn reads_an_ordinary_answer() {
        let mail = mail(
            "From: =?utf-8?Q?Zo=C3=AB?= <Zoe@Example.org>\n\
             To: \"Rao, Asha\" <asha@example.org>, ravi@example.org\n\
             Cc: Team <team@example.org>\n\
             Reply-To: zoe@home.example\n\
             Subject: Re: Lunch\n\
             Date: Tue, 3 Nov 2026 10:15:00 +0530\n\
             Message-ID: <3@example.org>\n\
             In-Reply-To: <2@example.org>\n\
             References: <1@example.org> <2@example.org>\n\
             Content-Type: text/plain; charset=iso-8859-1\n\
             Content-Transfer-Encoding: quoted-printable\n\n\
             Caf=E9 at one?\n\nOn 2 Nov 2026, Asha wrote:\n> Lunch?\n",
        );
        assert_eq!(mail.id, "3@example.org");
        assert_eq!(mail.links, ["2@example.org", "1@example.org"]);
        assert_eq!(mail.text, "Café at one?");
        assert!(mail.had_quote);
        assert_eq!(mail.html, None);
        let from = mail.from.unwrap();
        assert_eq!(
            (from.address.as_str(), from.name.as_deref()),
            ("zoe@example.org", Some("Zoë"))
        );
        assert_eq!(mail.to[0].name.as_deref(), Some("Rao, Asha"));
        assert_eq!(mail.to[1].name, None);
        assert_eq!(mail.cc.len(), 1);
        assert_eq!(mail.reply_to[0].address, "zoe@home.example");
        assert_eq!(mail.date_ms, Some(1_793_681_100_000));
        assert_eq!(base_subject(&mail.subject), "lunch");
        assert!(is_answer(&mail.subject) && !is_answer("Lunch"));
    }

    const WITH_FILES: &str = "From: asha@example.org\n\
         Message-ID: <f@example.org>\n\
         Subject: Plans\n\
         MIME-Version: 1.0\n\
         Content-Type: multipart/mixed; boundary=a\n\n\
         --a\nContent-Type: multipart/related; boundary=b\n\n\
         --b\nContent-Type: multipart/alternative; boundary=c\n\n\
         --c\nContent-Type: text/plain\n\nThe plans\n\
         --c\nContent-Type: text/html\n\n<b>The</b> plans <img src=\"cid:pic\">\n--c--\n\
         --b\nContent-Type: image/png\nContent-ID: <logo>\nContent-Transfer-Encoding: base64\n\nAAAA\n--b--\n\
         --a\nContent-Type: application/octet-stream; name=\"x.pdf\"\n\
         Content-Disposition: attachment; filename=\"../../plan.pdf\"\n\
         Content-Transfer-Encoding: base64\n\nJVBERi0x\n\
         --a\nContent-Type: application/pgp-signature\n\nabc\n--a--\n";

    #[test]
    fn numbers_files_as_the_server_does() {
        let mail = mail(WITH_FILES);
        assert_eq!(mail.text, "The plans");
        assert_eq!(mail.html.as_deref(), Some("<b>The</b> plans"));
        assert_eq!(
            mail.attachments,
            [Attachment {
                section: "2".to_owned(),
                name: "plan.pdf".to_owned(),
                mimetype: "application/pdf".to_owned(),
                size: 6,
                coding: Coding::Base64,
            }]
        );
        assert_eq!(decode(Coding::Base64, b"JVBERi0x"), b"%PDF-1");
    }

    #[test]
    fn a_mail_put_together_from_parts_reads_the_same() {
        let raw = WITH_FILES.replace('\n', "\r\n");
        let whole = read(raw.as_bytes(), None).unwrap();
        let message = MessageParser::new().parse(raw.as_bytes()).unwrap();
        let mut parts = Vec::new();
        leaves(message.root_part(), "", None, &mut parts);
        let sections: Vec<&str> = parts.iter().map(|leaf| leaf.section.as_str()).collect();
        assert_eq!(sections, ["1.1.1", "1.1.2", "1.2", "2", "3"]);
        let wanted = wanted_texts(&parts, false);
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].section, "1.1.2");
        // Its plain version is too short to stand for the mail.
        assert_eq!(wanted_texts(&parts, true)[0].section, "1.1.2");
        let header = raw.split_once("\r\n\r\n").unwrap().0;
        let texts = [(
            wanted[0],
            b"<b>The</b> plans <img src=\"cid:pic\">".as_slice(),
        )];
        let again = read(&assemble(header.as_bytes(), &texts), Some(&parts)).unwrap();
        assert_eq!(again, whole);
    }

    #[test]
    fn a_mail_without_an_id_gets_the_same_one_each_time() {
        let text = "From: a@example.org\nDate: Tue, 3 Nov 2026 10:15:00 +0530\nSubject: Hi\n\n";
        let first = read_header(text.as_bytes()).unwrap().id;
        assert!(first.ends_with("@without-id.invalid"));
        assert_eq!(first, mail(&format!("{text}Hello")).id);
        assert_ne!(
            first,
            read_header(text.replace("Hi", "Ho").as_bytes()).unwrap().id
        );
    }

    #[test]
    fn reads_what_the_header_says_about_sending() {
        let signs = mail(
            "From: a@example.org\nList-Unsubscribe: <https://x.example/u>\nList-Post: NO\n\
             List-Unsubscribe-Post: List-Unsubscribe=One-Click\n\nx",
        )
        .signs;
        assert!(signs.unsubscribe && signs.one_click && !signs.discussion);
        let list = mail("From: a@example.org\nList-Post: <mailto:all@example.org>\n\nx").signs;
        assert!(list.discussion && !list.unsubscribe && !list.one_click);
    }

    #[test]
    fn odd_mail_doesnt_break_it() {
        for text in [
            "",
            "\n",
            "Subject: x",
            "no header at all",
            "Content-Type: multipart/mixed\n\nx",
            "Content-Type: text/html; charset=nonsense\n\n<p>x",
            "From: @\nTo: <>\n\nx",
        ] {
            let _ = read(text.as_bytes(), None);
        }
        assert_eq!(
            mail("Content-Type: text/html; charset=nonsense\n\n<p>x").text,
            "x"
        );
        assert_eq!(mail("From: a@example.org\n\nHi").text, "Hi");
    }

    #[test]
    fn file_names_are_only_names() {
        assert_eq!(file_name("C:\\a\\b.txt"), "b.txt");
        assert_eq!(file_name("..\\..\\.bashrc"), "bashrc");
        assert_eq!(file_name("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert!(file_name(&format!("{}.pdf", "x".repeat(400))).ends_with(".pdf"));
        assert_eq!(unnamed("image/png"), "file.png");
    }

    #[test]
    fn writes_base64() {
        assert_eq!(base64(b"%PDF-1"), "JVBERi0x");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn the_original_keeps_its_pictures() {
        let (html, pictures) = original(WITH_FILES.replace('\n', "\r\n").as_bytes()).unwrap();
        assert!(html.unwrap().contains("cid:pic"));
        assert_eq!(
            pictures,
            [("logo".to_owned(), "data:image/png;base64,AAAA".to_owned())]
        );
        let (text, _) = original(b"From: a@example.org\r\n\r\nHi").unwrap();
        assert_eq!(text.unwrap_err(), "Hi");
    }
}
