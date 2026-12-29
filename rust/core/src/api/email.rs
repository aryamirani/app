//! Email accounts: adding a mailbox, who a mail goes to, which senders are low priority,
//! and a mail as it was sent. Everything a mail has in common with other messages is reached the
//! same way as those (`ChatTimeline`, the inbox, the search).

use std::sync::Arc;

pub(super) use estuary_base::api::email::*;

use super::{
    EstuaryCore, Shared,
    types::{Account, ChatRef, ChatSummary, FormattedText, MediaUpload},
};
use crate::{
    error::CoreError,
    networks::{
        Network,
        email::{EmailContext, EmailNetwork, MicrosoftSignIn, SignIn},
    },
    runtime,
};

fn email(network: &Arc<dyn Network>) -> Result<&EmailNetwork, CoreError> {
    network
        .as_any()
        .downcast_ref::<EmailNetwork>()
        .ok_or_else(|| CoreError::unsupported("only email accounts have this"))
}

/// Signing in with Microsoft in the browser, from [`EstuaryCore::microsoft_begin_login`].
#[derive(uniffi::Object)]
pub struct MicrosoftLogin {
    shared: Arc<Shared>,
    sign_in: Arc<MicrosoftSignIn>,
}

#[uniffi::export]
impl MicrosoftLogin {
    /// The page to open in the browser, which returns to the app's address after.
    pub fn url(&self) -> String {
        self.sign_in.url().to_owned()
    }

    /// Adds the mailbox. `callback_url`: the address the browser returned to. `sender_name`: the
    /// name on the mails the user sends; the one Microsoft knows if it's left out.
    pub async fn finish(
        &self,
        callback_url: String,
        sender_name: Option<String>,
    ) -> Result<Account, CoreError> {
        let (shared, sign_in) = (self.shared.clone(), self.sign_in.clone());
        runtime::run(async move {
            shared
                .email
                .finish_microsoft(&shared.accounts, &sign_in, &callback_url, sender_name)
                .await
        })
        .await
    }

    /// Signs a mailbox that's here in again: Microsoft asks for that now and then.
    pub async fn finish_again(
        &self,
        callback_url: String,
        account_id: String,
    ) -> Result<(), CoreError> {
        let (shared, sign_in) = (self.shared.clone(), self.sign_in.clone());
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            email(&network)?.sign_in_again(&sign_in, &callback_url).await
        })
        .await
    }
}

#[uniffi::export]
impl EstuaryCore {
    /// How to reach the mailbox `address`: from what's known of big providers, from what the
    /// provider says itself, or by trying the usual names. `None`: the user has to say.
    pub async fn find_email_settings(
        &self,
        address: String,
    ) -> Result<Option<EmailSettings>, CoreError> {
        runtime::run(async move { EmailContext::find_settings(&address).await }).await
    }

    /// The settings for `address` if its mailbox is at `provider`: for when the user knows more than
    /// [`Self::find_email_settings`] found out. `None` for [`EmailProvider::Other`].
    pub fn email_settings_at(
        &self,
        provider: EmailProvider,
        address: String,
    ) -> Result<Option<EmailSettings>, CoreError> {
        EmailContext::settings_at(provider, &address)
    }

    /// Begins signing in to a mailbox at Microsoft (`EmailProvider::Microsoft`), which happens in
    /// the browser. `address`: who will sign in, if that's known. `redirect_uri`: where the browser
    /// goes after (the app's custom scheme on Android, a loopback address on the desktop).
    pub fn microsoft_begin_login(
        &self,
        address: Option<String>,
        redirect_uri: String,
    ) -> Result<Arc<MicrosoftLogin>, CoreError> {
        let sign_in = EmailContext::start_microsoft(address.as_deref(), &redirect_uri)?;
        Ok(Arc::new(MicrosoftLogin {
            shared: self.shared.clone(),
            sign_in: Arc::new(sign_in),
        }))
    }

    /// Adds a mailbox, once the servers for reading and for sending both accept the password.
    /// `sender_name`: the name on the mails the user sends.
    pub async fn sign_in_email(
        &self,
        address: String,
        password: String,
        sender_name: Option<String>,
        settings: EmailSettings,
    ) -> Result<Account, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let sign_in = SignIn {
                address,
                password,
                sender_name,
                settings,
            };
            shared.email.sign_in(&shared.accounts, sign_in).await
        })
        .await
    }

    pub async fn email_account_settings(
        &self,
        account_id: String,
    ) -> Result<EmailAccountSettings, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            Ok(email(&network)?.settings())
        })
        .await
    }

    /// Changes a mailbox's password, how its servers are reached, or both. Nothing changes unless
    /// the servers accept it.
    pub async fn change_email_sign_in(
        &self,
        account_id: String,
        password: Option<String>,
        settings: Option<EmailSettings>,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            email(&network)?.change_sign_in(password, settings).await
        })
        .await
    }

    /// Keeps the mail of the last `days` on this device (`None`: all of it). The mailbox itself
    /// isn't changed.
    pub async fn set_email_days(
        &self,
        account_id: String,
        days: Option<u32>,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            email(&network)?.set_days(days).await
        })
        .await
    }

    /// Who the next mail in `chat` goes to. `reply_to`: the mail it answers, if the user chose
    /// one.
    pub async fn email_recipients(
        &self,
        chat: ChatRef,
        reply_to: Option<String>,
    ) -> Result<EmailRecipients, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?
                .recipients(&chat.id, reply_to.as_deref())
                .await
        })
        .await
    }

    /// Chooses who the next mail in `chat` goes to; `None`: everyone on the latest one again.
    pub async fn set_email_recipients(
        &self,
        chat: ChatRef,
        recipients: Option<EmailRecipients>,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?.set_recipients(&chat.id, recipients).await
        })
        .await
    }

    /// Opens a chat for a new mail. Nothing is sent until the user writes in it.
    pub async fn start_email(
        &self,
        account_id: String,
        recipients: EmailRecipients,
        subject: String,
    ) -> Result<ChatSummary, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            email(&network)?.start_mail(recipients, &subject).await
        })
        .await
    }

    /// The mail that sending `text` in `chat` would make, for the user to check: a mail can't be
    /// taken back. `reply_to`: the mail it answers, if the user chose one.
    pub async fn preview_email(
        &self,
        chat: ChatRef,
        text: FormattedText,
        reply_to: Option<String>,
    ) -> Result<EmailPreview, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?
                .preview(&chat.id, text, reply_to.as_deref())
                .await
        })
        .await
    }

    /// Sends a mail with `uploads` attached, the way its preview showed it: `recipients` and
    /// `reply_to` are the preview's. The only way a mail is sent.
    pub async fn send_email(
        &self,
        chat: ChatRef,
        text: FormattedText,
        uploads: Vec<MediaUpload>,
        recipients: EmailRecipients,
        reply_to: Option<String>,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?
                .send(&chat.id, text, uploads, recipients, reply_to)
                .await
        })
        .await
    }

    /// Who a reaction to the mail `event_id` goes to: it's a mail of its own, to everyone on it.
    pub async fn email_reaction_recipients(
        &self,
        chat: ChatRef,
        event_id: String,
    ) -> Result<EmailRecipients, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?.reaction_recipients(&event_id).await
        })
        .await
    }

    /// Reacts to the mail `event_id` with `emoji`. It can't be taken back.
    pub async fn react_to_email(
        &self,
        chat: ChatRef,
        event_id: String,
        emoji: String,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?.react(&event_id, &emoji).await
        })
        .await
    }

    /// Who wrote in `chat`, and whether their mail is low priority.
    pub async fn email_senders(&self, chat: ChatRef) -> Result<EmailSenders, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?.senders(&chat.id).await
        })
        .await
    }

    /// Makes all mail from these senders low priority, or not, now and later.
    pub async fn set_email_senders_low_priority(
        &self,
        account_id: String,
        addresses: Vec<String>,
        low: bool,
    ) -> Result<(), CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&account_id)?;
            email(&network)?.move_senders(addresses, low).await
        })
        .await
    }

    /// A mail as it was sent. `pictures`: with those on the internet, which can tell the sender
    /// that it was opened. `dark`: with its colours changed to fit these.
    pub async fn email_original(
        &self,
        chat: ChatRef,
        event_id: String,
        pictures: bool,
        dark: Option<EmailColors>,
    ) -> Result<EmailOriginal, CoreError> {
        let shared = self.shared.clone();
        runtime::run(async move {
            let network = shared.accounts.get(&chat.account_id)?;
            email(&network)?
                .original(&event_id, pictures, dark)
                .await
        })
        .await
    }
}
