//! Leaving out what a mail only repeats: the mails it answers, quoted below (or above) it, and
//! the sender's signature. When in doubt the text stays: showing a quote twice is better than
//! losing what someone wrote.

/// A mail's own text, and whether earlier mails quoted in it were left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Visible {
    pub(crate) text: String,
    pub(crate) had_quote: bool,
}

/// What stands before a forwarded mail, in mails that are kept whole.
const FORWARDED: &[&str] = &[
    "forwarded message",
    "weitergeleitete nachricht",
    "message transféré",
    "mensaje reenviado",
    "messaggio inoltrato",
    "mensagem encaminhada",
    "doorgestuurd bericht",
    "begin forwarded message",
];

/// "From:" as mail apps write it above a mail they quote.
const FROM_LABELS: &[&str] = &[
    "from",
    "von",
    "de",
    "da",
    "van",
    "från",
    "fra",
    "od",
    "от",
    "发件人",
    "寄件者",
    "差出人",
    "보낸 사람",
    "प्रेषक",
    "lähettäjä",
    "kimden",
    "feladó",
    "odesílatel",
];
/// "Sent:" or "Date:".
const DATE_LABELS: &[&str] = &[
    "sent",
    "date",
    "gesendet",
    "datum",
    "envoyé",
    "enviado",
    "enviada em",
    "fecha",
    "data",
    "inviato",
    "verzonden",
    "skickat",
    "sendt",
    "dato",
    "wysłano",
    "дата",
    "отправлено",
    "发送时间",
    "寄件日期",
    "送信日時",
    "日付",
    "보낸 날짜",
    "दिनांक",
    "lähetetty",
    "gönderildi",
    "tarih",
    "elküldve",
    "odesláno",
];

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_quoted(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

/// "Label: value", the label without the stars some apps put around it.
fn label(line: &str) -> Option<String> {
    let line = line.trim().trim_start_matches(['>', ' ']);
    let end = line.find([':', '：'])?;
    let label = line[..end].trim().trim_matches('*').trim();
    (!label.is_empty() && label.chars().count() <= 24).then(|| label.to_lowercase())
}

/// Whether a quoted mail's header ("From: … Sent: … To: …") starts at `lines[at]`.
pub(crate) fn header_block_at(lines: &[&str], at: usize) -> bool {
    let is_one_of = |line: &str, labels: &[&str]| {
        label(line).is_some_and(|label| labels.contains(&label.as_str()))
    };
    if !is_one_of(lines[at], FROM_LABELS) {
        return false;
    }
    let following: Vec<&str> = lines[at + 1..]
        .iter()
        .filter(|line| !is_blank(line))
        .take(3)
        .copied()
        .collect();
    following.iter().any(|line| is_one_of(line, DATE_LABELS))
        && following
            .iter()
            .filter(|line| label(line).is_some())
            .count()
            >= 2
}

/// "-----Original Message-----", in any language: words between dashes.
fn is_divider(line: &str) -> bool {
    let line = line.trim();
    let inner = line.trim_matches('-');
    let dashes = line.len() - inner.len();
    dashes >= 6
        && line.starts_with("--")
        && line.ends_with("--")
        && inner.trim().chars().any(char::is_alphabetic)
}

/// "On Monday Asha wrote:", in any language: it ends with a colon and names a time or an address.
/// At most three lines; `end` is the one after it. Returns where it starts.
fn attribution_before(lines: &[&str], end: usize) -> Option<usize> {
    let last = (0..end).rev().take(2).find(|&i| !is_blank(lines[i]))?;
    if !lines[last].trim_end().ends_with([':', '：']) {
        return None;
    }
    let mut start = last;
    for _ in 0..3 {
        let whole = lines[start..=last].join(" ");
        let telling = whole.contains('@')
            || whole.chars().filter(char::is_ascii_digit).count() >= 3
            || whole.trim_end_matches([':', '：', ' ']).ends_with("wrote");
        let begins = start == 0 || is_blank(lines[start - 1]) || is_quoted(lines[start - 1]);
        if telling && begins && whole.chars().count() < 400 {
            return Some(start);
        }
        if start == 0 || is_blank(lines[start - 1]) || is_quoted(lines[start - 1]) {
            return None;
        }
        start -= 1;
    }
    None
}

/// Runs of quoted lines (blank ones between them included), as line ranges.
fn quoted_runs(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !is_quoted(line) {
            continue;
        }
        match runs.last_mut() {
            Some((_, end)) if lines[*end..i].iter().all(|line| is_blank(line)) => *end = i + 1,
            _ => runs.push((i, i + 1)),
        }
    }
    runs
}

pub(crate) fn is_forward(subject: &str, text: &str) -> bool {
    let subject = subject.trim().to_lowercase();
    let prefixed = [
        "fwd:", "fw:", "wg:", "tr:", "rv:", "i:", "enc:", "fwd ", "转发",
    ]
    .iter()
    .any(|prefix| subject.starts_with(prefix));
    prefixed || {
        let text = text.to_lowercase();
        FORWARDED.iter().any(|marker| text.contains(marker))
    }
}

/// The text of a plain-text mail without quotes and signature.
pub(crate) fn visible_text(text: &str) -> Visible {
    let normal = text.replace("\r\n", "\n").replace('\u{a0}', " ");
    let lines: Vec<&str> = normal.lines().collect();
    let mut end = lines.len();
    let mut had_quote = false;

    // Everything from a quoted mail's header on is that mail.
    let header = (0..end).find(|&i| {
        (is_divider(lines[i])
            && lines[i + 1..end]
                .iter()
                .filter(|line| !is_blank(line))
                .take(2)
                .any(|line| label(line).is_some()))
            || header_block_at(&lines[..end], i)
    });
    if let Some(at) = header {
        let mut at = at;
        // The line some apps draw above it.
        while at > 0
            && (is_blank(lines[at - 1])
                || (lines[at - 1].trim().len() >= 8
                    && lines[at - 1]
                        .trim()
                        .chars()
                        .all(|c| matches!(c, '_' | '-' | '='))))
        {
            at -= 1;
        }
        end = at;
        had_quote = true;
    }

    let runs = quoted_runs(&lines[..end]);
    let trailing = runs
        .last()
        .copied()
        .filter(|(_, stop)| after_is_signature(&lines[*stop..end]));
    if let Some((start, _)) = trailing {
        end = attribution_before(&lines, start).unwrap_or(start);
        had_quote = true;
    }
    // Several quotes with answers in between are a conversation of their own and stay; a single
    // one, answered below it, goes.
    let inner: Vec<(usize, usize)> = runs.into_iter().filter(|(_, stop)| *stop <= end).collect();
    let mut kept: Vec<&str> = match inner.as_slice() {
        [(start, stop)] => {
            let start = attribution_before(&lines, *start).unwrap_or(*start);
            had_quote = true;
            lines[..start]
                .iter()
                .chain(&lines[*stop..end])
                .copied()
                .collect()
        }
        _ => lines[..end].to_vec(),
    };
    // "-- " and what follows is the signature (RFC 3676); at the very top it's something else.
    if let Some(signature) = kept
        .iter()
        .rposition(|line| *line == "-- " || *line == "--")
        && kept[..signature].iter().any(|line| !is_blank(line))
    {
        kept.truncate(signature);
    }
    let text = tidy(&kept.join("\n"));
    if text.is_empty() && had_quote {
        // Nothing but a quote: that's what was sent.
        return Visible {
            text: tidy(&normal),
            had_quote: false,
        };
    }
    Visible { text, had_quote }
}

/// Whether nothing but a signature follows a quote.
fn after_is_signature(rest: &[&str]) -> bool {
    let first = rest.iter().find(|line| !is_blank(line));
    first.is_none_or(|line| *line == "-- " || *line == "--")
}

/// `text` without spaces at line ends and without gaps of more than one empty line.
pub(crate) fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !tidy.is_empty() {
            tidy.push('\n');
            if blank > 0 {
                tidy.push('\n');
            }
        }
        blank = 0;
        tidy.push_str(line);
    }
    tidy
}

/// Joins the lines of a mail sent as `format=flowed` (RFC 3676): a line that ends with a space
/// goes on in the next one.
pub(crate) fn unwrap_flowed(text: &str, delete_space: bool) -> String {
    let depth = |line: &str| line.bytes().take_while(|b| *b == b'>').count();
    let mut unwrapped = String::with_capacity(text.len());
    let mut open: Option<usize> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let quote = depth(line);
        let content = &line[quote..];
        let content = content.strip_prefix(' ').unwrap_or(content);
        let signature = content == "-- ";
        if open == Some(quote) && !signature {
            unwrapped.push_str(content);
        } else {
            if !unwrapped.is_empty() {
                unwrapped.push('\n');
            }
            if quote > 0 {
                unwrapped.push_str(&line[..quote]);
                unwrapped.push(' ');
            }
            unwrapped.push_str(content);
        }
        open = (content.ends_with(' ') && !signature).then_some(quote);
        if open.is_some() && delete_space {
            unwrapped.pop();
        }
    }
    unwrapped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(text: &str) -> (String, bool) {
        let visible = visible_text(text);
        (visible.text, visible.had_quote)
    }

    #[test]
    fn cuts_the_quoted_mail_and_who_wrote_it() {
        for attribution in [
            "On Mon, 3 Nov 2026 at 10:15, Asha Rao <asha@example.org> wrote:",
            "On Mon, 3 Nov 2026 at 10:15, Asha Rao\n<asha@example.org> wrote:",
            "Am 03.11.2026 um 10:15 schrieb Asha Rao:",
            "Le lun. 3 nov. 2026 à 10:15, Asha Rao <asha@example.org> a écrit :",
            "El 3/11/2026 a las 10:15, Asha Rao escribió:",
            "सोम, 3 नव॰ 2026 को 10:15 am बजे को Asha Rao <asha@example.org> ने लिखा:",
            "2026年11月3日 10:15，Asha Rao <asha@example.org> 写道：",
        ] {
            let mail =
                format!("Fine with me.\n\nSee you\n\n{attribution}\n> Lunch at one?\n>\n> Asha\n");
            assert_eq!(
                visible(&mail),
                ("Fine with me.\n\nSee you".to_owned(), true),
                "{attribution}"
            );
        }
    }

    #[test]
    fn keeps_answers_between_quotes() {
        let mail = "> When?\nAt one.\n\n> Where?\nThe usual place.\n";
        assert_eq!(visible(mail), (mail.trim_end().to_owned(), false));
    }

    #[test]
    fn an_answer_below_the_quote_stands_alone() {
        let mail =
            "On 3 Nov 2026, Asha wrote:\n> Lunch at one?\n\nYes, gladly.\n-- \nRavi\n+91 000";
        assert_eq!(visible(mail), ("Yes, gladly.".to_owned(), true));
    }

    #[test]
    fn cuts_outlooks_header_blocks() {
        for block in [
            "-----Original Message-----\nFrom: Asha Rao\nSent: Monday\nTo: Ravi\nSubject: Lunch\n\nLunch at one?",
            "________________________________\nFrom: Asha Rao <a@example.org>\nSent: Monday, November 3\nTo: Ravi\nSubject: Lunch\n\nLunch?",
            "*Von:* Asha Rao\n*Gesendet:* Montag\n*An:* Ravi\n*Betreff:* Lunch\n\nLunch?",
            "发件人: Asha\n发送时间: 2026年\n收件人: Ravi\n主题: Lunch\n\nLunch?",
        ] {
            assert_eq!(
                visible(&format!("Yes!\n\n{block}")),
                ("Yes!".to_owned(), true),
                "{block}"
            );
        }
    }

    #[test]
    fn ordinary_text_stays_whole() {
        for text in [
            "Shopping list:\n- milk\n- bread",
            "From: the station you can walk.\nIt's not far.",
            "He said three things in 2026:\n\nfirst, no.",
            "a\n--\nb is under a line, not a signature... or is it",
        ] {
            assert!(!visible_text(text).had_quote, "{text}");
        }
        assert_eq!(
            visible("Shopping list:\n- milk").0,
            "Shopping list:\n- milk"
        );
    }

    #[test]
    fn a_mail_that_is_only_a_quote_shows_it() {
        let mail = "On 3 Nov 2026, Asha wrote:\n> Lunch at one?";
        assert_eq!(visible(mail), (mail.to_owned(), false));
    }

    #[test]
    fn joins_flowed_lines() {
        let mail = "This goes \non here.\n> quoted \n> too\n-- \nAsha";
        assert_eq!(
            unwrap_flowed(mail, false),
            "This goes on here.\n> quoted too\n-- \nAsha"
        );
    }

    #[test]
    fn tells_forwards_apart() {
        assert!(is_forward("Fwd: Lunch", ""));
        assert!(is_forward(
            "Lunch",
            "---------- Forwarded message ---------\nFrom: x"
        ));
        assert!(!is_forward("Re: Lunch", "Yes"));
    }
}
