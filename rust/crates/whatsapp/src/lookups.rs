//! Asking WhatsApp which contacts it knows, as seldom as possible: checking many numbers again and
//! again is what spammers do, and WhatsApp may restrict an account for it.

use std::collections::{HashMap, HashSet};

use whatsapp_rust::Jid;

use super::{WhatsAppNetwork, messages::META_LOOKED_UP};
use estuary_base::error::CoreError;

const HOUR_MS: i64 = 60 * 60 * 1000;
const MONTH_MS: i64 = 30 * 24 * HOUR_MS;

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
        now_ms - self.at_ms < if self.absent { MONTH_MS } else { HOUR_MS }
    }
}

impl WhatsAppNetwork {
    /// Has the library learn the LIDs of phone `numbers`, which it needs to address them. Only
    /// those it doesn't know and that weren't asked about lately are looked up. Returns the ones
    /// that aren't on WhatsApp.
    pub(super) async fn learn_lids(&self, numbers: &[Jid]) -> Result<HashSet<Jid>, CoreError> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut answers: HashMap<String, Answer> = self
            .store
            .meta(META_LOOKED_UP)
            .await?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        answers.retain(|_, answer| answer.holds(now));
        let mut ask = Vec::new();
        for jid in numbers.iter().filter(|jid| jid.is_pn()) {
            if !answers.contains_key(&jid.to_string()) && self.other_form(jid).await.is_none() {
                ask.push(jid.clone());
            }
        }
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
        Ok(numbers
            .iter()
            .filter(|jid| answers.get(&jid.to_string()).is_some_and(|answer| answer.absent))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_not_on_whatsapp_are_asked_about_monthly_and_unclear_ones_hourly() {
        let absent = Answer { at_ms: 0, absent: true };
        assert!(absent.holds(MONTH_MS - 1));
        assert!(!absent.holds(MONTH_MS));
        let unclear = Answer { at_ms: 0, absent: false };
        assert!(unclear.holds(HOUR_MS - 1));
        assert!(!unclear.holds(HOUR_MS));
    }
}
