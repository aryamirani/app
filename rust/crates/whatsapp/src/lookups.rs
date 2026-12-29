//! Asking WhatsApp which contacts it knows, as seldom as possible: checking many numbers again and
//! again is what spammers do, and WhatsApp may restrict an account for it.

use std::collections::{HashMap, HashSet};

use whatsapp_rust::Jid;

use super::{
    WhatsAppNetwork,
    messages::{META_LOOKED_UP, is_lid_wire},
};
use estuary_base::error::CoreError;

const HOUR_MS: i64 = 60 * 60 * 1000;
/// About as often as WhatsApp's own app checks the address book: who joins isn't missed for long.
const DAY_MS: i64 = 24 * HOUR_MS;

/// A number WhatsApp was asked about, that still has no LID known.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Answer {
    at_ms: i64,
    /// It isn't on WhatsApp. (Otherwise WhatsApp didn't say, or left out the LID.)
    absent: bool,
}

impl Answer {
    /// Whether it's too early to ask again.
    fn holds(self, now_ms: i64) -> bool {
        now_ms - self.at_ms < if self.absent { DAY_MS } else { HOUR_MS }
    }
}

/// The LID among a person's `forms`; none if there are several, as two people may be stored as one.
fn only_lid(forms: &[String]) -> Option<Jid> {
    let mut lids = forms.iter().filter(|form| is_lid_wire(form));
    let lid = lids.next()?;
    if lids.next().is_some() {
        return None;
    }
    lid.parse().ok()
}

impl WhatsAppNetwork {
    /// The LID of `jid`, if it's known: to the library, or from the contacts the phone synced,
    /// whose LIDs the library doesn't keep.
    pub(super) async fn known_lid(&self, jid: &Jid) -> Result<Option<Jid>, CoreError> {
        if jid.is_lid() {
            return Ok(Some(jid.to_non_ad()));
        }
        if let Some(lid) = self.other_form(jid).await {
            return Ok(Some(lid));
        }
        let forms = self.store.forms_of(&jid.to_non_ad().to_string()).await?;
        let Some(lid) = only_lid(&forms) else {
            return Ok(None);
        };
        // Not one the library knows as another number's.
        let number = self.other_form(&lid).await;
        Ok(number.is_none_or(|number| number.user == jid.user).then_some(lid))
    }

    /// Has the library learn the LIDs of phone `numbers`, which it needs to address them. Only
    /// those not known ([`Self::known_lid`]) and not asked about lately are looked up. Returns the
    /// ones that aren't on WhatsApp.
    pub(super) async fn learn_lids(&self, numbers: &[Jid]) -> Result<HashSet<Jid>, CoreError> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut answers: HashMap<String, Answer> = self
            .store
            .meta(META_LOOKED_UP)
            .await?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        answers.retain(|_, answer| answer.holds(now));
        // An earlier answer says nothing about someone whose LID is known by now.
        let mut unknown = Vec::new();
        for jid in numbers.iter().filter(|jid| jid.is_pn()) {
            if self.known_lid(jid).await?.is_none() {
                unknown.push(jid.clone());
            }
        }
        let ask: Vec<Jid> = unknown
            .iter()
            .filter(|jid| !answers.contains_key(&jid.to_string()))
            .cloned()
            .collect();
        let mut failed = None;
        for chunk in ask.chunks(100) {
            match self.client()?.contacts().is_on_whatsapp(chunk).await {
                Ok(found) => {
                    let absent: HashSet<Jid> = found
                        .into_iter()
                        .filter(|user| !user.is_registered && user.contact_error.is_none())
                        .map(|user| user.jid)
                        .collect();
                    for jid in chunk {
                        let absent = absent.contains(jid);
                        if absent || self.other_form(jid).await.is_none() {
                            answers.insert(jid.to_string(), Answer { at_ms: now, absent });
                        }
                    }
                }
                // Not the next ones either: WhatsApp may be refusing.
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if !ask.is_empty() {
            let json = serde_json::to_string(&answers).map_err(|e| CoreError::storage(e.to_string()))?;
            self.store.set_meta(META_LOOKED_UP, json).await?;
        }
        if let Some(e) = failed {
            return Err(CoreError::network(format!("cannot look up your contacts: {e}")));
        }
        Ok(unknown
            .into_iter()
            .filter(|jid| answers.get(&jid.to_string()).is_some_and(|answer| answer.absent))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contacts_lid_is_taken_from_their_forms_unless_there_are_several() {
        let forms = |forms: &[&str]| forms.iter().map(ToString::to_string).collect::<Vec<_>>();
        let number = "15551234567@s.whatsapp.net";
        assert_eq!(
            only_lid(&forms(&["100000012345678@lid", number])),
            Some(Jid::lid("100000012345678"))
        );
        assert_eq!(only_lid(&forms(&[number])), None);
        assert_eq!(only_lid(&forms(&["1@lid", "2@lid", number])), None);
    }

    #[test]
    fn numbers_not_on_whatsapp_are_asked_about_daily_and_unclear_ones_hourly() {
        let absent = Answer { at_ms: 0, absent: true };
        assert!(absent.holds(DAY_MS - 1));
        assert!(!absent.holds(DAY_MS));
        let unclear = Answer { at_ms: 0, absent: false };
        assert!(unclear.holds(HOUR_MS - 1));
        assert!(!unclear.holds(HOUR_MS));
    }
}
