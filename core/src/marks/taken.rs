//! What comes from elsewhere as a text to go on writing in: a piece of a page that was pasted, and the drafts other
//! programs left. A text holds less than a page, and what it has no way to say falls away.

use super::{Dress, Frame, Line, List, Look, OBJECT, Picture, Run, Side, Text, is_address, page, strip};
use crate::html;
use crate::model::Color;
use crate::readable::{Tree, pixels};

/// Words with their looks, links, lists, quotes and the pictures of the message itself, out of HTML.
pub fn from_html(html: &str) -> String {
    Taker::take(&Tree::parse(&html::clean(html).html), None)
}

/// The same for a message that is written on: its own words, and the HTML of what it quotes under them.
pub fn from_draft(html: &str) -> (String, Option<String>) {
    let tree = Tree::parse(&html::clean(html).html);
    let quote = tree.quote();
    let mut own = Taker::take(&tree, quote);
    if quote.is_some() {
        own.truncate(own.trim_end().len());
    }
    (own, quote.map(|start| tree.html(start)))
}

/// Words that were typed without looks. Lines behind a `>` are quotes, and items those that begin like one.
pub fn from_plain(words: &str) -> String {
    let mut text = Text::plain(words);
    // How far the items around the last line stand from the edge, and the numbers they have.
    let mut open: Vec<(usize, Option<u32>)> = Vec::new();
    let mut depth = 0;
    for line in &mut text.lines {
        let words = line.words();
        let (quote, rest) = html::quote_level(&words);
        if std::mem::replace(&mut depth, quote) != quote {
            open.clear();
        }
        line.frame.quote = quote.min(usize::from(super::DEEPEST)) as u8;
        let begun = rest.trim_start_matches(' ');
        let spaces = rest.len() - begun.len();
        open.truncate(open.partition_point(|(own, _)| *own <= spaces));
        let last = open.last().copied().filter(|(own, _)| *own == spaces);
        let item = match ["- ", "* ", "• "].into_iter().find(|sign| begun.starts_with(sign)) {
            Some(sign) => Some((None, sign.len())),
            // Only what counts on, or begins to.
            None => super::edit::number(begun).filter(|(number, _)| *number == 1 || last.is_some_and(|(_, own)| own == number.checked_sub(1))).map(|(number, length)| (Some(number), length)),
        };
        let mut kept = rest;
        match item {
            Some((number, length)) => {
                if last.is_some() {
                    open.pop();
                }
                open.push((spaces, number));
                line.frame.list = Some(List { level: (open.len() - 1).min(9) as u8, number });
                kept = &begun[length..];
            }
            None => open.clear(),
        }
        line.runs = vec![Run { words: kept.into(), ..Run::default() }];
    }
    text.write()
}

/// Walks through a page and writes down its lines.
struct Taker<'a> {
    tree: &'a Tree,
    lines: Vec<Line>,
    /// The last line goes on with the next words.
    open: bool,
    /// There is room above the next line.
    gap: bool,
    /// A space that counts once a letter follows it, as it looks.
    space: Option<Dress>,
    /// Spaces and line breaks are what they are.
    kept: bool,
    dress: Dress,
    frame: Frame,
    /// The item the next line is.
    item: Option<List>,
    /// The lists around, with the number the next item gets.
    lists: Vec<Option<u32>>,
    /// Where the words of others begin.
    stop: Option<usize>,
    done: bool,
}

impl Taker<'_> {
    fn take(tree: &Tree, stop: Option<usize>) -> String {
        let mut taker =
            Taker { tree, lines: Vec::new(), open: false, gap: false, space: None, kept: false, dress: Dress::default(), frame: Frame::default(), item: None, lists: Vec::new(), stop, done: false };
        taker.children(0);
        let mut text = Text { lines: taker.lines };
        for line in &mut text.lines {
            // Nobody sees them there, but would when writing goes on.
            if !line.frame.code && line.runs.iter().all(|run| run.words.trim().is_empty()) {
                line.runs.clear();
            }
            // An address among the words is a link by itself.
            for run in &mut line.runs {
                let is_own = |target: &str| matches!(&html::links(&run.words)[..], [(0, end, own)] if *end == run.words.len() && own == target);
                if run.dress.link.as_deref().is_some_and(is_own) {
                    run.dress.link = None;
                }
            }
        }
        text.write()
    }

    fn children(&mut self, at: usize) {
        for child in &self.tree.nodes[at].children {
            self.node(*child);
        }
    }

    fn node(&mut self, at: usize) {
        self.done |= self.stop == Some(at);
        if self.done {
            return;
        }
        let tree = self.tree;
        let node = &tree.nodes[at];
        if node.name.is_empty() {
            // The cleaner writes them in no other way.
            return self.words(&html::unescape(&node.text.replace("&nbsp;", "\u{a0}")));
        }
        if tree.is_hidden(at) {
            return;
        }
        let before = (self.dress.clone(), self.frame, self.kept);
        self.look(at);
        match node.name.as_str() {
            "br" => self.next(),
            "wbr" | "col" | "area" => {}
            "img" => self.picture(at),
            "hr" => {
                self.end();
                self.words("———");
                self.end();
            }
            "q" => {
                self.words("“");
                self.children(at);
                self.words("”");
            }
            "ul" | "ol" | "dir" => {
                // The item it belongs to has no words of its own.
                if self.item.is_some() {
                    self.begin();
                }
                self.end();
                let first = tree.get(at, "start").and_then(|start| start.trim().parse().ok()).unwrap_or(1);
                self.lists.push((node.name == "ol").then_some(first));
                self.children(at);
                self.end();
                self.lists.pop();
            }
            "li" => self.item(at),
            "tr" => self.row(at),
            // Some programs only move their paragraphs to the right with it.
            "blockquote" if tree.get(at, "type") == Some("cite") || !tree.style(at, "border").is_some_and(|border| border.starts_with("none")) => {
                self.end();
                self.frame.quote = self.frame.quote.saturating_add(1);
                self.children(at);
                self.end();
            }
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let close = tree.get(at, "class").is_some_and(|class| class.contains("Mso"))
                    || tree.style(at, "margin").or_else(|| tree.style(at, "margin-bottom")).is_some_and(|margin| margin.starts_with('0'));
                let gap = self.lists.is_empty() && !close;
                self.end();
                self.gap |= gap;
                self.children(at);
                self.end();
                self.gap |= gap;
            }
            // A line of its own, unless all it does is to stand among words.
            _ if node.blocks => {
                self.end();
                self.children(at);
                self.end();
            }
            _ => self.children(at),
        }
        (self.dress, self.frame, self.kept) = before;
    }

    /// A point of a list. Its first line is the item, and what stands under that in it is lines like any other.
    fn item(&mut self, at: usize) {
        self.end();
        let level = self.lists.len().saturating_sub(1).min(9) as u8;
        let number = self.lists.last_mut().and_then(|next| {
            let own = self.tree.get(at, "value").and_then(|value| value.trim().parse().ok()).or(*next)?;
            *next = next.map(|_| own.saturating_add(1));
            next.is_some().then_some(own)
        });
        // One without a point is only there to hold others.
        let shown = !["list-style", "list-style-type"].iter().filter_map(|property| self.tree.style(at, property)).any(|style| style.contains("none"));
        self.item = shown.then_some(List { level, number });
        let before = self.lines.len();
        self.children(at);
        if shown && self.lines.len() == before {
            self.begin();
        }
        self.end();
        self.item = None;
    }

    /// The cells of a table that hold words only stand beside each other, all others under each other.
    fn row(&mut self, at: usize) {
        self.end();
        for cell in &self.tree.nodes[at].children {
            let node = &self.tree.nodes[*cell];
            if !matches!(node.name.as_str(), "td" | "th") || node.children.iter().any(|child| self.tree.nodes[*child].blocks) {
                self.node(*cell);
                continue;
            }
            if self.open && node.full {
                self.add("\t", self.dress.clone());
            }
            let before = (self.dress.clone(), self.frame);
            self.look(*cell);
            self.children(*cell);
            (self.dress, self.frame) = before;
        }
        self.end();
    }

    /// The next words stand on a line of their own.
    fn end(&mut self) {
        self.open = false;
        self.space = None;
    }

    /// A line break. One behind the last word of a line only ends it.
    fn next(&mut self) {
        self.begin();
        self.end();
    }

    fn begin(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        if std::mem::take(&mut self.gap)
            && let Some(last) = self.lines.last()
        {
            let quote = last.frame.quote.min(self.frame.quote);
            self.lines.push(Line { frame: Frame { quote, ..Frame::default() }, ..Line::default() });
        }
        self.lines.push(Line { frame: Frame { list: self.item.take(), ..self.frame }, ..Line::default() });
    }

    fn add(&mut self, words: &str, dress: Dress) {
        self.begin();
        if let Some(line) = self.lines.last_mut() {
            match line.runs.last_mut() {
                Some(run) if run.picture.is_none() && run.dress == dress => run.words += words,
                _ => line.runs.push(Run { words: words.into(), dress, ..Run::default() }),
            }
        }
    }

    fn words(&mut self, words: &str) {
        if self.done {
            return;
        }
        let words = strip(words);
        for c in words.chars() {
            match c {
                '\n' if self.kept => self.next(),
                ' ' | '\t' | '\n' | '\r' | '\u{c}' if !self.kept => {
                    if self.open && self.space.is_none() {
                        self.space = Some(self.dress.clone());
                    }
                }
                '\r' | '\u{feff}' | '\u{200b}' | '\u{fffc}' => {}
                c => {
                    if let Some(dress) = self.space.take() {
                        self.add(" ", dress);
                    }
                    let c = if c == '\u{a0}' { ' ' } else { c };
                    self.add(c.encode_utf8(&mut [0; 4]), self.dress.clone());
                }
            }
        }
    }

    /// A picture that is one of the message's files. Others say what they show when that is a sign, as with faces.
    fn picture(&mut self, at: usize) {
        let name = self.tree.get(at, "alt").unwrap_or_default().trim();
        let Some(cid) = self.tree.get(at, "src").and_then(|source| source.strip_prefix("cid:")) else {
            if name.chars().count() <= 8 && !name.chars().any(|c| c.is_ascii()) {
                self.words(name);
            }
            return;
        };
        if let Some(dress) = self.space.take() {
            self.add(" ", dress);
        }
        self.begin();
        let name = if name.is_empty() { cid.split('@').next().unwrap_or_default() } else { name };
        let picture = Picture { cid: cid.into(), name: name.into() };
        if let Some(line) = self.lines.last_mut() {
            line.runs.push(Run { words: OBJECT.into(), dress: self.dress.clone(), picture: Some(picture), ..Run::default() });
        }
    }

    /// Takes over how an element makes what is in it look.
    fn look(&mut self, at: usize) {
        let (tree, name) = (self.tree, self.tree.nodes[at].name.as_str());
        let mut look = self.dress.look;
        match name {
            "b" | "strong" | "th" | "h3" | "h4" | "h5" | "h6" => look.bold = true,
            "h1" => (look.bold, look.size) = (true, 2),
            "h2" => (look.bold, look.size) = (true, 1),
            "i" | "em" | "cite" | "var" | "dfn" => look.italic = true,
            "u" | "ins" => look.underline = true,
            "s" | "strike" | "del" => look.strike = true,
            "mark" => look.highlight = true,
            "code" | "kbd" | "samp" | "tt" => look.code = true,
            "big" => look.size = (look.size + 1).min(2),
            "small" => look.size = -1,
            "pre" => (self.frame.code, self.kept) = (true, true),
            "center" => self.frame.side = Some(Side::Center),
            "a" => {
                let target = tree.get(at, "href").map(|target| target.trim().replace(' ', "%20"));
                self.dress.link = target.filter(|target| is_address(target)).or(self.dress.link.take());
            }
            "font" => {
                if let Some(size) = tree.get(at, "size").and_then(|size| size.trim().parse::<i8>().ok()) {
                    look.size = match size {
                        5.. => 2,
                        4 => 1,
                        1 => -1,
                        _ => 0,
                    };
                }
                if let Some(color) = tree.get(at, "color") {
                    look.color = color_of(color);
                }
            }
            _ => {}
        }
        let style = |property: &str| tree.style(at, property).map(|value| value.trim_end_matches("!important").trim().to_string());
        if let Some(weight) = style("font-weight") {
            look.bold = weight.starts_with("bold") || weight.parse::<u32>().is_ok_and(|weight| weight >= 600);
        }
        if let Some(slant) = style("font-style") {
            look.italic = slant.starts_with("italic") || slant.starts_with("oblique");
        }
        // Links have a line and a colour of their own.
        if name != "a" {
            let lines = [style("text-decoration"), style("text-decoration-line")].into_iter().flatten().collect::<String>();
            look.underline |= lines.contains("underline");
            look.strike |= lines.contains("line-through");
            if let Some(color) = style("color") {
                look.color = color_of(&color);
            }
        }
        if !tree.nodes[at].blocks
            && let Some(behind) = style("background-color").or_else(|| style("background"))
        {
            look.highlight = is_marker(&behind);
        }
        if let Some(size) = style("font-size").and_then(|size| size_of(&size, look.size)) {
            look.size = size;
        }
        if let Some(space) = style("white-space") {
            self.kept = space.starts_with("pre") || space.starts_with("break");
        }
        if let Some(side) = style("text-align").or_else(|| tree.get(at, "align").map(str::to_lowercase)).filter(|_| tree.nodes[at].blocks) {
            self.frame.side = match side.trim_start_matches("-webkit-") {
                "center" => Some(Side::Center),
                "right" | "end" => Some(Side::Right),
                _ => None,
            };
        }
        self.dress.look = Look { ..look };
    }
}

/// The step a size in a page is from the usual one, which every page sets a little differently.
fn size_of(size: &str, now: i8) -> Option<i8> {
    if let Some(part) = size.strip_suffix("em").filter(|size| !size.ends_with('r')).or(size.strip_suffix('%')).and_then(|part| part.trim().parse::<f32>().ok()) {
        let part = if size.ends_with('%') { part / 100. } else { part };
        return Some(match part {
            1.5.. => 2,
            1.15.. => (now + 1).min(2),
            0.85.. => now,
            _ => -1,
        });
    }
    Some(match size {
        "xx-small" | "x-small" => -1,
        "small" | "medium" => 0,
        "large" => 1,
        "x-large" | "xx-large" | "xxx-large" => 2,
        "larger" => (now + 1).min(2),
        "smaller" => (now - 1).max(-1),
        size => match pixels(size)? {
            22.0.. => 2,
            17.5.. => 1,
            11.9.. => 0,
            _ => -1,
        },
    })
}

/// Red, green and blue, from 0 to 1, and how much is seen of it.
fn rgb(color: &str) -> Option<[f32; 4]> {
    let color = color.trim().to_ascii_lowercase();
    if let Some(hex) = color.strip_prefix('#') {
        let digits: Vec<f32> = hex.chars().map(|c| c.to_digit(16).map(|digit| digit as f32)).collect::<Option<_>>()?;
        return match digits[..] {
            [r, g, b] | [r, g, b, _] => Some([r / 15., g / 15., b / 15., 1.]),
            [r, r2, g, g2, b, b2, ..] => Some([(r * 16. + r2) / 255., (g * 16. + g2) / 255., (b * 16. + b2) / 255., 1.]),
            _ => None,
        };
    }
    if let Some(parts) = color.strip_prefix("rgb").and_then(|rest| rest.trim_start_matches('a').strip_prefix('(')).and_then(|rest| rest.strip_suffix(')')) {
        let parts: Vec<f32> = parts.split([',', ' ', '/']).filter(|part| !part.is_empty()).map(|part| part.parse().ok()).collect::<Option<_>>()?;
        return match parts[..] {
            [r, g, b] => Some([r / 255., g / 255., b / 255., 1.]),
            [r, g, b, a] => Some([r / 255., g / 255., b / 255., a]),
            _ => None,
        };
    }
    let named = match color.as_str() {
        "red" | "crimson" | "firebrick" | "tomato" => "#d1242f",
        "darkred" | "maroon" => "#8b0000",
        "orange" | "darkorange" | "coral" => "#ff8c00",
        "yellow" => "#ffff00",
        "gold" | "goldenrod" => "#daa520",
        "green" | "forestgreen" | "seagreen" => "#008000",
        "lime" | "limegreen" => "#32cd32",
        "darkgreen" => "#006400",
        "teal" => "#008080",
        "blue" | "mediumblue" | "royalblue" | "dodgerblue" | "steelblue" => "#0000ff",
        "navy" | "darkblue" => "#000080",
        "purple" | "darkmagenta" | "indigo" => "#800080",
        "magenta" | "fuchsia" | "violet" | "orchid" => "#cc33ff",
        "gray" | "grey" | "dimgray" | "dimgrey" | "slategray" => "#808080",
        "silver" | "darkgray" | "darkgrey" => "#a9a9a9",
        "white" | "snow" | "ivory" => "#ffffff",
        "black" => "#000000",
        _ => return None,
    };
    rgb(named)
}

/// How strong a colour is, how light, and where in the rainbow, in degrees.
fn hsl([r, g, b, _]: [f32; 4]) -> [f32; 3] {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (light, range) = ((most + least) / 2., most - least);
    if range < 0.001 {
        return [0., light, 0.];
    }
    let strong = range / (1. - (2. * light - 1.).abs()).max(0.001);
    let hue = if most == r {
        ((g - b) / range).rem_euclid(6.)
    } else if most == g {
        (b - r) / range + 2.
    } else {
        (r - g) / range + 4.
    };
    [strong, light, hue * 60.]
}

/// The one of the text's colours a page means. Black and white words are the usual ones there.
fn color_of(color: &str) -> Option<Color> {
    let color = color.trim();
    if let Some(own) = Color::ALL.into_iter().find(|own| page::paint(*own).eq_ignore_ascii_case(color)) {
        return Some(own);
    }
    let rgb = rgb(color).filter(|rgb| rgb[3] > 0.2)?;
    if let Some(own) = Color::ALL.into_iter().find(|own| self::rgb(page::paint(*own)).is_some_and(|own| own.iter().zip(&rgb).all(|(one, other)| (one - other).abs() < 0.003))) {
        return Some(own);
    }
    let [strong, light, hue] = hsl(rgb);
    if !(0.08..=0.92).contains(&light) {
        return None;
    }
    if strong < 0.2 {
        return (0.4..0.78).contains(&light).then_some(Color::Gray);
    }
    // Nearly black, whatever its tint.
    if light < 0.2 && strong < 0.45 {
        return None;
    }
    Some(match hue {
        ..15.0 => Color::Red,
        ..45.0 => Color::Orange,
        ..68.0 => Color::Yellow,
        ..170.0 => Color::Green,
        ..250.0 => Color::Blue,
        ..330.0 => Color::Purple,
        _ => Color::Red,
    })
}

/// Whether a colour behind words is that of a marker, and not the page they stood on.
fn is_marker(color: &str) -> bool {
    let first = if color.starts_with("rgb") { color.split_inclusive(')').next() } else { color.split_whitespace().next() };
    first.and_then(rgb).filter(|rgb| rgb[3] > 0.2).is_some_and(|rgb| {
        let [strong, light, _] = hsl(rgb);
        strong > 0.25 && light > 0.45
    })
}

#[cfg(test)]
mod tests {
    use super::super::notes::{dice, made, random, told};
    use super::super::{Frame, bare, rich, typed};
    use super::*;

    fn taken(html: &str) -> String {
        told(&from_html(html), 0..0).replace('¦', "")
    }

    #[test]
    fn what_leaves_comes_back_the_same() {
        let mut roll = dice();
        for _ in 0..10_000 {
            let mut text = random(&mut roll, 0x4E00);
            for line in &mut text.lines {
                // A page shows no spaces at the end of a line, and an empty line stands nowhere.
                while let Some(run) = line.runs.last_mut().filter(|run| run.words.ends_with(' ') && !line.frame.code) {
                    run.words.truncate(run.words.trim_end_matches(' ').len());
                    if run.words.is_empty() {
                        line.runs.pop();
                    }
                }
                if line.runs.is_empty() {
                    line.frame.side = None;
                }
            }
            let text = text.write();
            let page = rich(&text);
            assert_eq!(told(&from_html(&page), 0..0), told(&text, 0..0), "{page}");
        }
        for text in ["https://a.pl/x_y i jan@b.pl, www.c.pl.", "  a   b", "x < y & \"z\"", ""] {
            assert_eq!(from_html(&rich(text)), text);
        }
    }

    #[test]
    fn a_page_of_another_program_is_read_for_what_it_shows() {
        for (html, text) in [
            // Gmail, Apple's Mail and Outlook.
            (
                "<div dir=\"ltr\">Cześć,<div><br></div><div>to <b>ważne</b>:</div><ul><li>raz</li><li>dwa<ul><li>trzy</li></ul></li></ul><div>Ola</div></div>",
                "Cześć,\n\nto [b|ważne]:\n{*}raz\n{*}dwa\n{*/1}trzy\nOla",
            ),
            (
                "<html><head></head><body style=\"overflow-wrap: break-word;\">Tekst<div><br></div><div><font color=\"#ff2600\">czerwony</font> i <span style=\"font-size: 18px;\">duży</span></div><div style=\"text-align: center;\">środek</div></body></html>",
                "Tekst\n\n[0|czerwony] i [+|duży]\n{^}środek",
            ),
            (
                "<div class=\"WordSection1\"><p class=\"MsoNormal\">Dzień dobry,<o:p></o:p></p>\n<p class=\"MsoNormal\"><o:p>&nbsp;</o:p></p>\n<p class=\"MsoNormal\"><b><span style='color:#C00000'>pilne</span></b><o:p></o:p></p></div>",
                "Dzień dobry,\n\n[b0|pilne]",
            ),
            // Google's documents wrap all in a bold that is none.
            (
                "<meta charset='utf-8'><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\"><p dir=\"ltr\" style=\"margin-top:0pt;margin-bottom:0pt;\"><span style=\"font-size:11pt;color:#000000;background-color:transparent;font-weight:700;white-space:pre-wrap;\">Tytuł  dwa</span></p><ul style=\"margin-top:0;\"><li dir=\"ltr\"><p dir=\"ltr\" role=\"presentation\"><span style=\"font-size:11pt;font-weight:400;text-decoration:underline;\">raz</span></p></li></ul></b>",
                "[b|Tytuł  dwa]\n{*}[u|raz]",
            ),
            // A piece of a page as a browser copies it.
            (
                "<meta charset='utf-8'><span style=\"color: rgb(31, 35, 40); font-family: Arial; font-size: 16px; font-style: normal; font-weight: 400; white-space: normal; background-color: rgb(255, 255, 255); text-decoration-style: initial; display: inline !important; float: none;\">to </span><a href=\"https://a.pl/x\" style=\"color: rgb(9, 105, 218); text-decoration: underline;\">jest</a><span style=\"font-weight: 600;\"> tu</span>",
                "to [@https://a.pl/x|jest][b| tu]",
            ),
            // Paragraphs, headings and what stands beside each other.
            ("<h1>Tytuł</h1><p>Raz\n dwa <br>trzy<br></p><p>cztery</p><hr><h3>Dalej</h3>pięć", "[b++|Tytuł]\n\nRaz dwa\ntrzy\n\ncztery\n\n———\n\n[b|Dalej]\n\npięć"),
            (
                "<table><tr><th>Dzień</th><th>Godzina</th></tr><tr><td>wtorek</td><td></td><td>9:00</td></tr><tr><td><div>a</div><div>b</div></td></tr></table>",
                "[b|Dzień]\t[b|Godzina]\nwtorek\t9:00\na\nb",
            ),
            (
                "<ol start=\"4\"><li>a<br>b</li><li value=\"9\"><p>c</p></li><li></li></ol>x<ul><ul><li>d</li></ul></ul>x<ol><li style=\"list-style-type:none\"><ul><li>e</li></ul></li><li><ul><li>f</li></ul></li></ol>",
                "{#4}a\nb\n{#9}c\n{#10}\nx\n{*}d\nx\n{*}e\n{#2}\n{*/1}f",
            ),
            ("<div>a<blockquote style=\"margin:0 0 0 40px;border:none;padding:0px\">b</blockquote><blockquote>c<blockquote type=\"cite\">d</blockquote></blockquote></div>", "a\nb\n{>}c\n{>>}d"),
            ("<div class=\"highlight\"><pre><span class=\"k\">fn</span> <b>main</b>() {\n    x\n\n}</pre></div>", "{=}fn main() {\n{=}    x\n{=}\n{=}}"),
            ("a<img src=\"cid:x@y\" alt=\"Jezioro\"> <img src=\"https://a.pl/1.png\" alt=\"Logo\"><img src=\"https://a.pl/2.png\" alt=\"😀\"><img src=\"cid:z@y\">", "a[!x@y Jezioro|] 😀[!z@y z|]"),
            (
                "<a href=\"https://a.pl/\">https://a.pl/</a> <a href=\"mailto:jan@b.pl\">jan@b.pl</a> <a href=\"https://b.pl\">https://a.pl</a> <a name=\"x\">y</a>",
                "https://a.pl/ jan@b.pl [@https://b.pl|https://a.pl] y",
            ),
            (
                "<div style=\"display:none\">nic</div><style>p{color:red}</style>a<mark>b</mark><span style=\"background:#ff0\">c</span><q>d</q><s>e</s><small>f</small><tt>g</tt>",
                "a[h|bc]“d”[s|e][-|f][c|g]",
            ),
        ] {
            assert_eq!(taken(html), text, "{html}");
        }
    }

    #[test]
    fn a_colour_is_the_nearest_of_ours() {
        for (color, own) in [
            ("#D1242F", Some(Color::Red)),
            ("rgb(209, 36, 47)", Some(Color::Red)),
            ("#ff2600", Some(Color::Red)),
            ("#e91e63", Some(Color::Red)),
            ("orange", Some(Color::Orange)),
            ("#ffa500", Some(Color::Orange)),
            ("#ffcc00", Some(Color::Yellow)),
            ("rgb(0 128 0 / 1)", Some(Color::Green)),
            ("#1155cc", Some(Color::Blue)),
            ("blue", Some(Color::Blue)),
            ("#8e44ad", Some(Color::Purple)),
            ("#888", Some(Color::Gray)),
            ("#222", None),
            ("rgb(31, 35, 40)", None),
            ("rgb(60, 64, 67)", None),
            ("white", None),
            ("rgba(255, 0, 0, 0)", None),
            ("windowtext", None),
            ("#zz", None),
        ] {
            assert_eq!(color_of(color), own, "{color}");
        }
        assert!(Color::ALL.into_iter().all(|color| color_of(page::paint(color)) == Some(color)));
        assert_eq!(["#fff1a8", "yellow", "white", "transparent", "rgb(13, 17, 23)", "rgb(255, 255, 0) none repeat"].map(is_marker), [true, true, false, false, false, true]);
        assert_eq!(
            ["16px", "13.333px", "18px", "24px", "10pt", "8pt", "large", "1.2em", ".92em", "80%", "thick"].map(|size| size_of(size, 0)),
            [Some(0), Some(0), Some(1), Some(2), Some(0), Some(-1), Some(1), Some(1), Some(0), Some(-1), None]
        );
    }

    #[test]
    fn a_draft_is_parted_from_what_it_quotes() {
        let (own, quote) = from_draft(
            "<div dir=\"ltr\">Tak, <b>pasuje</b>.<div><br></div></div><br><div class=\"gmail_quote\"><div class=\"gmail_attr\">Jan pisze:</div><blockquote class=\"gmail_quote\" style=\"margin:0\"><p title=\"&quot;\">A &amp; B<br></p></blockquote></div>",
        );
        assert_eq!(told(&own, 0..0), "¦Tak, [b|pasuje].");
        assert_eq!(
            quote.unwrap(),
            "<div class=\"gmail_quote\"><div class=\"gmail_attr\">Jan pisze:</div><blockquote class=\"gmail_quote\" style=\"margin:0\"><p title=\"&quot;\">A &amp; B<br></p></blockquote></div>"
        );
        // Outlook's quote is all that comes behind a line, and its looks are in a sheet.
        let (own, quote) = from_draft(
            "<html><head><style>p.x{margin:0}</style></head><body><div><p class=\"x\">Tak</p></div><div id=\"divRplyFwdMsg\"><b>Od:</b> Jan</div><div>Stare <i>słowa</i></div></body></html>",
        );
        assert_eq!((own.as_str(), quote.unwrap().as_str()), ("Tak", "<style>p.x{margin:0}</style><div id=\"divRplyFwdMsg\"><b>Od:</b> Jan</div><div>Stare <i>słowa</i></div>"));
        // Words between the quoted ones are a text of their own.
        let (own, quote) = from_draft("<div>Raz</div><blockquote type=\"cite\">a</blockquote><div>Dwa</div>");
        assert_eq!((told(&own, 0..0).as_str(), quote), ("¦Raz\n{>}a\nDwa", None));
    }

    #[test]
    fn plain_lines_are_what_they_begin_with() {
        for (words, text) in [
            ("> a\n>> b\n>From c\n\n>", "{>}a\n{>>}b\n>From c\n\n{>}"),
            ("- a\n  - b\n* c\n• d\n-e", "{*}a\n{*/1}b\n{*}c\n{*}d\n-e"),
            ("1. a\n   1) x\n   2) y\n2. b\n4. c", "{#}a\n{#/1}x\n{#2/1}y\n{#2}b\n4. c"),
            ("28. Dezember\n5. x", "28. Dezember\n5. x"),
            ("> - a\n> 1. b\n1. c", "{>*}a\n{>#}b\n{#}c"),
            ("**a** \u{E0180}\u{FFFC}b\r\nc", "**a** b\nc"),
        ] {
            assert_eq!(told(&from_plain(words), 0..0).replace('¦', ""), text, "{words}");
        }
        // As a text says it itself.
        let text = made("{>*}a\n{>*/1}b\n{>*/2}c\n{>#}d\n{>#2}e\n\nf").1;
        assert_eq!(from_plain(&bare(&text)), text);
        assert_eq!(from_plain(&bare(&typed("- a\n  - b"))), typed("- a\n  - b"));
        assert_eq!(Text::read(&from_plain("a")).lines[0].frame, Frame::default());
    }

    #[test]
    fn a_page_made_to_break_something_does_not() {
        let pieces = [
            "<ul>",
            "<ol start=9>",
            "<li>",
            "</ul>",
            "<pre>",
            "\n",
            "</pre>",
            "<blockquote>",
            "a",
            " ",
            "&nbsp;",
            "<b>",
            "</b>",
            "<br>",
            "<p>",
            "<div>",
            "</div>",
            "<table><tr><td>",
            "<img src=cid:a>",
            "<a href=https://b.pl>",
            "</a>",
            "</li>",
            "<h1>",
        ];
        let mut roll = dice();
        for _ in 0..5_000 {
            let html: String = (0..roll(16)).map(|_| pieces[roll(pieces.len())]).collect();
            let text = from_html(&html);
            assert_eq!(Text::read(&text).write(), text, "{html}");
            let (own, _) = from_draft(&html);
            assert_eq!(Text::read(&own).write(), own, "{html}");
        }
    }
}
