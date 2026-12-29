//! Who a reply goes to: everyone on the mail it answers, and never the user themselves.

use std::collections::HashSet;

use estuary_base::api::email::{EmailPerson, EmailRecipients};

/// The user's addresses, compared as their provider does: Gmail ignores dots, and what follows a
/// "+" is the user's own label.
#[derive(Debug, Clone, Default)]
pub(crate) struct Own(HashSet<String>);

impl Own {
    pub(crate) fn new<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Self {
        Self(addresses.into_iter().map(canonical).collect())
    }

    pub(crate) fn has(&self, address: &str) -> bool {
        self.0.contains(&canonical(address))
    }
}

fn canonical(address: &str) -> String {
    let address = address.trim().to_lowercase();
    let Some((local, domain)) = address.rsplit_once('@') else {
        return address;
    };
    let local = local.split_once('+').map_or(local, |(name, _)| name);
    if matches!(domain, "gmail.com" | "googlemail.com") {
        format!("{}@gmail.com", local.replace('.', ""))
    } else {
        format!("{local}@{domain}")
    }
}

/// Everyone a mail goes to, seen by the others or not.
pub(crate) fn everyone(recipients: &EmailRecipients) -> impl Iterator<Item = &EmailPerson> {
    recipients
        .to
        .iter()
        .chain(&recipients.cc)
        .chain(&recipients.bcc)
}

/// The mail a reply answers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Answered<'a> {
    pub(crate) from_me: bool,
    pub(crate) from: &'a EmailPerson,
    pub(crate) reply_to: &'a [EmailPerson],
    pub(crate) to: &'a [EmailPerson],
    pub(crate) cc: &'a [EmailPerson],
    /// Only known of the user's own mails.
    pub(crate) bcc: &'a [EmailPerson],
}

/// Who gets the answer to `mail`.
pub(crate) fn reply_all(mail: Answered<'_>, own: &Own) -> EmailRecipients {
    let mut seen = HashSet::new();
    let mut others = |people: &[EmailPerson]| -> Vec<EmailPerson> {
        people
            .iter()
            .filter(|person| !own.has(&person.address) && seen.insert(canonical(&person.address)))
            .cloned()
            .collect()
    };
    let (mut to, cc) = if mail.from_me {
        // The user goes on with a mail of their own: to the same people.
        (others(mail.to), others(mail.cc))
    } else {
        let author = std::slice::from_ref(mail.from);
        let author = if mail.reply_to.is_empty() {
            author
        } else {
            mail.reply_to
        };
        let mut to = others(author);
        to.extend(others(mail.to));
        (to, others(mail.cc))
    };
    // Those who got it unseen were told once. They only get more when nobody else did.
    let bcc = if mail.from_me && to.is_empty() && cc.is_empty() {
        others(mail.bcc)
    } else {
        Vec::new()
    };
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        // A note to oneself.
        to.push(mail.from.clone());
    }
    EmailRecipients {
        to,
        cc,
        bcc,
        is_custom: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(address: &str) -> EmailPerson {
        EmailPerson {
            address: address.to_owned(),
            name: None,
        }
    }

    fn people(addresses: &[&str]) -> Vec<EmailPerson> {
        addresses.iter().map(|a| person(a)).collect()
    }

    fn reply(
        from: &str,
        from_me: bool,
        reply_to: &[&str],
        to: &[&str],
        cc: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let own = Own::new(["me@example.org", "My.Name@gmail.com"]);
        let (from, reply_to, to, cc) = (person(from), people(reply_to), people(to), people(cc));
        let answer = reply_all(
            Answered {
                from_me,
                from: &from,
                reply_to: &reply_to,
                to: &to,
                cc: &cc,
                bcc: &[],
            },
            &own,
        );
        let addresses = |people: Vec<EmailPerson>| people.into_iter().map(|p| p.address).collect();
        (addresses(answer.to), addresses(answer.cc))
    }

    #[test]
    fn goes_to_everyone_but_the_user() {
        assert_eq!(
            reply(
                "asha@x.org",
                false,
                &[],
                &["me@example.org", "ravi@x.org"],
                &["zoe@x.org", "ME@example.org"]
            ),
            (
                vec!["asha@x.org".to_owned(), "ravi@x.org".to_owned()],
                vec!["zoe@x.org".to_owned()]
            )
        );
        // The user's other spellings are the user too.
        assert_eq!(
            reply(
                "asha@x.org",
                false,
                &[],
                &["myname+work@googlemail.com"],
                &["m.y.name@gmail.com"]
            ),
            (vec!["asha@x.org".to_owned()], vec![])
        );
    }

    #[test]
    fn respects_where_answers_should_go() {
        assert_eq!(
            reply(
                "asha@x.org",
                false,
                &["team@x.org"],
                &["me@example.org"],
                &["asha@x.org"]
            ),
            (vec!["team@x.org".to_owned()], vec!["asha@x.org".to_owned()])
        );
    }

    #[test]
    fn going_on_writes_to_the_same_people() {
        assert_eq!(
            reply(
                "me@example.org",
                true,
                &["else@x.org"],
                &["asha@x.org"],
                &["ravi@x.org"]
            ),
            (vec!["asha@x.org".to_owned()], vec!["ravi@x.org".to_owned()])
        );
    }

    #[test]
    fn hidden_people_only_get_more_when_nobody_else_did() {
        let own = Own::new(["me@example.org"]);
        let (me, ravi, zoe) = (
            person("me@example.org"),
            people(&["ravi@x.org"]),
            people(&["zoe@x.org", "me@example.org"]),
        );
        let mut mail = Answered {
            from_me: true,
            from: &me,
            reply_to: &[],
            to: &ravi,
            cc: &[],
            bcc: &zoe,
        };
        let answer = reply_all(mail, &own);
        assert_eq!((answer.to, answer.bcc), (ravi.clone(), Vec::new()));
        mail.to = &[];
        let answer = reply_all(mail, &own);
        assert_eq!(
            (answer.to, answer.bcc),
            (Vec::new(), people(&["zoe@x.org"]))
        );
        // Whoever wrote to people unseen, and the user got it: they aren't the user's to write to.
        mail.from_me = false;
        mail.from = &ravi[0];
        let answer = reply_all(mail, &own);
        assert_eq!((answer.to, answer.bcc), (ravi.clone(), Vec::new()));
    }

    #[test]
    fn nobody_twice_and_notes_to_oneself() {
        assert_eq!(
            reply(
                "asha@x.org",
                false,
                &[],
                &["Asha@x.org", "ravi@x.org"],
                &["ravi@x.org"]
            ),
            (
                vec!["asha@x.org".to_owned(), "ravi@x.org".to_owned()],
                vec![]
            )
        );
        assert_eq!(
            reply("me@example.org", true, &[], &["me@example.org"], &[]),
            (vec!["me@example.org".to_owned()], vec![])
        );
    }
}
