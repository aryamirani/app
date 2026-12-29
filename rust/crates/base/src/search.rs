//! Full-text message search, shared by the networks' message indexes.
//!
//! Every account keeps the text of its messages in an SQLite FTS5 table next to its other data
//! (WhatsApp: in `messages.db`; Matrix: `search.db`, filled from the SDK's event cache). The text
//! is stored unencrypted, like the rest of the app's own databases, so it can be searched. A
//! search runs on every account's index and [`crate::inbox`] merges the results, newest first.
//!
//! Matching is by word prefix, ignoring case and accents: "cafe sto" finds "Café Stories". Scripts
//! written without spaces between words (Chinese, Japanese, Thai) only match at the start of a
//! run of text.

use rusqlite::{Connection, OptionalExtension, params};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::api::types::{MessageKind, TextSpan};

/// FTS5 tokenizer for message text: Unicode words, case- and accent-insensitive. The migrations
/// spell it out (SQL can't take a constant); tests check they match.
pub const TOKENIZER: &str = "unicode61 remove_diacritics 2";

/// Marks around matched words in `snippet()` output: private-use characters, which don't occur in
/// message text.
pub const MATCH_START: char = '\u{E000}';
pub const MATCH_END: char = '\u{E001}';

/// Words of context in a snippet.
const SNIPPET_WORDS: u32 = 12;

/// A message search, as each network runs it.
#[derive(Debug, Clone)]
pub struct MessageQuery {
    /// FTS5 query from [`match_expression`].
    pub expression: String,
    /// The words searched for ([`search_words`]), for a network to widen the search with (a
    /// WhatsApp mention is written by number: a word naming someone also finds their number).
    pub words: Vec<String>,
    /// Only messages older than this (Unix milliseconds), for the next page.
    pub before_ms: Option<i64>,
    /// At most this many matches, newest first.
    pub limit: u32,
    /// Only in this chat.
    pub chat_id: Option<String>,
    /// A JSON array of eligible chat ids from this account's inbox, for `in:`.
    pub chat_filter: Option<String>,
    /// A sender name or ID substring, or "me".
    pub sender: Option<String>,
    /// Only messages that are one of these ([`MessageKind::Link`]: with a link); all if empty.
    pub kinds: Vec<MessageKind>,
    /// Only the user's own messages, or only others'.
    pub from_me: Option<bool>,
    /// Only messages sent at this time or later (Unix milliseconds).
    pub since_ms: Option<i64>,
}

impl MessageQuery {
    /// SQL for [`Self::kinds`], over the index's columns `kind` and `text`. Only fixed names go in.
    pub fn kinds_sql(&self, kind: &str, text: &str) -> String {
        if self.kinds.is_empty() {
            return "1".to_owned();
        }
        let names: Vec<String> = self
            .kinds
            .iter()
            .filter(|k| **k != MessageKind::Link)
            .map(|k| format!("'{}'", k.name()))
            .collect();
        let mut any = Vec::new();
        if !names.is_empty() {
            any.push(format!("{kind} IN ({})", names.join(", ")));
        }
        if self.kinds.contains(&MessageKind::Link) {
            any.push(format!(
                "{text} LIKE '%http://%' OR {text} LIKE '%https://%' OR {text} LIKE '%www.%'"
            ));
        }
        format!("({})", any.join(" OR "))
    }
}

/// One message matching a [`MessageQuery`].
#[derive(Debug, Clone, PartialEq)]
pub struct MessageMatch {
    pub chat_id: String,
    pub event_id: String,
    pub sender_id: String,
    pub sender_name: Option<String>,
    pub is_own: bool,
    pub timestamp_ms: i64,
    pub kind: MessageKind,
    pub snippet: Vec<TextSpan>,
}

/// Turns what the user typed into an FTS5 query: every word has to occur, as the start of a word
/// ("hel wor" finds "Hello world"). `None` when there is nothing to search for.
pub fn match_expression(input: &str) -> Option<String> {
    let terms: Vec<String> = search_words(input)
        .iter()
        .map(|word| prefix(word))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// The words of what the user typed that can match something.
pub fn search_words(input: &str) -> Vec<String> {
    input
        .split_whitespace()
        // Punctuation alone has no tokens; FTS5 rejects an empty phrase.
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(ToOwned::to_owned)
        .collect()
}

/// An FTS5 phrase matching words that start with `word`.
fn prefix(word: &str) -> String {
    format!("\"{}\"*", word.replace('"', "\"\""))
}

/// Like [`match_expression`] for `words`, where each word may also be matched by any of its
/// `alternatives` (whole words, such as the numbers of the people a name fits).
pub fn expression_with_alternatives(words: &[String], alternatives: &[Vec<String>]) -> String {
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            let others = alternatives.get(i).map(Vec::as_slice).unwrap_or_default();
            if others.is_empty() {
                return prefix(word);
            }
            let mut any = vec![prefix(word)];
            any.extend(
                others
                    .iter()
                    .map(|other| format!("\"{}\"", other.replace('"', "\"\""))),
            );
            format!("({})", any.join(" OR "))
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Adds one-edit neighbors from a bounded section of the existing FTS index.
pub fn add_typo_alternatives(
    conn: &Connection,
    words: &[String],
    alternatives: &mut [Vec<String>],
) -> rusqlite::Result<()> {
    let mut eligible = words
        .iter()
        .zip(alternatives)
        .take(8)
        .filter_map(|(word, choices)| {
            let letters: Vec<_> = fold(word).chars().take(33).collect();
            ((5..=32).contains(&letters.len()) && letters.iter().all(|c| c.is_alphanumeric()))
                .then_some((letters, choices))
        })
        .take(3)
        .peekable();
    if eligible.peek().is_none() {
        return Ok(());
    }
    // The instance view can stop at the first occurrence. The row view counts every
    // occurrence of a term before returning it, even when the query only asks for the term.
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.estuary_search_instances
         USING fts5vocab(main, messages_fts, instance)",
    )?;
    let mut lookup = conn.prepare_cached(
        "SELECT term FROM temp.estuary_search_instances WHERE term >= ?1 AND term < ?2
         ORDER BY term LIMIT 1",
    )?;
    for (letters, choices) in eligible {
        let typed: String = letters.iter().collect();
        let typed_end = format!("{typed}{}", char::MAX);
        if lookup.exists(params![typed, typed_end])? {
            continue;
        }
        let mut start: String = letters[..2].iter().collect();
        let end = format!("{start}{}", char::MAX);
        let mut added = 0;
        // shortcut: dense prefixes may omit rare spellings, increase only with device measurements.
        for _ in 0..64 {
            let Some(term) = lookup
                .query_row(params![start, end], |row| row.get::<_, String>(0))
                .optional()?
            else {
                break;
            };
            start.clear();
            start.push_str(&term);
            // Seek past every occurrence of this token. The tokenizer never emits a control
            // character, so this still visits longer tokens beginning with the same letters.
            start.push('\u{1}');
            let mut candidate = [char::default(); 34];
            let token = word_chars(&term, &mut candidate[..letters.len() + 2]);
            if token != letters && one_typo(&letters, token) && !choices.contains(&term) {
                choices.push(term);
                added += 1;
                if added == 2 {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// SQL for the snippet of the first column of FTS5 table `table`, to be read by
/// [`snippet_spans`].
pub fn snippet_sql(table: &str) -> String {
    format!(
        "snippet({table}, 0, char({}), char({}), '…', {SNIPPET_WORDS})",
        u32::from(MATCH_START),
        u32::from(MATCH_END)
    )
}

/// Splits a snippet from [`snippet_sql`] into plain and highlighted parts, on one line.
pub fn snippet_spans(snippet: &str) -> Vec<TextSpan> {
    let mut spans = Vec::new();
    let mut text = String::new();
    let mut highlighted = false;
    for c in snippet.chars() {
        match c {
            MATCH_START | MATCH_END => {
                if !text.is_empty() {
                    spans.push(TextSpan {
                        text: std::mem::take(&mut text),
                        highlighted,
                    });
                }
                highlighted = c == MATCH_START;
            }
            '\r' => {}
            '\n' => text.push(' '),
            c => text.push(c),
        }
    }
    if !text.is_empty() {
        spans.push(TextSpan { text, highlighted });
    }
    spans
}

/// Lowercase without accents ("Zoë" → "zoe"), for substring matching of names.
pub fn fold(text: &str) -> String {
    text.to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}

/// `LIKE` patterns for the WhatsApp addresses (`<number>@s.whatsapp.net`) of the people whose
/// phone number `query` is, or is part of, however it's written: "+1 (555) 010-0001", "0049 …",
/// or with a country's leading 0. None if it isn't a number: the rest of an address is the same
/// for everyone, so words mustn't be looked for in it.
pub fn whatsapp_number_patterns(query: &str) -> Vec<String> {
    // Copied numbers can come with invisible marks for the direction of the text.
    let is_mark = |c: char| matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let query = query.trim_matches(|c: char| c.is_whitespace() || is_mark(c));
    let (has_code, number) = match query.strip_prefix('+') {
        Some(rest) => (true, rest),
        None => (false, query),
    };
    // "+44 (0)20 …": the 0 is only for calls within the country.
    let number = if has_code {
        number.replacen("(0)", "", 1)
    } else {
        number.to_owned()
    };
    let between = |c: char| {
        c.is_whitespace()
            || is_mark(c)
            || matches!(c, '-' | '(' | ')' | '.' | '/' | '\u{2010}'..='\u{2015}')
    };
    if number.chars().any(|c| !c.is_ascii_digit() && !between(c)) {
        return Vec::new();
    }
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return Vec::new();
    }
    let starts = |digits: &str| format!("{digits}%@s.whatsapp.net");
    let has = |digits: &str| format!("%{digits}%@s.whatsapp.net");
    if has_code {
        return vec![starts(&digits)];
    }
    let mut patterns = vec![has(&digits)];
    // A few digits starting with 0 are more likely from the middle of a number.
    if digits.len() >= 7 {
        match digits.strip_prefix("00") {
            // Country codes never start with 0.
            Some(rest) if !rest.starts_with('0') => patterns.push(starts(rest)),
            _ => patterns.extend(digits.strip_prefix('0').map(has)),
        }
    }
    patterns
}

/// Prepares the folded query once, then ranks folded chat names without per-row allocations.
pub struct ChatNameSearch {
    query: String,
    terms: Vec<Vec<char>>,
}

impl ChatNameSearch {
    pub fn new(query: &str) -> Self {
        Self {
            query: query.to_owned(),
            terms: query
                .split_whitespace()
                .map(|term| term.chars().take(65).collect())
                .collect(),
        }
    }

    pub fn rank(&self, name: &str) -> i64 {
        if name == self.query {
            return 4;
        }
        if name.starts_with(&self.query) {
            return 3;
        }
        if name.contains(&self.query) {
            return 2;
        }
        let mut buffer = [char::default(); 65];
        i64::from(
            !self.terms.is_empty()
                && self
                    .terms
                    .iter()
                    .zip(self.query.split_whitespace())
                    .all(|(letters, term)| {
                        name.split(|ch: char| !ch.is_alphanumeric()).any(|word| {
                            if word.starts_with(term) {
                                return true;
                            }
                            if !(4..=64).contains(&letters.len()) {
                                return false;
                            }
                            let word = word_chars(word, &mut buffer[..=letters.len()]);
                            (letters.len() - 1..=word.len())
                                .any(|end| one_typo(&word[..end], letters))
                        })
                    }),
        )
    }
}

fn word_chars<'a>(word: &str, buffer: &'a mut [char]) -> &'a [char] {
    let mut len = 0;
    for (slot, ch) in buffer.iter_mut().zip(word.chars()) {
        *slot = ch;
        len += 1;
    }
    &buffer[..len]
}

fn one_typo(left: &[char], right: &[char]) -> bool {
    let (short, long) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    if long.len() - short.len() > 1 {
        return false;
    }
    let first = short.iter().zip(long).take_while(|(a, b)| a == b).count();
    match long.len() - short.len() {
        0 if first == short.len() => true,
        0 => {
            short[first + 1..] == long[first + 1..]
                || (first + 1 < short.len()
                    && short[first] == long[first + 1]
                    && short[first + 1] == long[first]
                    && short[first + 2..] == long[first + 2..])
        }
        1 => short[first..] == long[first + 1..],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn span(text: &str, highlighted: bool) -> TextSpan {
        TextSpan {
            text: text.to_owned(),
            highlighted,
        }
    }

    #[test]
    fn expressions_are_word_prefixes_and_escaped() {
        assert_eq!(match_expression("  "), None);
        assert_eq!(match_expression("?! -"), None);
        assert_eq!(
            match_expression("hel \"wor"),
            Some(r#""hel"* """wor"*"#.to_owned())
        );
    }

    #[test]
    fn alternatives_widen_each_word() {
        let words = vec!["ali".to_owned(), "lunch".to_owned()];
        let alternatives = [vec!["15550001".to_owned()], Vec::new()];
        assert_eq!(
            expression_with_alternatives(&words, &alternatives),
            r#"("ali"* OR "15550001") AND "lunch"*"#
        );
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE t USING fts5(body, tokenize = '{TOKENIZER}');
             INSERT INTO t (body) VALUES ('@15550001 lunch?'), ('lunch alone'), ('ali lunch');"
        ))
        .unwrap();
        let found: i64 = conn
            .query_row(
                "SELECT count(*) FROM t WHERE t MATCH ?1",
                [expression_with_alternatives(&words, &alternatives)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, 2);
    }

    #[test]
    fn fts_expands_typos_using_indexed_words() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE messages_fts USING fts5(body, tokenize = '{TOKENIZER}');
             INSERT INTO messages_fts (body) VALUES ('meet at the station'), ('stationary bike'), ('unrelated');
             WITH RECURSIVE rows(n) AS (VALUES (1) UNION ALL SELECT n+1 FROM rows WHERE n<5000)
             INSERT INTO messages_fts (body) SELECT 'stacked stacked stacked' FROM rows;"
        )).unwrap();
        let words = search_words("meet statoin");
        let mut alternatives = vec![Vec::new(); words.len()];
        add_typo_alternatives(&conn, &words, &mut alternatives).unwrap();
        assert_eq!(
            alternatives,
            [Vec::<String>::new(), vec!["station".to_owned()]]
        );
        let found: String = conn
            .query_row(
                "SELECT body FROM messages_fts WHERE messages_fts MATCH ?1",
                [expression_with_alternatives(&words, &alternatives)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, "meet at the station");
        let words = search_words("stati");
        let mut alternatives = vec![Vec::new()];
        add_typo_alternatives(&conn, &words, &mut alternatives).unwrap();
        assert!(alternatives[0].is_empty());
    }

    #[test]
    fn numbers_are_found_however_they_are_written() {
        let conn = Connection::open_in_memory().unwrap();
        let finds = |query: &str, address: &str| {
            whatsapp_number_patterns(query).iter().any(|pattern| {
                conn.query_row("SELECT ?1 LIKE ?2", [address, pattern], |r| r.get(0))
                    .unwrap()
            })
        };
        let us = "15550100001@s.whatsapp.net";
        for query in [
            "15550100001",
            "+15550100001",
            "+1 555 010 0001",
            "+1 (555) 010-0001",
            "001 555 010 0001",
            "555.010.0001",
            "555 010",
            "+1 555",
            "0001",
            "0100001",
            "\u{202A}+1\u{A0}555\u{2011}010\u{2011}0001\u{202C}",
        ] {
            assert!(finds(query, us), "{query}");
        }
        for query in ["+555 010 0001", "+1 555 010 0002", "2", "001 556 010 0001"] {
            assert!(!finds(query, us), "{query}");
        }
        // Written as within the country, and with its 0 in brackets.
        assert!(finds("020 7946 0001", "442079460001@s.whatsapp.net"));
        assert!(finds("+44 (0)20 7946 0001", "442079460001@s.whatsapp.net"));
        // Only people's addresses have their number.
        assert!(!finds("15550100001", "15550100001@lid"));
        assert!(!finds("15550100001", "15550100001-1400000000@g.us"));
    }

    #[test]
    fn words_are_not_numbers() {
        for query in [
            "", " ", "+", "()", "hat", "s", "net", "whatsapp", "@", "1@", "room 5", "5%", "1+1",
            "12_",
        ] {
            assert_eq!(
                whatsapp_number_patterns(query),
                Vec::<String>::new(),
                "{query}"
            );
        }
    }

    #[test]
    fn snippets_split_into_spans() {
        let snippet =
            format!("…say {MATCH_START}hello{MATCH_END} to\nthe {MATCH_START}world{MATCH_END}");
        assert_eq!(
            snippet_spans(&snippet),
            [
                span("…say ", false),
                span("hello", true),
                span(" to the ", false),
                span("world", true),
            ]
        );
    }

    #[test]
    fn folds_case_and_accents() {
        assert_eq!(fold("Zoë CAFÉ"), "zoe cafe");
    }

    #[test]
    fn ranks_chat_names_and_tolerates_one_typo() {
        let name = fold("Café Stories");
        let name_rank = |name, query| ChatNameSearch::new(query).rank(name);
        assert_eq!(name_rank(&name, "cafe stories"), 4);
        assert_eq!(name_rank(&name, "cafe"), 3);
        assert_eq!(name_rank(&name, "stories"), 2);
        for input in [
            "cafe stoires",
            "storiez",
            "storiees",
            "storie",
            "cfae stories",
        ] {
            assert!(name_rank(&name, input) > 0, "{input}");
        }
        assert_eq!(name_rank(&name, "xafe xttxies"), 0);
        assert_eq!(name_rank("太陽", "月"), 0);
        assert_eq!(name_rank("太陽", "太"), 3);
        assert_eq!(name_rank("office", "of%"), 0);
    }

    #[test]
    fn fts_matches_prefixes_ignoring_case_and_accents() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE t USING fts5(body, tokenize = '{TOKENIZER}');
             INSERT INTO t (body) VALUES ('Café Stories tonight'), ('nothing here');"
        ))
        .unwrap();
        let expression = match_expression("cafe STO").unwrap();
        let snippet: String = conn
            .query_row(
                &format!("SELECT {} FROM t WHERE t MATCH ?1", snippet_sql("t")),
                [expression],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            snippet_spans(&snippet),
            [
                span("Café", true),
                span(" ", false),
                span("Stories", true),
                span(" tonight", false),
            ]
        );
    }
}
