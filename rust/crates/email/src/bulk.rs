//! Telling mass mail (newsletters, offers) from the rest. It's low priority: below the other
//! chats and without notifications. What programs send to one person (receipts, alerts, sign-in
//! codes) isn't mass mail: that's often what the user is waiting for.

/// What a mail's header says about how it was sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Signs {
    /// It can be unsubscribed from (`List-Unsubscribe`).
    pub(crate) unsubscribe: bool,
    /// With one click (`List-Unsubscribe-Post`): Gmail and Yahoo ask this of whoever sends
    /// marketing to many, and not of receipts and the like.
    pub(crate) one_click: bool,
    /// It came through a list that people write to (`List-Post` with an address).
    pub(crate) discussion: bool,
    /// It came through a list, whether people write to it or not (`List-Id`).
    pub(crate) list: bool,
    /// The provider thinks the user cares about it (see [`GMAIL_WANTED`]).
    pub(crate) wanted: bool,
}

/// Finds the mails that Gmail marks as important or puts under Primary.
pub(crate) const GMAIL_WANTED: &str = "X-GM-RAW \"is:important OR category:primary\"";

/// Senders of mass mail, when it can be unsubscribed from.
const CAMPAIGNS: &[&str] = &[
    "newsletter",
    "newsletters",
    "news",
    "marketing",
    "promotions",
    "promotion",
    "promo",
    "offers",
    "deals",
    "digest",
    "campaigns",
];

/// Senders that no person reads mail for.
const ROBOTS: &[&str] = &[
    "noreply",
    "donotreply",
    "notreply",
    "neverreply",
    "notification",
    "notifications",
    "notify",
    "mailer-daemon",
    "postmaster",
    "bounce",
    "bounces",
    "alert",
    "alerts",
    "updates",
    "mailer",
    "receipts",
    "receipt",
    "statements",
    "estatement",
    "automated",
    "auto-confirm",
];

/// Whether a mail from `address` went to many at once.
pub(crate) fn is_bulk(signs: &Signs, address: &str) -> bool {
    signs.unsubscribe
        && !signs.discussion
        && !signs.wanted
        && (signs.one_click || is_named(&name_of(address), CAMPAIGNS))
}

/// Whether nobody reads what's sent to `address`.
pub(crate) fn is_robot(address: &str) -> bool {
    // "no-reply", "do.not.reply", "noreply+a1b2", "notifications-abc"
    let name = name_of(address);
    let joined: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    ["noreply", "donotreply", "notreply"]
        .iter()
        .any(|robot| joined.contains(robot))
        || is_named(&name, ROBOTS)
        || is_named(&name, CAMPAIGNS)
}

/// What's before the @ (and before a +).
fn name_of(address: &str) -> String {
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    local.split('+').next().unwrap_or(local).to_lowercase()
}

/// `name` is one of `names`, or a long one of them with something after it.
fn is_named(name: &str, names: &[&str]) -> bool {
    names.contains(&name)
        || name
            .split(['-', '.', '_'])
            .next()
            .is_some_and(|start| start.len() >= 6 && names.contains(&start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newsletter() -> Signs {
        Signs {
            unsubscribe: true,
            one_click: true,
            ..Signs::default()
        }
    }

    #[test]
    fn mass_mail_is_told_by_its_unsubscribe_link() {
        assert!(is_bulk(&newsletter(), "hello@shop.example"));
        // Without the one-click kind, only from a sender with such a name.
        let link = Signs {
            unsubscribe: true,
            ..Signs::default()
        };
        assert!(is_bulk(&link, "newsletter@shop.example"));
        assert!(is_bulk(&link, "Offers+me@shop.example"));
        assert!(!is_bulk(&link, "exams@college.example"));
        assert!(!is_bulk(&Signs::default(), "news@shop.example"));
    }

    #[test]
    fn what_the_user_waits_for_isnt_mass_mail() {
        // A person, a sign-in code, a receipt, a bank's alert.
        for address in [
            "asha@example.org",
            "no-reply@accounts.example",
            "receipts@shop.example",
            "alerts@bank.example",
        ] {
            assert!(!is_bulk(&Signs::default(), address), "{address}");
        }
        // A list people write to, and what Gmail says matters.
        let list = Signs {
            discussion: true,
            ..newsletter()
        };
        assert!(!is_bulk(&list, "notifications@example.org"));
        let wanted = Signs {
            wanted: true,
            ..newsletter()
        };
        assert!(!is_bulk(&wanted, "hello@example.org"));
    }

    #[test]
    fn knows_robots_by_name() {
        for robot in [
            "no-reply@accounts.example.org",
            "do_not_reply@example.org",
            "noreply+a1b2@example.org",
            "notifications@example.org",
            "Notifications-abc@example.org",
            "MAILER-DAEMON@example.org",
            "orders-noreply@example.org",
            "newsletter@example.org",
        ] {
            assert!(is_robot(robot), "{robot}");
        }
        for person in [
            "newsome@example.org",
            "alertina.k@example.org",
            "promod@example.org",
            "news.reader@example.org",
        ] {
            assert!(!is_robot(person), "{person}");
        }
    }
}
