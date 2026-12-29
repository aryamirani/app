//! WhatsApp privacy settings and blocked contacts, read receipts and typing, chats marked
//! unread, starred messages, deleting for oneself, and a chat's gallery.

use std::collections::{HashMap, HashSet};

use whatsapp_rust::{
    Jid, NodeBuilder, Server,
    wacore::iq::privacy::{
        DisallowedListAction, DisallowedListUpdate, DisallowedListUserEntry, PrivacyCategory,
        PrivacyValue,
    },
    wacore_binary::{JidExt, NodeRef},
};

use super::{WhatsAppNetwork, convert};
use estuary_base::{
    api::types::{
        AccountPrefs, BlockedPerson, GalleryItem, GalleryKind, GalleryPage, PrivacyChoice,
        PrivacyContact, PrivacyKey, PrivacySetting,
    },
    error::CoreError,
};

const META_TYPING: &str = "send_typing";
const META_RECEIPTS: &str = "send_read_receipts";

fn failed<E: std::fmt::Display>(action: &'static str) -> impl Fn(E) -> CoreError {
    move |e| CoreError::network(format!("{action}: {e}"))
}

fn category(key: PrivacyKey) -> PrivacyCategory {
    match key {
        PrivacyKey::LastSeen => PrivacyCategory::Last,
        PrivacyKey::Online => PrivacyCategory::Online,
        PrivacyKey::ProfilePhoto => PrivacyCategory::Profile,
        PrivacyKey::About => PrivacyCategory::Status,
        PrivacyKey::Groups => PrivacyCategory::GroupAdd,
        PrivacyKey::ReadReceipts => PrivacyCategory::ReadReceipts,
        PrivacyKey::Calls => PrivacyCategory::CallAdd,
    }
}

/// The choices WhatsApp offers for each setting.
fn options(key: PrivacyKey) -> Vec<PrivacyChoice> {
    use PrivacyChoice::*;
    match key {
        PrivacyKey::LastSeen | PrivacyKey::ProfilePhoto | PrivacyKey::About => {
            vec![Everyone, Contacts, ContactsExcept, Nobody]
        }
        PrivacyKey::Online => vec![Everyone, MatchLastSeen],
        PrivacyKey::Groups => vec![Everyone, Contacts, ContactsExcept],
        PrivacyKey::ReadReceipts => vec![On, Off],
        PrivacyKey::Calls => vec![Everyone, Known],
    }
}

fn choice(key: PrivacyKey, value: &PrivacyValue) -> PrivacyChoice {
    let read_receipts = key == PrivacyKey::ReadReceipts;
    match value {
        PrivacyValue::All if read_receipts => PrivacyChoice::On,
        PrivacyValue::None if read_receipts => PrivacyChoice::Off,
        PrivacyValue::All => PrivacyChoice::Everyone,
        PrivacyValue::Contacts => PrivacyChoice::Contacts,
        PrivacyValue::ContactBlacklist => PrivacyChoice::ContactsExcept,
        PrivacyValue::None => PrivacyChoice::Nobody,
        PrivacyValue::MatchLastSeen => PrivacyChoice::MatchLastSeen,
        PrivacyValue::Known => PrivacyChoice::Known,
        _ => PrivacyChoice::Unknown,
    }
}

fn wire_value(value: PrivacyChoice) -> Result<PrivacyValue, CoreError> {
    Ok(match value {
        PrivacyChoice::Everyone | PrivacyChoice::On => PrivacyValue::All,
        PrivacyChoice::Contacts => PrivacyValue::Contacts,
        PrivacyChoice::ContactsExcept => PrivacyValue::ContactBlacklist,
        PrivacyChoice::Nobody | PrivacyChoice::Off => PrivacyValue::None,
        PrivacyChoice::MatchLastSeen => PrivacyValue::MatchLastSeen,
        PrivacyChoice::Known => PrivacyValue::Known,
        PrivacyChoice::Unknown => return Err(CoreError::invalid_argument("not a choice")),
    })
}

/// Someone left out: their LID (or phone number), and phone number if WhatsApp gave both.
type Exception = (Jid, Option<Jid>);

/// The version and people of a "My contacts except…" list. WhatsApp sends no list, and wants the
/// version `none`, while nobody was ever left out.
fn parse_exceptions(response: &NodeRef<'_>) -> Option<(String, Vec<Exception>)> {
    let privacy = response.get_optional_child("privacy")?;
    let Some(list) = privacy.get_optional_child("list") else {
        return Some(("none".to_owned(), Vec::new()));
    };
    let version = list.attrs().optional_string("dhash").map(|v| v.to_string());
    let people = list
        .get_children_by_tag("user")
        .filter_map(|user| {
            let mut attrs = user.attrs();
            Some((attrs.optional_jid("jid")?, attrs.optional_jid("pn_jid")))
        })
        .collect();
    Some((version.unwrap_or_else(|| "none".to_owned()), people))
}

const KEYS: [PrivacyKey; 7] = [
    PrivacyKey::LastSeen,
    PrivacyKey::Online,
    PrivacyKey::ProfilePhoto,
    PrivacyKey::About,
    PrivacyKey::Groups,
    PrivacyKey::ReadReceipts,
    PrivacyKey::Calls,
];

impl WhatsAppNetwork {
    pub(crate) async fn privacy_impl(&self) -> Result<Vec<PrivacySetting>, CoreError> {
        let settings = self
            .client()?
            .fetch_privacy_settings()
            .await
            .map_err(failed("cannot read your privacy settings"))?;
        let settings: Vec<_> = KEYS
            .into_iter()
            .filter_map(|key| {
                let setting = settings.get(&category(key))?;
                Some(PrivacySetting {
                    key,
                    value: choice(key, &setting.value),
                    options: options(key),
                })
            })
            .collect();
        // It may have been changed on the phone since.
        if let Some(receipts) = settings.iter().find(|s| s.key == PrivacyKey::ReadReceipts) {
            self.keep_receipts(receipts.value).await?;
        }
        Ok(settings)
    }

    /// Keeps whether read receipts are sent, as WhatsApp's servers have it.
    async fn keep_receipts(&self, value: PrivacyChoice) -> Result<(), CoreError> {
        let on = match value {
            PrivacyChoice::On => "1",
            PrivacyChoice::Off => "0",
            // A value newer than this app.
            _ => return Ok(()),
        };
        self.store.set_meta(META_RECEIPTS, on.to_owned()).await
    }

    pub(crate) async fn set_privacy_impl(
        &self,
        key: PrivacyKey,
        value: PrivacyChoice,
    ) -> Result<(), CoreError> {
        if !options(key).contains(&value) {
            return Err(CoreError::invalid_argument("not a choice for that setting"));
        }
        self.client()?
            .set_privacy_setting(category(key), wire_value(value)?)
            .await
            .map(drop)
            .map_err(failed("cannot change the setting"))?;
        if key == PrivacyKey::ReadReceipts {
            self.keep_receipts(value).await?;
        }
        Ok(())
    }

    /// The people `key` leaves out ("My contacts except…"), and the list's version.
    async fn privacy_exceptions(
        &self,
        key: PrivacyKey,
    ) -> Result<(String, HashMap<String, Exception>), CoreError> {
        if !options(key).contains(&PrivacyChoice::ContactsExcept) {
            return Err(CoreError::invalid_argument("not a choice for that setting"));
        }
        let list = NodeBuilder::new("list")
            .attr("name", category(key).as_str())
            .attr("value", PrivacyValue::ContactBlacklist.as_str())
            .build();
        let query = NodeBuilder::new("iq")
            .attr("xmlns", "privacy")
            .attr("type", "get")
            .attr("to", Jid::new("", Server::Pn))
            .children([NodeBuilder::new("privacy")
                .attr("addressing_mode", "lid")
                .children([list])
                .build()])
            .build();
        let response = self
            .client()?
            .send_iq_node(query, None)
            .await
            .map_err(failed("cannot read who is left out"))?;
        let (version, people) = parse_exceptions(response.get())
            .ok_or_else(|| CoreError::network("WhatsApp didn't say who is left out"))?;
        let mut exceptions = HashMap::new();
        for (jid, phone) in people {
            let id = self.identity(&jid, phone.as_ref()).await?;
            exceptions.insert(id, (jid, phone));
        }
        Ok((version, exceptions))
    }

    /// The user's contacts, and which of them `key` leaves out.
    pub(crate) async fn privacy_contacts_impl(
        &self,
        key: PrivacyKey,
    ) -> Result<Vec<PrivacyContact>, CoreError> {
        let (_, exceptions) = self.privacy_exceptions(key).await?;
        let own = self.own_id().await?;
        let mut ids: Vec<String> = self
            .store
            .address_book()
            .await?
            .into_iter()
            .map(|(id, ..)| id)
            .filter(|id| *id != own)
            .collect();
        // Left out, but not (or no longer) in the address book.
        ids.extend(exceptions.keys().cloned());
        ids.sort();
        ids.dedup();
        let mut contacts = Vec::with_capacity(ids.len());
        for id in ids {
            contacts.push(PrivacyContact {
                name: self.store.contact_name(&id).await?,
                excluded: exceptions.contains_key(&id),
                user_id: id,
            });
        }
        contacts.sort_by_key(|contact| contact.name.as_ref().unwrap_or(&contact.user_id).to_lowercase());
        Ok(contacts)
    }

    /// Sets `key` to "My contacts except" `user_ids` (from [`Self::privacy_contacts_impl`]).
    pub(crate) async fn set_privacy_exceptions_impl(
        &self,
        key: PrivacyKey,
        user_ids: Vec<String>,
    ) -> Result<(), CoreError> {
        let client = self.client()?;
        let (dhash, mut exceptions) = self.privacy_exceptions(key).await?;
        let mut added: Vec<String> = Vec::new();
        for id in user_ids {
            if exceptions.remove(&id).is_none() {
                added.push(id);
            }
        }
        let mut users: Vec<DisallowedListUserEntry> = exceptions
            .into_values()
            .map(|(jid, pn_jid)| DisallowedListUserEntry {
                action: DisallowedListAction::Remove,
                jid,
                pn_jid,
            })
            .collect();
        // WhatsApp lists people by LID: looking up the others teaches the library theirs.
        let mut people = Vec::with_capacity(added.len());
        let mut unknown = Vec::new();
        for id in added {
            let jid: Jid = id
                .parse()
                .map_err(|e| CoreError::invalid_argument(format!("not a WhatsApp id: {e}")))?;
            if jid.is_pn() && self.other_form(&jid).await.is_none() {
                unknown.push(jid.clone());
            }
            people.push(jid);
        }
        // Contacts who aren't on WhatsApp see nothing anyway: they don't stop the others.
        let mut absent = HashSet::new();
        for chunk in unknown.chunks(100) {
            let found = client
                .contacts()
                .is_on_whatsapp(chunk)
                .await
                .map_err(failed("cannot look up your contacts"))?;
            absent.extend(
                found
                    .into_iter()
                    .filter(|user| !user.is_registered && user.contact_error.is_none())
                    .map(|user| user.jid),
            );
        }
        // Nobody else to leave out: say so.
        if users.is_empty() && people.iter().all(|jid| absent.contains(jid)) {
            absent.clear();
        }
        for jid in people {
            if absent.contains(&jid) {
                continue;
            }
            let other = self.other_form(&jid).await;
            let (lid, pn_jid) = if jid.is_lid() {
                (Some(jid.clone()), other)
            } else {
                (other, Some(jid.clone()))
            };
            let lid = lid.ok_or_else(|| {
                CoreError::not_found(format!("{} isn't on WhatsApp", convert::phone_label(&jid)))
            })?;
            users.push(DisallowedListUserEntry {
                action: DisallowedListAction::Add,
                jid: lid,
                pn_jid,
            });
        }
        let update = DisallowedListUpdate { dhash, users };
        let set = client
            .set_privacy_disallowed_list(category(key), update)
            .await
            .map_err(failed("cannot change the setting"))?;
        // A refusal can come as a normal answer, without the list's new version.
        if set.dhash.is_none() {
            return Err(CoreError::network("WhatsApp didn't accept the change, try again"));
        }
        Ok(())
    }

    pub(crate) async fn blocked_impl(&self) -> Result<Vec<BlockedPerson>, CoreError> {
        let list = self
            .client()?
            .blocking()
            .get_blocklist()
            .await
            .map_err(failed("cannot read your blocked contacts"))?;
        let mut people = Vec::new();
        for entry in list {
            let id = entry.jid.to_string();
            let name = self.store.contact_name(&id).await.ok().flatten();
            people.push(BlockedPerson { user_id: id, name });
        }
        Ok(people)
    }

    pub(crate) async fn prefs_impl(&self) -> Result<AccountPrefs, CoreError> {
        let on = |v: Option<String>| v.as_deref() != Some("0");
        Ok(AccountPrefs {
            send_read_receipts: on(self.store.meta(META_RECEIPTS).await?),
            send_typing: on(self.store.meta(META_TYPING).await?),
        })
    }

    /// Typing is up to this app; read receipts are a WhatsApp privacy setting.
    pub(crate) async fn set_prefs_impl(&self, prefs: AccountPrefs) -> Result<(), CoreError> {
        let current = self.prefs_impl().await?;
        if current.send_read_receipts != prefs.send_read_receipts {
            let value = if prefs.send_read_receipts {
                PrivacyChoice::On
            } else {
                PrivacyChoice::Off
            };
            self.set_privacy_impl(PrivacyKey::ReadReceipts, value)
                .await?;
        }
        let typing = if prefs.send_typing { "1" } else { "0" };
        self.store.set_meta(META_TYPING, typing.to_owned()).await
    }

    pub(crate) async fn sends_typing(&self) -> bool {
        self.store.meta(META_TYPING).await.ok().flatten().as_deref() != Some("0")
    }

    pub(crate) async fn set_marked_unread_impl(
        &self,
        chat: &str,
        unread: bool,
    ) -> Result<(), CoreError> {
        let jid: Jid = chat
            .parse()
            .map_err(|e| CoreError::invalid_argument(format!("bad chat id: {e}")))?;
        self.client()?
            .chat_actions()
            .mark_chat_as_read(&jid, !unread, None)
            .await
            .map_err(failed("cannot mark the chat"))?;
        self.store.set_marked_unread(chat, unread).await
    }

    /// The message's chat, sender (in groups) and whether it is the user's.
    pub(crate) async fn key_parts(&self, chat: &str, id: &str) -> Result<(Jid, Option<Jid>, bool), CoreError> {
        // (A group message from someone else names its sender; ours and direct chats' don't.)
        let quoted = self
            .store
            .quoted(chat, id)
            .await?
            .ok_or_else(|| CoreError::not_found("that message"))?;
        let to: Jid = chat
            .parse()
            .map_err(|e| CoreError::invalid_argument(format!("bad chat id: {e}")))?;
        let participant = (to.is_group() && !quoted.from_me)
            .then(|| quoted.wire_sender.parse::<Jid>().ok())
            .flatten();
        Ok((to, participant, quoted.from_me))
    }

    pub(crate) async fn star_impl(
        &self,
        chat: &str,
        id: &str,
        starred: bool,
    ) -> Result<(), CoreError> {
        let (to, participant, from_me) = self.key_parts(chat, id).await?;
        let target = message_ref(&to, id, participant.as_ref(), from_me)?;
        let client = self.client()?;
        let actions = client.chat_actions();
        let result = if starred {
            actions.star_message(&target).await
        } else {
            actions.unstar_message(&target).await
        };
        result.map_err(failed("cannot star it on the phone"))
    }

    /// Deletes it here and on the user's other devices (not for the others in the chat).
    pub(crate) async fn delete_for_me_impl(&self, chat: &str, id: &str) -> Result<bool, CoreError> {
        let (to, participant, from_me) = self.key_parts(chat, id).await?;
        let target = message_ref(&to, id, participant.as_ref(), from_me)?;
        self.client()?
            .chat_actions()
            .delete_message_for_me(&target, true, None)
            .await
            .map_err(failed("cannot delete it"))?;
        self.store.delete_message(chat, id).await?;
        Ok(true)
    }

    /// A member's profile: name, number, About and whether they're blocked.
    pub(crate) async fn user_info_impl(
        &self,
        chat: &str,
        user_id: &str,
    ) -> Result<estuary_base::api::types::UserInfo, CoreError> {
        let phone = self.store.phone_of(user_id).await?;
        let jid: Jid = match &phone {
            Some(digits) => format!("{digits}@s.whatsapp.net").parse(),
            None => user_id.parse(),
        }
        .map_err(|e| CoreError::invalid_argument(format!("not a WhatsApp id: {e}")))?;
        let client = self.client()?;
        let info = client
            .contacts()
            .get_user_info(std::slice::from_ref(&jid))
            .await
            .ok()
            .and_then(|mut infos| infos.drain().next().map(|(_, info)| info));
        let username = info
            .as_ref()
            .and_then(|info| info.username.as_ref())
            .map(ToString::to_string);
        let is_business = info.as_ref().is_some_and(|info| info.is_business);
        let about = info
            .and_then(|info| info.status)
            .filter(|s| !s.trim().is_empty());
        let is_blocked = client.blocking().is_blocked(&jid).await.unwrap_or(false);
        let business = if is_business {
            match client.get_business_profile(&jid).await {
                Ok(profile) => profile.map(business_info),
                Err(e) => {
                    tracing::warn!("cannot read a WhatsApp business profile: {e}");
                    None
                }
            }
        } else {
            None
        };
        // Their role in a group, if it was opened from one. The member list and the timeline
        // may name them by different forms (phone number, LID).
        let forms = self.store.forms_of(user_id).await.unwrap_or_default();
        let role = match self.chat_members_impl(chat).await {
            Ok(members) => members
                .into_iter()
                .find(|m| m.user_id == user_id || forms.contains(&m.user_id))
                .map(|m| m.role),
            Err(_) => None,
        };
        Ok(estuary_base::api::types::UserInfo {
            user_id: user_id.to_owned(),
            name: self.store.contact_name(user_id).await.ok().flatten(),
            avatar_url: None,
            about,
            phone: phone.map(|d| format!("+{d}")),
            username,
            role,
            level: None,
            is_blocked,
            business,
            is_contact: self.store.is_saved_contact(user_id).await.unwrap_or(false),
        })
    }

    /// The 60-digit security code of the user's chat with `user_id`, to compare with theirs
    /// (WhatsApp's "Verify security code"): grouped in fives, as the phone shows it. The phone
    /// number form when their number is known (what WhatsApp's apps show for contacts), else
    /// the LID form.
    pub async fn security_code_impl(&self, user_id: &str) -> Result<String, CoreError> {
        use whatsapp_rust::SecurityCodeVersion;
        let (jid, version) = match self.store.phone_of(user_id).await? {
            Some(digits) => (format!("{digits}@s.whatsapp.net"), SecurityCodeVersion::V3),
            None => (user_id.to_owned(), SecurityCodeVersion::V4),
        };
        let jid: Jid = jid
            .parse()
            .map_err(|e| CoreError::invalid_argument(format!("not a WhatsApp id: {e}")))?;
        let code = self
            .client()?
            .signal()
            .security_code(&jid, version)
            .await
            .map_err(failed("cannot work out the security code"))?;
        let digits: Vec<char> = code.chars().collect();
        Ok(digits
            .chunks(5)
            .map(|five| five.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join(" "))
    }

    /// Joins the group that message `id` of `chat` invites to (WhatsApp's invite card) and
    /// returns it.
    pub async fn accept_invite_impl(
        &self,
        chat: &str,
        id: &str,
    ) -> Result<estuary_base::api::types::ChatSummary, CoreError> {
        use super::messages::StoredBody;
        use whatsapp_rust::wacore::iq::groups::JoinGroupResult;
        let quoted = self
            .store
            .quoted(chat, id)
            .await?
            .ok_or_else(|| CoreError::not_found("that message"))?;
        let StoredBody::GroupInvite {
            group,
            name,
            code,
            expiration,
            ..
        } = quoted.body
        else {
            return Err(CoreError::invalid_argument("that message isn't a group invite"));
        };
        if quoted.from_me {
            return Err(CoreError::invalid_argument("that's an invite you sent"));
        }
        // Already in it: just the group.
        if let Some(row) = self.store.chat(&group).await?.filter(|row| !row.has_left) {
            return Ok(super::chat_summary(self.handle.id(), row));
        }
        let parse = |jid: &str| {
            jid.parse::<Jid>()
                .map_err(|e| CoreError::invalid_argument(format!("bad id in the invite: {e}")))
        };
        let (group_jid, admin) = (parse(&group)?, parse(&quoted.wire_sender)?);
        let joined = self
            .client()?
            .groups()
            .join_with_invite_v4(group_jid, &code, expiration, admin)
            .await
            .map_err(|e| CoreError::network(format!("cannot join the group: {e}")))?;
        let jid = match joined {
            JoinGroupResult::Joined(jid) => jid.to_non_ad().to_string(),
            JoinGroupResult::PendingApproval(_) => {
                return Err(CoreError::not_found(
                    "asked to join: an admin of the group has to approve you",
                ));
            }
        };
        self.joined_group(&jid, &name, None).await?;
        let row = self
            .store
            .chat(&jid)
            .await?
            .ok_or_else(|| CoreError::storage("the joined group disappeared"))?;
        Ok(super::chat_summary(self.handle.id(), row))
    }

    /// Saves `user_id` in the user's contacts as `name` (on the phone too), or renames them.
    pub async fn save_contact_impl(&self, user_id: &str, name: &str) -> Result<(), CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::invalid_argument("the name is empty"));
        }
        let digits = self.store.phone_of(user_id).await?.ok_or_else(|| {
            CoreError::not_found("their phone number isn't known yet, so they can't be saved")
        })?;
        let jid: Jid = format!("{digits}@s.whatsapp.net")
            .parse()
            .map_err(|e| CoreError::invalid_argument(format!("not a WhatsApp number: {e}")))?;
        let first = name.split_whitespace().next().map(ToOwned::to_owned);
        self.client()?
            .chat_actions()
            .save_contact(&jid, Some(name.to_owned()), first, true)
            .await
            .map_err(failed("cannot save the contact"))?;
        self.store
            .set_contact(user_id, Some(name.to_owned()), None)
            .await
    }

    /// The direct chat with a group member, by their phone number.
    pub(crate) async fn open_direct_impl(
        &self,
        user_id: &str,
    ) -> Result<estuary_base::api::types::ChatSummary, CoreError> {
        use estuary_base::networks::Network as _;
        let digits = self.store.phone_of(user_id).await?.ok_or_else(|| {
            CoreError::not_found("their phone number isn't known yet, so they can't be messaged")
        })?;
        self.start_chat(&format!("+{digits}")).await
    }

    pub(crate) async fn gallery_impl(
        &self,
        chat: &str,
        kind: GalleryKind,
        from: Option<String>,
        limit: u32,
    ) -> Result<GalleryPage, CoreError> {
        let before = from.and_then(|f| f.parse::<i64>().ok());
        let rows = self.store.gallery(chat, kind, before, limit).await?;
        let next = (rows.len() >= limit as usize)
            .then(|| rows.last().map(|r| r.timestamp_ms.to_string()))
            .flatten();
        let items = rows
            .into_iter()
            .map(|row| GalleryItem {
                sender_name: (!row.from_me).then(|| {
                    row.sender_name.clone().unwrap_or_else(|| {
                        super::person_label(row.sender_phone.as_deref(), &row.sender)
                    })
                }),
                is_own: row.from_me,
                timestamp_ms: u64::try_from(row.timestamp_ms).unwrap_or(0),
                body: convert::message_body(&row.body, Some((chat, &row.id))),
                event_id: row.id,
            })
            .collect();
        Ok(GalleryPage { items, next })
    }
}

/// whatsapp-rust's reference to a stored message: its chat, id, and sender (group messages of
/// others).
/// What Estuary shows of a business profile; empty fields left out.
fn business_info(profile: whatsapp_rust::wacore::iq::business::BusinessProfile) -> estuary_base::api::types::BusinessInfo {
    let text = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
    estuary_base::api::types::BusinessInfo {
        category: profile.categories.first().and_then(|c| text(&c.name)),
        description: text(&profile.description),
        email: profile.email.as_deref().and_then(text),
        website: profile.website.first().and_then(|w| text(w)),
        address: profile.address.as_deref().and_then(text),
    }
}

pub(crate) fn message_ref<'a>(
    chat: &'a Jid,
    id: &str,
    sender: Option<&'a Jid>,
    from_me: bool,
) -> Result<whatsapp_rust::MessageRef<'a>, CoreError> {
    whatsapp_rust::MessageRef::new(chat, super::message_id(id)?, sender, from_me)
        .map_err(|e| CoreError::invalid_argument(format!("cannot address that message: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_who_is_left_out() {
        let answer = |privacy: NodeBuilder| NodeBuilder::new("iq").children([privacy.build()]).build();
        let user = NodeBuilder::new("user")
            .attr("jid", "100000000000001@lid")
            .attr("pn_jid", "15550000001@s.whatsapp.net");
        let list = NodeBuilder::new("list").attr("dhash", "7").children([user.build()]);
        let listed = answer(NodeBuilder::new("privacy").children([list.build()]));
        let (version, people) = parse_exceptions(&listed.as_node_ref()).unwrap();
        assert_eq!(version, "7");
        assert_eq!(people, [(Jid::lid("100000000000001"), Some(Jid::pn("15550000001")))]);

        // Nobody was ever left out.
        let never = answer(NodeBuilder::new("privacy"));
        assert_eq!(parse_exceptions(&never.as_node_ref()), Some(("none".to_owned(), Vec::new())));
        // Not an answer: never taken for an empty list.
        assert_eq!(parse_exceptions(&NodeBuilder::new("iq").build().as_node_ref()), None);
    }
}
