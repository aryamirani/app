//! Mails on dark paper. Nearly all are designed for white, so their colours are changed one by
//! one: what's behind the text gets dark (white becomes the app's own background), the text
//! light, and colours keep their hue. Inverting the page instead would do that to its pictures
//! too. Nothing but colours changes, so a mail's page stays as harmless as it was.
//!
//! A mail's own styles for dark screens are used if it has any (`prefers-color-scheme`), whatever
//! the system's setting: the app's theme can be another one.

use estuary_base::api::email::EmailColors;

/// Lightness from which text is light enough for dark paper.
const LIGHT_TEXT: f32 = 0.7;
/// The most lightness of what's behind text: grey, and coloured (buttons, banners).
const GREY_BEHIND: f32 = 0.45;
const COLOR_BEHIND: f32 = 0.55;

/// What a colour is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Behind,
    Text,
    Line,
}

/// A colour by lightness (0 to 1) and two axes of hue, alike to the eye at equal distances (`OKLab`).
#[derive(Debug, Clone, Copy)]
struct Lab {
    l: f32,
    a: f32,
    b: f32,
}

impl Lab {
    fn of(rgb: [u8; 3]) -> Self {
        let [r, g, b] = rgb.map(|part| {
            let part = f32::from(part) / 255.0;
            if part <= 0.04045 {
                part / 12.92
            } else {
                ((part + 0.055) / 1.055).powf(2.4)
            }
        });
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Self {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    fn linear(self) -> [f32; 3] {
        let l = (self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b).powi(3);
        let m = (self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b).powi(3);
        let s = (self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    /// The nearest colour a screen can show with this lightness and hue: paler if need be.
    fn rgb(self) -> [u8; 3] {
        let at = |strength: f32| {
            Self {
                a: self.a * strength,
                b: self.b * strength,
                ..self
            }
            .linear()
        };
        let fits = |rgb: &[f32; 3]| rgb.iter().all(|part| (-0.001..=1.001).contains(part));
        let mut shown = at(1.0);
        if !fits(&shown) {
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..12 {
                let middle = f32::midpoint(low, high);
                if fits(&at(middle)) {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            shown = at(low);
        }
        shown.map(|part| {
            let part = part.clamp(0.0, 1.0);
            let part = if part <= 0.003_130_8 {
                part * 12.92
            } else {
                1.055 * part.powf(1.0 / 2.4) - 0.055
            };
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let part = (part * 255.0).round() as u8;
            part
        })
    }

    /// How coloured it is: 0 for greys, 1 from a clear colour on.
    fn colored(self) -> f32 {
        let strength = ((self.a.hypot(self.b) - 0.05) / 0.07).clamp(0.0, 1.0);
        strength * strength * (3.0 - 2.0 * strength)
    }
}

fn between(from: f32, to: f32, how_far: f32) -> f32 {
    from + (to - from) * how_far
}

/// The app's colours, which a mail's are fitted to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Theme {
    paper: Lab,
    ink: Lab,
    colors: EmailColors,
}

impl Theme {
    pub(crate) fn new(colors: EmailColors) -> Self {
        Self {
            paper: Lab::of(bytes(colors.background)),
            ink: Lab::of(bytes(colors.text)),
            colors,
        }
    }

    /// The page's own style, before the mail's.
    pub(crate) fn page_style(&self) -> String {
        let [paper, ink, link] =
            [self.colors.background, self.colors.text, self.colors.link].map(|c| c & 0xff_ff_ff);
        format!(
            ":root{{color-scheme:dark}}body{{background:#{paper:06x};color:#{ink:06x}}}a{{color:#{link:06x}}}"
        )
    }

    fn behind(&self, color: Lab) -> Lab {
        let colored = color.colored();
        if color.l <= 0.5 {
            return Lab {
                l: color.l.min(between(GREY_BEHIND, COLOR_BEHIND, colored)),
                ..color
            };
        }
        // White is the paper; the darker a grey was, the more it stands out from it.
        let from_white = (1.0 - color.l) / 0.5;
        let grey = between(self.paper.l, GREY_BEHIND, from_white);
        let tint = (1.0 - colored) * (1.0 - from_white);
        Lab {
            l: between(grey, color.l.min(COLOR_BEHIND), colored),
            a: color.a + self.paper.a * tint,
            b: color.b + self.paper.b * tint,
        }
    }

    fn text(&self, color: Lab) -> Lab {
        if color.l >= LIGHT_TEXT {
            return color;
        }
        // Black is the app's text, and nearly black nearly so; what was paler stays paler.
        let from_black = (color.l / LIGHT_TEXT).powi(2);
        let tint = (1.0 - color.colored()) * (1.0 - from_black);
        Lab {
            l: between(self.ink.l.max(LIGHT_TEXT), LIGHT_TEXT, from_black),
            a: color.a + self.ink.a * tint,
            b: color.b + self.ink.b * tint,
        }
    }

    fn line(&self, color: Lab) -> Lab {
        let colored = color.colored();
        // White lines are gaps.
        if color.l > 0.97 && colored == 0.0 {
            return self.behind(color);
        }
        let grey = if color.l > 0.5 {
            self.behind(color).l + 0.08
        } else {
            between(0.62, GREY_BEHIND, color.l / 0.5)
        };
        Lab {
            l: between(grey, color.l.clamp(0.45, 0.75), colored),
            ..color
        }
    }

    fn fit(&self, rgb: [u8; 3], part: Part) -> [u8; 3] {
        let color = Lab::of(rgb);
        match part {
            Part::Behind => self.behind(color),
            Part::Text => self.text(color),
            Part::Line => self.line(color),
        }
        .rgb()
    }

    /// An attribute that is a colour (`bgcolor`, `color`), as old mails have them: also without
    /// the "#".
    pub(crate) fn attribute(&self, value: &str, part: Part) -> Option<String> {
        let value = value.trim();
        let color = hex(value.strip_prefix('#').unwrap_or(value)).or_else(|| named(value))?;
        Some(self.write(color, part))
    }

    fn write(&self, (rgb, alpha): Color, part: Part) -> String {
        let [r, g, b] = self.fit(rgb, part);
        if alpha >= 1.0 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("rgba({r},{g},{b},{alpha})")
        }
    }

    /// The declarations of a `style` attribute.
    pub(crate) fn declarations(&self, css: &str) -> String {
        let mut out = String::with_capacity(css.len() + 16);
        let mut scan = Scan::new(css);
        while let Some((text, end)) = scan.next(b";") {
            self.declaration(text, &mut out);
            out.extend(end);
        }
        out
    }

    /// A `<style>`'s text.
    fn sheet(&self, css: &str) -> String {
        let mut out = String::with_capacity(css.len() + css.len() / 16);
        let mut scan = Scan::new(css);
        while let Some((text, end)) = scan.next(b";{}") {
            if end == Some('{') {
                // Who the styles are for.
                out.push_str(text);
            } else {
                self.declaration(text, &mut out);
            }
            out.extend(end);
        }
        out
    }

    fn declaration(&self, text: &str, out: &mut String) {
        let part = text.split_once(':').and_then(|(name, value)| {
            let bare = name.rsplit("*/").next().unwrap_or(name).trim();
            Some((name, value, part_of(&bare.to_ascii_lowercase())?))
        });
        match part {
            Some((name, value, part)) => {
                out.push_str(name);
                out.push(':');
                self.value(value, part, out);
            }
            None => out.push_str(text),
        }
    }

    /// Copies a value with its colours changed.
    fn value(&self, value: &str, part: Part, out: &mut String) {
        let mut rest = value;
        while let Some(first) = rest.chars().next() {
            let word = rest
                .find(|c: char| {
                    !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '#' | '%' | '.'))
                })
                .unwrap_or(rest.len());
            if word == 0 {
                // A string, or whatever stands between the words.
                let length = match first {
                    '"' | '\'' => string_end(rest),
                    _ => first.len_utf8(),
                };
                out.push_str(&rest[..length]);
                rest = &rest[length..];
                continue;
            }
            let (name, after) = rest.split_at(word);
            let lower = name.to_ascii_lowercase();
            if after.starts_with('(') {
                // Without its closing bracket: to the end.
                let inner = after.find(')').unwrap_or(after.len());
                let end = after.len().min(inner + 1);
                let is_color = matches!(lower.as_str(), "rgb" | "rgba" | "hsl" | "hsla");
                if is_color || lower == "url" {
                    match function(&lower, &after[1..inner]).filter(|_| is_color) {
                        Some(color) => out.push_str(&self.write(color, part)),
                        None => out.push_str(&rest[..word + end]),
                    }
                    rest = &rest[word + end..];
                } else {
                    // A gradient, say: its colours are in the brackets.
                    out.push_str(&rest[..=word]);
                    rest = &rest[word + 1..];
                }
                continue;
            }
            let color = match name.strip_prefix('#') {
                Some(digits) => hex(digits),
                None => named(&lower),
            };
            match color {
                Some(color) => out.push_str(&self.write(color, part)),
                None => out.push_str(name),
            }
            rest = after;
        }
    }
}

/// The `<style>`s in a page's cleaned HTML: for the app's theme rather than the system's, and
/// dark if there's a `theme` for that.
pub(crate) fn styles(html: &str, theme: Option<&Theme>) -> String {
    const START: &str = "<style";
    const END: &str = "</style>";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find(START) {
        let Some(open) = rest[start..].find('>').map(|at| start + at + 1) else {
            break;
        };
        let end = rest[open..].find(END).map_or(rest.len(), |at| open + at);
        out.push_str(&rest[..open]);
        let css = schemes(&rest[open..end], theme.is_some());
        match theme {
            Some(theme) => out.push_str(&theme.sheet(&css)),
            None => out.push_str(&css),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Styles for dark or light screens always count or never do, as the app's theme says.
pub(crate) fn schemes(css: &str, dark: bool) -> String {
    const FEATURE: &str = "prefers-color-scheme";
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut done = 0;
    for (at, _) in lower.match_indices(FEATURE) {
        let after = &lower[at + FEATURE.len()..];
        let Some(value) = after.trim_start().strip_prefix(':').map(str::trim_start) else {
            continue;
        };
        let Some(named) = ["dark", "light"]
            .iter()
            .find(|name| value.starts_with(**name))
        else {
            continue;
        };
        out.push_str(&css[done..at]);
        out.push_str(if (*named == "dark") == dark {
            "min-width:0"
        } else {
            "max-width:0"
        });
        done = css.len() - value.len() + named.len();
    }
    out.push_str(&css[done..]);
    out
}

/// What a property's colours are for; `None` if it has none, or none that matter.
fn part_of(property: &str) -> Option<Part> {
    match property {
        "color" | "-webkit-text-fill-color" | "text-decoration" | "text-decoration-color" => {
            Some(Part::Text)
        }
        "box-shadow" | "text-shadow" => Some(Part::Behind),
        _ if property.starts_with("background") => Some(Part::Behind),
        _ if property.starts_with("border") || property.starts_with("outline") => Some(Part::Line),
        _ => None,
    }
}

/// Goes through CSS from one mark to the next, past those in strings, comments and brackets (the
/// ";" of a data URL).
struct Scan<'a> {
    left: &'a str,
    /// A bracket was never closed: from there on they don't count.
    broken: bool,
}

impl<'a> Scan<'a> {
    fn new(css: &'a str) -> Self {
        Self {
            left: css,
            broken: false,
        }
    }

    /// The text up to the next of `marks`, and that mark (none at the end).
    fn next(&mut self, marks: &[u8]) -> Option<(&'a str, Option<char>)> {
        if self.left.is_empty() {
            return None;
        }
        let end = self.find(marks);
        let (text, rest) = self.left.split_at(end);
        self.left = rest.get(1..).unwrap_or_default();
        Some((text, rest.chars().next()))
    }

    fn find(&mut self, marks: &[u8]) -> usize {
        let css = self.left;
        let bytes = css.as_bytes();
        let (mut at, mut depth) = (0, 0_usize);
        while at < bytes.len() {
            match bytes[at] {
                b'"' | b'\'' => {
                    at += string_end(&css[at..]);
                    continue;
                }
                b'/' if bytes.get(at + 1) == Some(&b'*') => {
                    at = css[at + 2..]
                        .find("*/")
                        .map_or(bytes.len(), |end| at + 2 + end + 2);
                    continue;
                }
                b'(' if !self.broken => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                byte if depth == 0 && marks.contains(&byte) => return at,
                _ => {}
            }
            at += 1;
        }
        if depth > 0 {
            self.broken = true;
            return self.find(marks);
        }
        bytes.len()
    }
}

/// The length of the string `css` starts with, quotes included. A line's end ends it too.
fn string_end(css: &str) -> usize {
    let bytes = css.as_bytes();
    let mut at = 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'\n' => return at,
            byte if byte == bytes[0] => return at + 1,
            _ => at += 1,
        }
    }
    // (Not in the middle of a letter after a last "\".)
    css.len()
}

/// Red, green and blue, and how solid it is (0 to 1).
type Color = ([u8; 3], f32);

fn bytes(color: u32) -> [u8; 3] {
    let [_, r, g, b] = color.to_be_bytes();
    [r, g, b]
}

fn hex(digits: &str) -> Option<Color> {
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(digits, 16).ok()?;
    let doubled = |shift: u32| ((number >> shift) & 0xf) * 0x11;
    let of = |rgb: u32, alpha: u32| {
        #[expect(clippy::cast_precision_loss)]
        let alpha = (alpha as f32 / 2.55).round() / 100.0;
        (bytes(rgb), alpha)
    };
    match digits.len() {
        3 => Some(of(doubled(8) << 16 | doubled(4) << 8 | doubled(0), 255)),
        4 => Some(of(
            doubled(12) << 16 | doubled(8) << 8 | doubled(4),
            doubled(0),
        )),
        6 => Some(of(number, 255)),
        8 => Some(of(number >> 8, number & 0xff)),
        _ => None,
    }
}

/// `rgb()` or `hsl()`, in the old form with commas or the new one without.
fn function(name: &str, arguments: &str) -> Option<Color> {
    let mut parts = arguments
        .split([',', '/', ' '])
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let mut number = |whole: f32| -> Option<f32> {
        let part = parts.next()?;
        match part.strip_suffix('%') {
            Some(share) => Some(share.parse::<f32>().ok()? / 100.0 * whole),
            None => part.trim_end_matches("deg").parse().ok(),
        }
    };
    let rgb = if name.starts_with("rgb") {
        [number(255.0)?, number(255.0)?, number(255.0)?]
    } else {
        let (hue, saturation, light) = (number(360.0)?, number(1.0)?, number(1.0)?);
        let strength = saturation.clamp(0.0, 1.0) * light.min(1.0 - light).max(0.0);
        [0.0, 8.0, 4.0].map(|offset| {
            let at = (offset + hue / 30.0).rem_euclid(12.0);
            255.0 * (light - strength * (at - 3.0).min(9.0 - at).clamp(-1.0, 1.0))
        })
    };
    let alpha = number(1.0).unwrap_or(1.0).clamp(0.0, 1.0);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rgb = rgb.map(|part| part.clamp(0.0, 255.0).round() as u8);
    Some((rgb, alpha))
}

/// The colours CSS has names for. Others that aren't colours of their own (`transparent`,
/// `inherit`, `windowtext`) fit any page.
fn named(name: &str) -> Option<Color> {
    let lower = name.to_ascii_lowercase();
    NAMES
        .binary_search_by(|(known, _)| (*known).cmp(&lower))
        .ok()
        .map(|at| (bytes(NAMES[at].1), 1.0))
}

#[rustfmt::skip]
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: u32 = 0x1c_11_0b;
    const INK: u32 = 0xf4_de_d4;

    fn theme() -> Theme {
        Theme::new(EmailColors {
            background: PAPER,
            text: INK,
            link: 0xff_b5_95,
        })
    }

    /// How well one is read on the other: 4.5 is good, 3 enough for big letters (WCAG).
    fn contrast(one: [u8; 3], other: [u8; 3]) -> f32 {
        let light = |rgb: [u8; 3]| {
            let [r, g, b] = rgb.map(|part| {
                let part = f32::from(part) / 255.0;
                if part <= 0.04045 {
                    part / 12.92
                } else {
                    ((part + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (one, other) = (light(one), light(other));
        one.max(other) / one.min(other)
    }

    #[test]
    fn colors_survive_the_way_there_and_back() {
        for color in [
            0, 0xff_ff_ff, 0x12_34_56, 0xff_66_00, 0x00_00_ff, INK, PAPER,
        ] {
            assert_eq!(Lab::of(bytes(color)).rgb(), bytes(color), "{color:06x}");
        }
        assert!(NAMES.is_sorted_by_key(|(name, _)| *name));
        assert_eq!(NAMES.len(), 148);
    }

    #[test]
    fn colors_cut_short_are_left_alone() {
        for css in [
            "color:rgb(\u{e9}",
            "color:rgb(",
            "color:url(\u{e9}",
            "color:#",
            "color:\u{e9}",
        ] {
            assert_eq!(theme().declarations(css), css);
        }
    }

    #[test]
    fn white_paper_becomes_the_apps() {
        let theme = theme();
        assert_eq!(theme.fit([255; 3], Part::Behind), bytes(PAPER));
        assert_eq!(theme.fit([0; 3], Part::Text), bytes(INK));
        // Dark designs stay as they are, and light text on them.
        assert_eq!(theme.fit([18; 3], Part::Behind), [18; 3]);
        assert_eq!(theme.fit([255; 3], Part::Text), [255; 3]);
        // A box on white still stands out.
        let grey = Lab::of(theme.fit([0xee; 3], Part::Behind)).l;
        assert!(grey > theme.paper.l + 0.02 && grey < 0.3, "{grey}");
    }

    #[test]
    fn what_was_readable_still_is() {
        let theme = theme();
        for (text, behind, least) in [
            (0x00_00_00, 0xff_ff_ff, 7.0),
            (0x33_33_33, 0xf4_f4_f4, 7.0),
            (0x66_66_66, 0xff_ff_ff, 4.5),
            (0x99_99_99, 0xff_ff_ff, 4.5),
            (0x00_00_ee, 0xff_ff_ff, 4.5),
            (0xcc_00_00, 0xff_ff_ff, 4.5),
            (0x85_64_04, 0xff_f3_cd, 4.5),
            (0x15_57_24, 0xd4_ed_da, 4.5),
            (0xff_ff_ff, 0x1a_73_e8, 4.0),
            (0xff_ff_ff, 0xff_66_00, 4.0),
            (0x22_22_22, 0xff_d6_00, 3.0),
            (0x00_00_00, 0x00_ff_00, 3.0),
            (0xff_ff_ff, 0x00_00_00, 7.0),
            (0x00_00_00, 0x80_80_80, 4.5),
        ] {
            let shown = contrast(
                theme.fit(bytes(text), Part::Text),
                theme.fit(bytes(behind), Part::Behind),
            );
            assert!(shown >= least, "{text:06x} on {behind:06x}: {shown}");
        }
    }

    #[test]
    fn hues_stay() {
        let theme = theme();
        let [r, g, b] = theme.fit([0xff, 0x66, 0x00], Part::Behind);
        assert!(r > g && g > b, "{r} {g} {b}");
        let [r, g, b] = theme.fit([0, 0, 0xee], Part::Text);
        assert!(b > r && b > g && b > 200, "{r} {g} {b}");
    }

    #[test]
    fn only_colors_change_in_styles() {
        let theme = theme();
        let paper = "#1c110b";
        let ink = "#f4ded4";
        for (from, to) in [
            (
                "color:#000; background : WHITE !important;font-family:'White',black",
                format!("color:{ink}; background : {paper} !important;font-family:'White',black"),
            ),
            (
                "background:url(\"data:image/png;base64,white/red\") #fff no-repeat",
                format!("background:url(\"data:image/png;base64,white/red\") {paper} no-repeat"),
            ),
            (
                "background-image:linear-gradient(90deg, #ffffff 0%, rgb(255, 255, 255) 100%)",
                format!("background-image:linear-gradient(90deg, {paper} 0%, {paper} 100%)"),
            ),
            (
                "color:rgba(0,0,0,.5);color:hsl(0 0% 0% / 50%)",
                "color:rgba(244,222,212,0.5);color:rgba(244,222,212,0.5)".to_owned(),
            ),
            (
                "color:inherit;background:transparent;color:var(--black);width:10px",
                "color:inherit;background:transparent;color:var(--black);width:10px".to_owned(),
            ),
            ("/* a;b */color:black", format!("/* a;b */color:{ink}")),
            (
                "border:10px solid #fff",
                format!("border:10px solid {paper}"),
            ),
        ] {
            assert_eq!(theme.declarations(from), to);
        }
        assert_eq!(theme.attribute("FFFFFF", Part::Behind).unwrap(), paper);
        assert_eq!(theme.attribute(" black ", Part::Text).unwrap(), ink);
        assert_eq!(theme.attribute("chucknorris", Part::Text), None);
    }

    #[test]
    fn sheets_keep_their_selectors() {
        let html = "<style media=\"all\">a:hover, .black{color:black}\n\
                    @media (max-width: 600px){.white{background:white}}</style><p>color: black</p>";
        assert_eq!(
            styles(html, Some(&theme())),
            "<style media=\"all\">a:hover, .black{color:#f4ded4}\n\
             @media (max-width: 600px){.white{background:#1c110b}}</style><p>color: black</p>"
        );
        assert_eq!(styles(html, None), html);
    }

    #[test]
    fn a_mails_own_dark_styles_follow_the_app() {
        let css = "@media (prefers-color-scheme: dark){p{color:#fff}}\
                   @media screen and (Prefers-Color-Scheme:light){p{color:#000}}";
        assert_eq!(
            schemes(css, true),
            "@media (min-width:0){p{color:#fff}}@media screen and (max-width:0){p{color:#000}}"
        );
        assert_eq!(
            schemes(css, false),
            "@media (max-width:0){p{color:#fff}}@media screen and (min-width:0){p{color:#000}}"
        );
    }

    #[test]
    fn broken_css_is_no_trouble() {
        let theme = theme();
        for css in [
            "",
            ";",
            "(",
            ")",
            "color",
            "color:",
            "color:#",
            "color:#12",
            "color:rgb(",
            "color:rgb()",
            "background:url(",
            "a{",
            "}",
            "\"",
            "'\\",
            "/*",
            "color:'\\é",
            "color:é;x:ü(;color:black",
        ] {
            theme.declarations(css);
            styles(&format!("<style>{css}</style>"), Some(&theme));
        }
        // Brackets that never close don't make it slow.
        let started = std::time::Instant::now();
        let long = "(;{".repeat(200_000);
        assert_eq!(
            styles(&format!("<style>{long}</style>"), Some(&theme)).len(),
            long.len() + 15
        );
        assert!(started.elapsed().as_secs() < 5);
    }
}
