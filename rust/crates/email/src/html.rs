//! A mail's HTML: reduced to the text and little formatting a chat bubble shows, or made safe to
//! show whole on a page of its own.
//!
//! ammonia (html5ever, the parser browsers' rules are written down in) reads the mail and leaves
//! only known tags and attributes, well-formed. That is easy to read into a small tree, which is
//! where quotes, signatures and hidden text are taken out.

use std::collections::{HashMap, HashSet};

use ammonia::Builder;

use crate::{
    dark::{self, Part, Theme},
    parse::one_emoji,
    quotes,
};

/// The most of a mail kept to show and search, in bytes.
pub(crate) const MAX_TEXT: usize = 64 * 1024;

/// What a mail's HTML has to show in a chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) text: String,
    /// The same with its formatting, if it has any worth showing.
    pub(crate) html: Option<String>,
    /// Pictures the mail carries itself, in the part that's shown (their Content-IDs).
    pub(crate) pictures: Vec<String>,
    /// Earlier mails quoted in it were left out.
    pub(crate) had_quote: bool,
    /// It has a layout: a newsletter, a receipt.
    pub(crate) is_designed: bool,
}

#[derive(Debug, Clone)]
enum Node {
    Text(String),
    Element(Element),
}

#[derive(Debug, Clone, Default)]
struct Element {
    tag: String,
    attributes: HashMap<String, String>,
    children: Vec<Node>,
}

impl Element {
    fn attribute(&self, name: &str) -> &str {
        self.attributes.get(name).map_or("", String::as_str)
    }

    fn has_class(&self, prefix: &str) -> bool {
        self.attribute("class")
            .split_whitespace()
            .any(|class| class.starts_with(prefix))
    }

    /// Text that's there for mail lists or screen readers only.
    fn is_hidden(&self) -> bool {
        if self.attributes.contains_key("hidden") {
            return true;
        }
        let style: String = self
            .attribute("style")
            .to_lowercase()
            .split_whitespace()
            .collect();
        style.contains("display:none")
            || style.contains("mso-hide:all")
            || style.contains("visibility:hidden")
            || (style.contains("max-height:0") && style.contains("overflow:hidden"))
    }

    /// Whether its text has no size and so isn't seen; `None`: the same as around it. Newsletters
    /// do that to everything between their columns, and give the text itself a size again.
    fn is_sizeless(&self) -> Option<bool> {
        let mut sizeless =
            (self.tag == "font" && self.attributes.contains_key("size")).then_some(false);
        for declaration in self.attribute("style").to_lowercase().split(';') {
            let Some((name, value)) = declaration.split_once(':') else {
                continue;
            };
            let size = match name.trim() {
                "font-size" => value.split_whitespace().next(),
                // "italic 700 13px/20px Arial": weights are numbers without a unit.
                "font" => value
                    .split_whitespace()
                    .map(|word| word.split('/').next().unwrap_or(word))
                    .find(|word| {
                        word.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                            && (word.parse::<f32>().is_err() || word.parse() == Ok(0.0_f32))
                    }),
                _ => None,
            };
            let Some(size) = size else { continue };
            let unit = size.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            let number = size[..size.len() - unit.len()].parse::<f32>();
            sizeless = match (number, unit) {
                (Ok(0.0), _) => Some(true),
                // A part of the size around it.
                (_, "em" | "%" | "ex" | "ch" | "smaller" | "larger" | "inherit") => sizeless,
                _ => Some(false),
            };
        }
        sizeless
    }

    /// The mail (or its header) an app put below the answer, in an element of its own.
    fn is_quote(&self) -> bool {
        self.has_class("gmail_quote")
            || self.has_class("gmail_extra")
            || self.has_class("yahoo_quoted")
            || self.has_class("protonmail_quote")
            || self.has_class("moz-cite-prefix")
            || self.has_class("zmail_extra")
            || self.has_class("tutanota_quote")
            || (self.tag == "blockquote" && self.attribute("type").eq_ignore_ascii_case("cite"))
    }

    /// Everything from here on is the quoted mail.
    fn starts_quote(&self) -> bool {
        matches!(
            self.attribute("id"),
            "divRplyFwdMsg"
                | "x_divRplyFwdMsg"
                | "appendonsend"
                | "mail-editor-reference-message-container"
                | "OLK_SRC_BODY_SECTION"
        )
    }

    fn is_signature(&self) -> bool {
        self.has_class("gmail_signature")
            || self.has_class("moz-signature")
            || self.has_class("protonmail_signature_block")
            || matches!(
                self.attribute("id"),
                "Signature" | "ms-outlook-mobile-signature" | "x_Signature" | "AppleMailSignature"
            )
    }
}

fn cleaner() -> &'static Builder<'static> {
    static CLEANER: std::sync::OnceLock<Builder<'static>> = std::sync::OnceLock::new();
    CLEANER.get_or_init(|| {
        let mut builder = Builder::default();
        builder
            .add_tags(["font", "address", "big", "section", "main"])
            .add_generic_attributes(["class", "id", "style", "hidden"])
            .add_tag_attributes("blockquote", ["type"])
            .add_tag_attributes("img", ["src", "alt", "width", "height"])
            .clean_content_tags(HashSet::from([
                "script", "style", "title", "head", "noscript", "template", "svg", "math",
                "object", "iframe", "select", "textarea",
            ]))
            // Checked again where a link is written; "cid" and "data" are the mail's own pictures.
            .url_schemes(HashSet::from([
                "http", "https", "mailto", "tel", "cid", "data",
            ]))
            .link_rel(None);
        builder
    })
}

/// Reads the well-formed HTML that ammonia writes.
fn tree(html: &str) -> Vec<Node> {
    let mut open: Vec<Element> = vec![Element::default()];
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('<') {
            let Some(end) = tag_end(after) else { break };
            let tag = &after[..end];
            rest = &after[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                // Well-formed: this closes the last one opened.
                if open.len() > 1
                    && open.last().is_some_and(|element| element.tag == name)
                    && let Some(element) = open.pop()
                    && let Some(parent) = open.last_mut()
                {
                    parent.children.push(Node::Element(element));
                }
                continue;
            }
            let element = read_tag(tag);
            if matches!(element.tag.as_str(), "br" | "hr" | "img" | "wbr" | "col") {
                if let Some(parent) = open.last_mut() {
                    parent.children.push(Node::Element(element));
                }
            } else {
                open.push(element);
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            if let Some(parent) = open.last_mut() {
                parent.children.push(Node::Text(unescape(&rest[..end])));
            }
            rest = &rest[end..];
        }
    }
    while open.len() > 1 {
        if let Some(element) = open.pop()
            && let Some(parent) = open.last_mut()
        {
            parent.children.push(Node::Element(element));
        }
    }
    open.pop().map(|root| root.children).unwrap_or_default()
}

/// Where a tag ends: the ">" that's not in a quoted attribute.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quoted = false;
    tag.bytes().position(|byte| {
        if byte == b'"' {
            quoted = !quoted;
        }
        byte == b'>' && !quoted
    })
}

fn read_tag(tag: &str) -> Element {
    let (name, mut rest) = tag.split_once(' ').unwrap_or((tag, ""));
    let mut attributes = HashMap::new();
    while let Some((name, after)) = rest.split_once("=\"") {
        let Some((value, next)) = after.split_once('"') else {
            break;
        };
        attributes.insert(name.trim().to_owned(), unescape(value));
        rest = next;
    }
    Element {
        tag: name.to_owned(),
        attributes,
        children: Vec::new(),
    }
}

/// The few entities ammonia writes.
fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    text.replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// What a mail's HTML shows in a chat. `whole`: with everything it quotes (a forwarded mail).
pub(crate) fn shown(html: &str, whole: bool) -> Shown {
    let all = tree(&cleaner().clean(html).to_string());
    let mut nodes = all.clone();
    remove_hidden(&mut nodes, false);
    let seen = write(&nodes);
    if seen.text.is_empty() && seen.pictures.is_empty() {
        // Hidden in a way that's undone somewhere else, or it's all there is to say.
        nodes = all;
    }
    let everything = nodes.clone();
    let mut had_quote = false;
    if !whole {
        had_quote |= cut_after(&mut nodes);
        had_quote |= cut_quotes(&mut nodes);
        remove(&mut nodes, &Element::is_signature);
    }
    let mut shown = write(&nodes);
    if shown.text.is_empty() && shown.pictures.is_empty() && !whole {
        // Nothing but a quote, or a signature: that's what was sent.
        nodes = everything;
        had_quote = false;
        shown = write(&nodes);
    }
    let (tables, pictures) = layout(&nodes);
    // Without any text, its pictures are what it says.
    shown.is_designed = tables + pictures >= 5 || (shown.text.is_empty() && pictures > 0);
    shown.had_quote = had_quote;
    if shown.text.len() > MAX_TEXT || shown.html.as_ref().is_some_and(|h| h.len() > 2 * MAX_TEXT) {
        shown.html = None;
        shown.is_designed = true;
        truncate(&mut shown.text, MAX_TEXT);
    }
    if !shown.is_designed && !whole && shown.html.is_none() {
        // Apps without marks of their own write quotes as text.
        let visible = quotes::visible_text(&shown.text);
        shown.had_quote |= visible.had_quote;
        shown.text = visible.text;
    }
    shown
}

pub(crate) fn truncate(text: &mut String, max: usize) {
    if text.len() > max {
        text.truncate(text.floor_char_boundary(max));
    }
}

/// Takes out what isn't seen. `sizeless`: text here has no size.
fn remove_hidden(nodes: &mut Vec<Node>, sizeless: bool) {
    nodes.retain_mut(|node| match node {
        Node::Text(_) => !sizeless,
        Node::Element(element) => {
            let is_seen = !element.is_hidden();
            if is_seen {
                let sizeless = element.is_sizeless().unwrap_or(sizeless);
                remove_hidden(&mut element.children, sizeless);
            }
            is_seen
        }
    });
}

/// What Outlook writes after the name of who reacted.
pub(crate) const OUTLOOK_REACTED: &str = "reacted to your message";

/// The emoji of a mail that Outlook sends for a reaction, when the one it's for isn't at
/// Microsoft: a small picture, who reacted, and the mail quoted below.
pub(crate) fn outlook_reaction(html: &str) -> Option<&'static str> {
    /// Where the picture and the words are, reading from the start. `false`: enough was read.
    fn look(nodes: &[Node], picture: &mut Option<String>, text: &mut String) -> bool {
        nodes.iter().all(|node| {
            match node {
                Node::Text(part) => text.push_str(part),
                Node::Element(element) if element.tag == "img" => {
                    if picture.is_none() && text.trim().is_empty() {
                        *picture = Some(element.attribute("alt").trim().to_lowercase());
                    }
                }
                Node::Element(element) => return look(&element.children, picture, text),
            }
            text.push(' ');
            text.len() < 400
        })
    }
    let (mut picture, mut text) = (None, String::new());
    look(
        &tree(&cleaner().clean(html).to_string()),
        &mut picture,
        &mut text,
    );
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (who, _) = text.split_once(OUTLOOK_REACTED)?;
    if who.len() > 200 || who.contains(':') {
        return None;
    }
    match picture?.as_str() {
        "like" => Some("👍"),
        "heart" | "love" => Some("❤️"),
        "laugh" => Some("😆"),
        "surprised" => Some("😮"),
        "sad" => Some("😢"),
        "celebrate" => Some("🎉"),
        other => one_emoji(other),
    }
}

fn remove(nodes: &mut Vec<Node>, unwanted: &dyn Fn(&Element) -> bool) -> bool {
    let before = nodes.len();
    nodes.retain(|node| !matches!(node, Node::Element(element) if unwanted(element)));
    let mut removed = nodes.len() < before;
    for node in nodes {
        if let Node::Element(element) = node {
            removed |= remove(&mut element.children, unwanted);
        }
    }
    removed
}

fn text_of(nodes: &[Node]) -> String {
    write(nodes).text
}

/// Cuts everything from the start of a quoted mail that isn't in an element of its own: Outlook
/// writes its header ("From: … Sent: …") as paragraphs like any other. Returns whether it did.
fn cut_after(nodes: &mut Vec<Node>) -> bool {
    for i in 0..nodes.len() {
        let Node::Element(element) = &mut nodes[i] else {
            continue;
        };
        if element.starts_quote() || begins_with_header(element) {
            nodes.truncate(i);
            // The line drawn above it.
            while matches!(nodes.last(), Some(Node::Element(e)) if e.tag == "hr") {
                nodes.pop();
            }
            return true;
        }
        if cut_after(&mut element.children) {
            nodes.truncate(i + 1);
            return true;
        }
    }
    false
}

/// Whether `element` begins with a quoted mail's header, rather than having one further inside.
fn begins_with_header(element: &Element) -> bool {
    if !matches!(
        element.tag.as_str(),
        "div" | "p" | "td" | "table" | "font" | "span"
    ) {
        return false;
    }
    // Only the start is looked at: a mail has few elements that begin with "From:".
    let mut start = String::new();
    first_text(&element.children, &mut start);
    if !start.contains([':', '：']) {
        return false;
    }
    let text = text_of(&element.children);
    let lines: Vec<&str> = text.lines().collect();
    !lines.is_empty() && quotes::header_block_at(&lines, 0)
}

fn first_text(nodes: &[Node], start: &mut String) {
    for node in nodes {
        if start.trim().chars().count() > 24 {
            return;
        }
        match node {
            Node::Text(text) => start.push_str(text),
            Node::Element(element) => first_text(&element.children, start),
        }
    }
}

/// Takes out the quoted mails that are in elements of their own. Between several of them, answered
/// one by one, they stay: without them the answers would make no sense.
fn cut_quotes(nodes: &mut Vec<Node>) -> bool {
    let mut quotes = 0;
    let mut answered = 0;
    let mut waiting = false;
    count_quotes(nodes, &mut quotes, &mut answered, &mut waiting);
    if quotes == 0 {
        return false;
    }
    if answered >= 2 {
        // Only the last, unanswered one goes.
        return waiting && remove_last_quote(nodes);
    }
    remove(nodes, &Element::is_quote)
}

/// Counts quotes, and those with text after them (`waiting`: the last one has none so far).
fn count_quotes(nodes: &[Node], quotes: &mut u32, answered: &mut u32, waiting: &mut bool) {
    for node in nodes {
        match node {
            Node::Text(text) => {
                if *waiting && !text.trim().is_empty() {
                    *waiting = false;
                    *answered += 1;
                }
            }
            Node::Element(element) if element.has_class("moz-cite-prefix") => {}
            Node::Element(element) if element.is_quote() => {
                *quotes += 1;
                *waiting = true;
            }
            Node::Element(element) if element.is_signature() => {}
            Node::Element(element) => count_quotes(&element.children, quotes, answered, waiting),
        }
    }
}

fn remove_last_quote(nodes: &mut Vec<Node>) -> bool {
    for i in (0..nodes.len()).rev() {
        if let Node::Element(element) = &mut nodes[i] {
            if element.is_quote() {
                nodes.remove(i);
                return true;
            }
            if remove_last_quote(&mut element.children) {
                return true;
            }
        }
    }
    false
}

/// How many tables, and pictures from the internet, a mail is laid out with.
fn layout(nodes: &[Node]) -> (u32, u32) {
    let mut count = (0, 0);
    for node in nodes {
        if let Node::Element(element) = node {
            let inner = layout(&element.children);
            count.0 += inner.0 + u32::from(element.tag == "table");
            count.1 += inner.1
                + u32::from(element.tag == "img" && element.attribute("src").starts_with("http"));
        }
    }
    count
}

/// Writes a tree as text and as the HTML the app draws.
#[derive(Default)]
struct Writer {
    text: String,
    html: String,
    /// Line breaks owed before the next thing written: 1 a new line, 2 an empty one between.
    text_breaks: u8,
    html_breaks: u8,
    /// A space owed before the next word.
    space: bool,
    /// There's formatting worth keeping.
    formatted: bool,
    pictures: Vec<String>,
    /// What pictures say they show, for a mail that's nothing but pictures.
    descriptions: Vec<String>,
    pre: u32,
    lists: Vec<Option<u32>>,
}

fn write(nodes: &[Node]) -> Shown {
    let mut writer = Writer::default();
    writer.nodes(nodes);
    let mut text = quotes::tidy(&writer.text);
    if text.is_empty() {
        text = writer.descriptions.join("\n");
    }
    Shown {
        html: (writer.formatted && !text.is_empty()).then(|| writer.html.trim().to_owned()),
        text,
        pictures: writer.pictures,
        ..Shown::default()
    }
}

/// Characters newsletters pad their previews with, and spaces that aren't.
fn is_filler(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{34f}' | '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{180e}' | '\u{61c}'
    )
}

impl Writer {
    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Text(text) if self.pre > 0 => self.preformatted(text),
                Node::Text(text) => self.words(text),
                Node::Element(element) => self.element(element),
            }
        }
    }

    fn owe(&mut self, breaks: u8) {
        self.text_breaks = self.text_breaks.max(breaks);
        self.html_breaks = self.html_breaks.max(breaks);
        self.space = false;
    }

    /// Pays the line breaks owed.
    fn break_lines(&mut self) {
        if !self.text.is_empty() {
            for _ in 0..self.text_breaks {
                self.text.push('\n');
            }
        }
        if !self.html.is_empty() {
            for _ in 0..self.html_breaks {
                self.html.push_str("<br>");
            }
        }
        if self.text_breaks > 0 || self.text.is_empty() {
            self.space = false;
        }
        self.text_breaks = 0;
        self.html_breaks = 0;
    }

    fn words(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !is_filler(*c)).collect();
        let mut first = true;
        for word in text.split(char::is_whitespace) {
            if !first {
                self.space = true;
            }
            first = false;
            // Joiners between nothing: padding too.
            if word.is_empty() || word.chars().all(|c| matches!(c, '\u{200c}' | '\u{200d}')) {
                continue;
            }
            self.break_lines();
            if self.space {
                self.text.push(' ');
                self.html.push(' ');
            }
            self.space = false;
            self.text.push_str(word);
            self.html.push_str(&escape(word));
        }
    }

    fn preformatted(&mut self, text: &str) {
        self.break_lines();
        self.text.push_str(text);
        self.html.push_str(&escape(text));
    }

    /// An element that formats the words in it.
    fn inline(&mut self, tag: &str, element: &Element) {
        // Breaks and spaces belong outside, so that they aren't underlined or lost.
        let before = self.html.len();
        let text_before = self.text.len();
        let owed = (self.text_breaks, self.html_breaks, self.space);
        self.break_lines();
        if self.space {
            self.text.push(' ');
            self.html.push(' ');
            self.space = false;
        }
        let start = self.html.len();
        self.html.push_str(&format!("<{tag}>"));
        let (content, text_content) = (self.html.len(), self.text.len());
        self.nodes(&element.children);
        if self.text.len() == text_content {
            // Nothing in it.
            let later = (self.text_breaks, self.html_breaks, self.space);
            self.html.truncate(before);
            self.text.truncate(text_before);
            self.text_breaks = owed.0.max(later.0);
            self.html_breaks = owed.1.max(later.1);
            self.space = owed.2 || later.2;
            return;
        }
        debug_assert!(content > start);
        let name = tag.split(' ').next().unwrap_or(tag);
        self.html.push_str(&format!("</{name}>"));
        self.formatted = true;
    }

    /// An element that's drawn as a block of its own (`breaks` around it in the text).
    fn block(&mut self, tag: &str, breaks: u8, element: &Element) {
        self.owe(breaks);
        let (before, text_before) = (self.html.len(), self.text.len());
        self.html_breaks = 0;
        self.html.push_str(&format!("<{tag}>"));
        self.nodes(&element.children);
        if self.text.len() == text_before {
            self.html.truncate(before);
            return;
        }
        self.html.push_str(&format!("</{tag}>"));
        self.formatted = true;
        self.owe(breaks);
        self.html_breaks = 0;
    }

    fn element(&mut self, element: &Element) {
        match element.tag.as_str() {
            "br" => {
                self.text_breaks = (self.text_breaks + 1).min(2);
                self.html_breaks = (self.html_breaks + 1).min(2);
                self.space = false;
            }
            "hr" => self.owe(2),
            "img" => self.picture(element),
            "b" | "strong" => self.inline("b", element),
            "i" | "em" => self.inline("i", element),
            "u" | "ins" => self.inline("u", element),
            "s" | "strike" | "del" => self.inline("s", element),
            "code" | "tt" | "kbd" | "samp" if self.pre == 0 => self.inline("code", element),
            "a" => self.link(element),
            "pre" => {
                self.pre += 1;
                self.block("pre", 1, element);
                self.pre -= 1;
            }
            "blockquote" => self.block("blockquote", 1, element),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.block(&element.tag, 2, element),
            "ul" | "ol" => {
                self.lists.push((element.tag == "ol").then_some(0));
                self.block(&element.tag, 1, element);
                self.lists.pop();
            }
            "li" => self.list_item(element),
            "p" => {
                self.owe(paragraph_gap(element));
                self.nodes(&element.children);
                self.owe(paragraph_gap(element));
            }
            "div" | "table" | "tr" | "tbody" | "thead" | "center" | "section" | "article"
            | "header" | "footer" | "main" | "aside" | "address" | "dl" | "dt" | "dd"
            | "figure" | "figcaption" | "caption" | "details" | "summary" => {
                self.owe(1);
                self.nodes(&element.children);
                self.owe(1);
            }
            "td" | "th" => {
                // Cells beside each other: a space between, unless they have lines of their own.
                self.space = true;
                self.nodes(&element.children);
                self.space = true;
            }
            _ => self.nodes(&element.children),
        }
    }

    fn list_item(&mut self, element: &Element) {
        self.owe(1);
        self.html_breaks = 0;
        let marker = match self.lists.last_mut() {
            Some(Some(number)) => {
                *number += 1;
                format!("{number}. ")
            }
            _ => "• ".to_owned(),
        };
        let depth = self.lists.len().saturating_sub(1);
        let (before, text_before) = (self.html.len(), self.text.len());
        let owed = self.text_breaks;
        if !self.text.is_empty() {
            self.break_lines();
        }
        self.text.push_str(&"  ".repeat(depth));
        self.text.push_str(&marker);
        self.html.push_str("<li>");
        self.space = false;
        self.text_breaks = 0;
        let content = self.text.len();
        self.nodes(&element.children);
        if self.text.len() == content {
            self.text.truncate(text_before);
            self.html.truncate(before);
            self.text_breaks = owed;
            return;
        }
        self.html.push_str("</li>");
        self.formatted = true;
        self.owe(1);
        self.html_breaks = 0;
    }

    fn link(&mut self, element: &Element) {
        let target = element.attribute("href").trim();
        let lower = target.to_lowercase();
        let useful = ["http://", "https://", "mailto:", "tel:"]
            .iter()
            .any(|scheme| lower.starts_with(scheme));
        if !useful {
            self.nodes(&element.children);
            return;
        }
        let content = text_of(&element.children);
        let bare = |url: &str| {
            url.trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("mailto:")
                .trim_end_matches('/')
                .to_lowercase()
        };
        if bare(&content) == bare(target) {
            // The app makes these links by itself.
            self.nodes(&element.children);
            return;
        }
        self.inline(&format!("a href=\"{}\"", escape(target)), element);
    }

    fn picture(&mut self, element: &Element) {
        let source = element.attribute("src").trim();
        if let Some(id) = source.strip_prefix("cid:") {
            self.pictures.push(id.trim_matches(['<', '>']).to_owned());
            return;
        }
        let description = element.attribute("alt").trim();
        if !description.is_empty() && self.descriptions.len() < 20 {
            self.descriptions.push(description.to_owned());
        }
    }
}

/// Outlook writes every line as a paragraph without space around it.
fn paragraph_gap(element: &Element) -> u8 {
    let style = element.attribute("style").to_lowercase().replace(' ', "");
    let tight = element.has_class("MsoNormal")
        || element.has_class("MsoPlainText")
        || style.contains("margin:0")
        || style.contains("margin-bottom:0");
    if tight { 1 } else { 2 }
}

/// A whole mail as a page that can't do anything: no scripts, forms or frames, and nothing from
/// anywhere (styles, fonts and media neither), except pictures when `remote`. Not even the names
/// of the servers it links to are looked up. `pictures`: the mail's own, by Content-ID, as data URLs.
/// `dark`: with its colours changed for that. Returns the page and whether it has pictures on the
/// internet.
pub(crate) fn page(
    html: &str,
    pictures: &HashMap<String, String>,
    remote: bool,
    dark: Option<Theme>,
) -> (String, bool) {
    let mut builder = Builder::default();
    builder
        .add_tags([
            "font", "address", "big", "section", "main", "style", "center", "tfoot", "map", "area",
        ])
        .rm_clean_content_tags(["style"])
        .clean_content_tags(HashSet::from([
            "script", "title", "noscript", "template", "svg", "math", "object", "iframe",
        ]))
        .add_generic_attributes([
            "class",
            "id",
            "style",
            "dir",
            "lang",
            "align",
            "valign",
            "width",
            "height",
            "bgcolor",
            "background",
            "border",
            "cellpadding",
            "cellspacing",
            "color",
            "face",
            "size",
            "colspan",
            "rowspan",
            "title",
            "hidden",
        ])
        .add_tag_attributes("img", ["src", "alt", "srcset"])
        .add_tag_attributes("style", ["type", "media"])
        .attribute_filter(move |_, name, value| {
            if let Some(dark) = dark {
                let changed = match name {
                    "style" => Some(dark.declarations(value)),
                    "bgcolor" => dark.attribute(value, Part::Behind),
                    "color" => dark.attribute(value, Part::Text),
                    _ => None,
                };
                if let Some(changed) = changed {
                    return Some(changed.into());
                }
            }
            if name == "media" {
                return Some(dark::schemes(value, dark.is_some()).into());
            }
            // "//example.org/a.png": the same way as the page itself, which has none.
            let is_open = matches!(name, "src" | "srcset" | "background" | "href")
                && value.trim_start().starts_with("//");
            Some(if is_open {
                format!("https:{}", value.trim_start()).into()
            } else {
                value.into()
            })
        })
        .url_schemes(HashSet::from([
            "http", "https", "mailto", "tel", "cid", "data",
        ]))
        .link_rel(Some("noopener noreferrer nofollow"));
    let mut body = dark::styles(&builder.clean(html).to_string(), dark.as_ref());
    for (id, data) in pictures {
        for form in [id.clone(), escape(id), id.replace('@', "%40")] {
            body = body.replace(&format!("cid:{form}"), data);
        }
    }
    let has_remote = has_remote_pictures(&body);
    // What the page may load; this holds whatever the mail's HTML says.
    let pictures = if remote {
        "data: https: http:"
    } else {
        "data:"
    };
    let colors = dark.map_or_else(
        || ":root{color-scheme:light}body{background:#fff;color:#111}".to_owned(),
        |dark| dark.page_style(),
    );
    let page = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src {pictures}; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">\
         <meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <style>{colors}body{{margin:12px;font-family:sans-serif;\
         overflow-wrap:break-word}}img{{max-width:100%;height:auto}}\
         pre{{white-space:pre-wrap}}</style></head><body>{body}</body></html>"
    );
    (page, has_remote)
}

/// Whether a page would load pictures from the internet: as elements, backgrounds or styles.
fn has_remote_pictures(html: &str) -> bool {
    let lower = html.to_lowercase();
    let is_open = |place: &str| place.starts_with("http") || place.starts_with("//");
    ["src=\"", "srcset=\"", "background=\""]
        .iter()
        .any(|name| lower.split(name).skip(1).any(is_open))
        || lower.split("url(").skip(1).any(|place| {
            let place = place.trim_start();
            let bare = ["&quot;", "&#39;", "\"", "'"]
                .iter()
                .find_map(|mark| place.strip_prefix(mark));
            is_open(bare.unwrap_or(place).trim_start())
        })
}

/// A plain-text mail as a page.
pub(crate) fn text_page(text: &str, dark: Option<Theme>) -> String {
    page(
        &format!("<pre>{}</pre>", escape(text)),
        &HashMap::new(),
        false,
        dark,
    )
    .0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        shown(html, false).text
    }

    #[test]
    fn writes_paragraphs_lines_and_lists() {
        let mail = "<div>Hello <b>Asha</b>,</div><div><br></div><div>two   spaces</div>\
                    <p>A paragraph</p><ul><li>milk</li><li>bread</li></ul><ol><li>one<li>two</ol>";
        assert_eq!(
            text(mail),
            "Hello Asha,\n\ntwo spaces\n\nA paragraph\n\n• milk\n• bread\n1. one\n2. two"
        );
        let html = shown(mail, false).html.unwrap();
        assert!(html.contains("<b>Asha</b>,"), "{html}");
        assert!(
            html.contains("<ul><li>milk</li><li>bread</li></ul>"),
            "{html}"
        );
    }

    #[test]
    fn a_page_can_be_dark() {
        let theme = Theme::new(estuary_base::api::email::EmailColors {
            background: 0x1c_11_0b,
            text: 0xf4_de_d4,
            link: 0xff_b5_95,
        });
        let mail = "<style>.box{background:#fff}</style><table bgcolor=\"#FFFFFF\"><tr>\
                    <td style=\"color:black;padding:4px\" class=\"box\"><font color=\"black\">Hi</font>\
                    <img src=\"https://a.example/white.png\"></td></tr></table>";
        let (page, has_pictures) = page(mail, &HashMap::new(), true, Some(theme));
        assert!(has_pictures);
        for part in [
            ":root{color-scheme:dark}body{background:#1c110b;color:#f4ded4}a{color:#ffb595}",
            "<style>.box{background:#1c110b}</style>",
            "<table bgcolor=\"#1c110b\">",
            "style=\"color:#f4ded4;padding:4px\"",
            "<font color=\"#f4ded4\">",
            "src=\"https://a.example/white.png\"",
            "default-src 'none'",
        ] {
            assert!(page.contains(part), "{part}: {page}");
        }
        assert!(text_page("Hi", Some(theme)).contains("background:#1c110b"));
        assert!(text_page("Hi", None).contains("background:#fff"));
    }

    #[test]
    fn mail_without_formatting_has_no_html() {
        let mail = shown("<div dir=\"ltr\">Just text &amp; more</div>", false);
        assert_eq!(mail.text, "Just text & more");
        assert_eq!(mail.html, None);
    }

    #[test]
    fn nothing_harmful_gets_through() {
        let mail = "<script>alert(1)</script><style>b{}</style><title>T</title>\
                    <img src=x onerror=alert(1)><a href=\"javascript:alert(1)\">click</a>\
                    <iframe src=\"https://evil\"></iframe><b onclick=\"x()\">bold</b>\
                    <form action=\"https://evil\"><input name=p></form>";
        let seen = shown(mail, false);
        assert_eq!(seen.text, "clickbold");
        assert_eq!(seen.html.as_deref(), Some("click<b>bold</b>"));
        let (page, _) = page(mail, &HashMap::new(), true, None);
        for bad in [
            "<script",
            "onerror",
            "javascript:",
            "<iframe",
            "onclick",
            "<form",
            "<input",
        ] {
            assert!(!page.contains(bad), "{bad}: {page}");
        }
        assert!(page.contains("default-src 'none'"));
    }

    #[test]
    fn links_keep_their_target_unless_they_show_it() {
        let seen = shown(
            "<a href=\"https://example.org/a?b=1&amp;c=2\">the plan</a> \
             <a href=\"https://example.org/\">example.org</a>",
            false,
        );
        assert_eq!(seen.text, "the plan example.org");
        assert_eq!(
            seen.html.as_deref(),
            Some("<a href=\"https://example.org/a?b=1&amp;c=2\">the plan</a> example.org")
        );
    }

    #[test]
    fn cuts_quotes_of_the_usual_apps() {
        for quote in [
            "<div class=\"gmail_quote gmail_quote_container\"><div class=\"gmail_attr\">On Mon, Asha wrote:<br></div><blockquote>Lunch?</blockquote></div>",
            "<div class=\"moz-cite-prefix\">On 3.11.26, Asha wrote:</div><blockquote type=\"cite\" cite=\"mid:x\">Lunch?</blockquote>",
            "<div><blockquote type=\"cite\"><div>On 3 Nov, Asha wrote:</div>Lunch?</blockquote></div>",
            "<div id=\"appendonsend\"></div><hr><div id=\"divRplyFwdMsg\"><b>From:</b> Asha<br></div><div>Lunch?</div>",
            "<div style=\"border-top:solid 1pt\"><p class=\"MsoNormal\"><b>From:</b> Asha Rao<br><b>Sent:</b> Monday<br><b>To:</b> Ravi<br><b>Subject:</b> Lunch</p></div><p class=\"MsoNormal\">Lunch?</p>",
            "<div class=\"yahoo_quoted\">On Monday, Asha wrote: Lunch?</div>",
            "<div class=\"protonmail_quote\">On Monday, Asha wrote: Lunch?</div>",
            "<br>On 3 Nov 2026, Asha wrote:<br>&gt; Lunch?<br>",
        ] {
            let mail = shown(&format!("<div>Yes!</div>{quote}"), false);
            assert_eq!(mail.text, "Yes!", "{quote}");
            assert!(mail.had_quote, "{quote}");
        }
    }

    #[test]
    fn keeps_quotes_answered_one_by_one() {
        let mail = shown(
            "<blockquote type=\"cite\">When?</blockquote><p>At one.</p>\
             <blockquote type=\"cite\">Where?</blockquote><p>Here.</p>\
             <blockquote type=\"cite\">Bye</blockquote>",
            false,
        );
        assert_eq!(mail.text, "When?\n\nAt one.\n\nWhere?\n\nHere.");
        assert!(mail.had_quote);
    }

    #[test]
    fn a_forward_is_shown_whole() {
        let mail = "FYI<div class=\"gmail_quote\">---------- Forwarded message<br>The plan</div>";
        assert_eq!(
            shown(mail, true).text,
            "FYI\n---------- Forwarded message\nThe plan"
        );
        // With nothing of its own, too.
        assert_eq!(text("<div class=\"gmail_quote\">Lunch?</div>"), "Lunch?");
    }

    #[test]
    fn signatures_and_hidden_text_go() {
        assert_eq!(
            text(
                "<div style=\"display: none; max-height: 0\">Preview&#847;&zwnj;&nbsp;</div>Hi\
                 <div class=\"gmail_signature\">Asha, CEO <img src=\"cid:logo\"></div>"
            ),
            "Hi"
        );
        assert!(
            shown(
                "Hi<div id=\"Signature\"><img src=\"cid:logo\"></div>",
                false
            )
            .pictures
            .is_empty()
        );
    }

    #[test]
    fn finds_the_mails_own_pictures() {
        let mail = shown("Look: <img src=\"cid:pic1@example\">", false);
        assert_eq!(mail.pictures, ["pic1@example"]);
        assert_eq!(mail.text, "Look:");
    }

    #[test]
    fn knows_a_newsletter_by_its_layout() {
        let cell =
            "<table><tr><td><img src=\"https://x.example/a.png\" alt=\"Sale\"></td></tr></table>";
        let mail = shown(&cell.repeat(4), false);
        assert!(mail.is_designed);
        assert_eq!(mail.text, "Sale\nSale\nSale\nSale");
        assert!(!shown("<table><tr><td>a</td><td>b</td></tr></table>", false).is_designed);
        assert_eq!(
            text("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>"),
            "a b\nc"
        );
    }

    /// Newsletter tools give every column no text size, and the text in it one again.
    #[test]
    fn text_without_a_size_goes_but_not_what_has_one_again() {
        let section = |text: &str| {
            format!(
                "<div class=\"mj-column\" style=\"font-size:0px;text-align:left\"><table><tr>\
                 <td style=\"font-size: 0px; padding: 10px\">gap<div style=\"font-family:Arial;\
                 font-size:13px;line-height:1\">{text}</div></td></tr></table></div>"
            )
        };
        assert_eq!(
            text(&format!(
                "{}{}",
                section("Your order"),
                section("is on its way.")
            )),
            "Your order\nis on its way."
        );
        for (style, is_seen) in [
            ("font-size:0", false),
            ("font-size:0px !important", false),
            ("font:0/0 a", false),
            ("font:italic 700 0px/1 Arial", false),
            ("font:700 13px/20px Arial", true),
            ("font-size:.8em", true),
            ("font-size:small", true),
            ("font-size:0;font-size:12pt", true),
        ] {
            let mail = format!("Hi<p style=\"{style}\">there</p>");
            assert_eq!(text(&mail).contains("there"), is_seen, "{style}");
        }
        // A part of nothing is nothing.
        let mail = "Hi<p style=\"font-size:0\"><b style=\"font-size:1.5em\">there</b></p>";
        assert_eq!(text(mail), "Hi");
    }

    #[test]
    fn something_hidden_is_better_than_nothing() {
        assert_eq!(
            text("<div style=\"display:none\">Your code is 1234</div>"),
            "Your code is 1234"
        );
        let picture = shown("<img src=\"https://x.example/a.png\">", false);
        assert!(picture.text.is_empty() && picture.is_designed);
    }

    #[test]
    fn knows_a_reaction_from_outlook() {
        let mail = |start: &str| {
            format!("<div>{start} reacted to your message:<br><hr><b>From:</b> Me<br>Lunch?</div>")
        };
        let picture = "<img alt=\"like\" src=\"https://res.cdn.office.net/like.png\">";
        assert_eq!(
            outlook_reaction(&mail(&format!("{picture} Asha Rao"))),
            Some("👍")
        );
        assert_eq!(
            outlook_reaction(&mail("<img alt=\"🎉\"> <b>Asha</b>")),
            Some("🎉")
        );
        // Answered, or only said.
        for start in [
            format!("Thanks! {picture} Asha"),
            "Asha".to_owned(),
            "<img alt=\"logo\"> Asha".to_owned(),
            format!("{picture} On Monday, Asha wrote: Ravi"),
        ] {
            assert_eq!(outlook_reaction(&mail(&start)), None, "{start}");
        }
    }

    /// Whatever a mail tries: its page has nothing that loads by itself.
    #[test]
    fn nothing_is_loaded_from_anywhere() {
        let mail = "<html><head><base href=\"https://a.example/\">\
            <meta http-equiv=\"refresh\" content=\"0;url=https://b.example/\">\
            <link rel=\"stylesheet\" href=\"https://c.example/a.css\">\
            <link rel=\"dns-prefetch\" href=\"https://d.example/\"></head>\
            <body><iframe src=\"https://e.example/\"></iframe>\
            <video src=\"https://f.example/a.mp4\" poster=\"https://g.example/a.png\"></video>\
            <audio src=\"https://h.example/a.mp3\"></audio>\
            <object data=\"https://i.example/a\"></object><embed src=\"https://j.example/a\">\
            <svg><image href=\"https://k.example/a.png\"/></svg>\
            <input type=\"image\" src=\"https://l.example/a.png\">\
            <script src=\"https://m.example/a.js\"></script>\
            <a href=\"https://link.example/\" ping=\"https://n.example/\">Hi</a>\
            <p onclick=\"fetch('https://o.example/')\">there</p></body></html>";
        for remote in [false, true] {
            let (page, has_pictures) = page(mail, &HashMap::new(), remote, None);
            assert!(!has_pictures);
            let mut servers: Vec<&str> = page
                .split("https://")
                .skip(1)
                .filter_map(|after| after.split(['/', '"']).next())
                .collect();
            servers.dedup();
            assert_eq!(servers, ["link.example"], "{page}");
            for start in [
                "default-src 'none';",
                "x-dns-prefetch-control\" content=\"off",
            ] {
                assert!(page.contains(start), "{start}");
            }
        }
        // Styles can name them, but the policy above lets nothing but pictures through.
        let styled = "<style>@import 'https://a.example/a.css'; @font-face { font-family: a; \
            src: url( https://b.example/a.woff ) }</style><p>Hi</p>";
        let (page, _) = page(styled, &HashMap::new(), false, None);
        assert!(page.contains("style-src 'unsafe-inline';") && !page.contains("font-src"));
    }

    #[test]
    fn pictures_from_the_internet_wait() {
        let own = HashMap::from([("a@x".to_owned(), "data:image/png;base64,AA".to_owned())]);
        let mail = "<img src=\"cid:a@x\"><img src=\"https://track.example/p.gif\">";
        let (blocked, remote) = page(mail, &own, false, None);
        assert!(remote);
        assert!(blocked.contains("img-src data:;"));
        assert!(blocked.contains("src=\"data:image/png;base64,AA\""));
        assert!(
            page(mail, &own, true, None)
                .0
                .contains("img-src data: https: http:;")
        );
        assert!(!page("<img src=\"cid:a@x\">", &own, false, None).1);
        for mail in [
            "<img src=\"//track.example/p.gif\">",
            "<img srcset=\"https://track.example/p.gif 2x\">",
            "<td background=\"http://track.example/p.gif\">a</td>",
            "<p style=\"background: url( '//track.example/p.gif' )\">a</p>",
            "<style>p { background: url(\"https://track.example/p.gif\") }</style><p>a</p>",
        ] {
            let mail = format!("<table><tr>{mail}</tr></table>");
            assert!(page(&mail, &own, false, None).1, "{mail}");
        }
    }
}
