//! What the API says about email: how to reach a mailbox, who a mail goes to, and what a mail in
//! a chat has besides its text. The API is in estuary-core's `api/email.rs`.

use super::types::ChatRef;

/// How a connection to a mail server is protected.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Enum,
)]
#[serde(rename_all = "snake_case")]
pub enum EmailSecurity {
    /// TLS from the start.
    Tls,
    /// Starts unencrypted and switches to TLS before signing in.
    StartTls,
    /// Not encrypted. Only for a server on this same device (a mail bridge): refused elsewhere.
    None,
}

/// One of a mailbox's servers.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Record,
)]
pub struct EmailServer {
    pub host: String,
    pub port: u16,
    pub security: EmailSecurity,
}

/// Who runs the mailbox, where signing in has a peculiarity the app explains.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Enum,
)]
#[serde(rename_all = "snake_case")]
pub enum EmailProvider {
    /// Gmail and Google Workspace: an app password, which needs 2-Step Verification.
    Google,
    /// iCloud Mail: an app-specific password.
    Apple,
    /// Yahoo and AOL: an app password.
    Yahoo,
    Fastmail,
    /// Outlook.com, Hotmail and Microsoft 365: no passwords, signing in happens in the browser.
    Microsoft,
    Other,
}

/// How to reach a mailbox: where mail is read (IMAP) and sent (SMTP), and as whom. At Microsoft:
/// where its mail API is, and where people sign in.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Record,
)]
pub struct EmailSettings {
    pub provider: EmailProvider,
    /// What the servers call the user: mostly the address.
    pub username: String,
    pub incoming: EmailServer,
    pub outgoing: EmailServer,
}

/// Someone a mail is from or goes to.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Record,
)]
pub struct EmailPerson {
    pub address: String,
    #[uniffi(default = None)]
    pub name: Option<String>,
}

/// Who the next mail in a chat goes to.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, estuary_ffi::Record,
)]
pub struct EmailRecipients {
    pub to: Vec<EmailPerson>,
    #[uniffi(default = [])]
    pub cc: Vec<EmailPerson>,
    /// They get it too, without the others being told.
    #[serde(default)]
    #[uniffi(default = [])]
    pub bcc: Vec<EmailPerson>,
    /// The user chose them (for the next mail only); else it's everyone on the latest one.
    #[serde(default)]
    #[uniffi(default = false)]
    pub is_custom: bool,
}

/// What a mail in a chat has besides its text.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailInfo {
    /// Everyone it went to, without the user.
    pub to: Vec<EmailPerson>,
    pub cc: Vec<EmailPerson>,
    /// On the user's own mails: who got it without the others being told.
    pub bcc: Vec<EmailPerson>,
    /// It went to the user too, or they got a copy (`bcc`: one the others don't know of).
    pub is_to_user: bool,
    pub is_cc_user: bool,
    pub is_bcc_user: bool,
    /// Its subject, when it isn't the chat's.
    pub subject: Option<String>,
    /// It has more than its text here shows: a design of its own, or earlier mails quoted below
    /// (`EstuaryCore::email_original` has all of it).
    pub has_more: bool,
    /// It was designed (a newsletter, a receipt): best seen as it was sent.
    pub is_designed: bool,
    /// One of the files a mail came with, shown as a message of its own: what's done to it is
    /// done to the mail.
    pub is_attachment: bool,
    /// The user can react to it (`EstuaryCore::react_to_email`): not to mail from lists and
    /// programs, or that went to very many.
    pub can_react: bool,
}

/// The mail quoted below an answer.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailQuote {
    pub from: EmailPerson,
    pub timestamp_ms: u64,
    pub text: String,
}

/// A mail as it would go out, for the user to check. Sending it takes `recipients` and
/// `reply_to` back (`EstuaryCore::send_email`), so that nothing that arrives meanwhile changes who
/// gets it or what it quotes.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailPreview {
    pub from: EmailPerson,
    pub recipients: EmailRecipients,
    pub subject: String,
    pub text: String,
    /// The text with its formatting, if it has any.
    pub html: Option<String>,
    /// The mail it answers.
    pub reply_to: Option<String>,
    /// What's quoted below the text.
    pub quote: Option<EmailQuote>,
}

/// The app's colours (0xRRGGBB), for showing a mail on the app's dark background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, estuary_ffi::Record)]
pub struct EmailColors {
    pub background: u32,
    pub text: u32,
    pub link: u32,
}

/// A mail as it was sent, to show on a page of its own.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailOriginal {
    /// A whole HTML page: no scripts, nothing loaded from anywhere, except pictures when they
    /// were asked for.
    pub html: String,
    /// It has pictures on the internet that were left out: loading them can tell the sender that
    /// the mail was opened, when, and from where.
    pub has_remote_pictures: bool,
}

/// An email account's own settings.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailAccountSettings {
    pub settings: EmailSettings,
    /// The name on mails the user sends.
    pub sender_name: Option<String>,
    /// How far back mail is kept here, in days; `None`: all of it.
    pub days: Option<u32>,
}

/// The senders in a chat, and where their mail goes.
#[derive(Debug, Clone, PartialEq, estuary_ffi::Record)]
pub struct EmailSenders {
    pub chat: ChatRef,
    pub people: Vec<EmailPerson>,
    /// Their mail is low priority: mass mail, or the user said so.
    pub is_low_priority: bool,
}
