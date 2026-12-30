//! A message's HTML as an article: headings, paragraphs, lists, quotes, pictures and true tables, without the tables and
//! styles that mail is laid out with. A native text view draws it in the app's own type, and the message quoted under a
//! reply comes apart from what was written over it.

use std::collections::HashSet;

use crate::html::{attributes, escape, is_padding};

/// A message ready to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Readable {
    pub html: String,
    /// The message quoted under it. Empty when there is none, or when it is all there is.
    pub quote: String,
    /// There are pictures from the network; loading them tells the sender that the message was opened.
    pub remote: bool,
}

/// Elements nested deeper than this lie flat: a page made to exhaust the stack is no message.
const DEEPEST: usize = 160;
pub(crate) const VOID: [&str; 6] = ["area", "br", "col", "hr", "img", "wbr"];
const INLINE: [&str; 38] = [
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "br", "cite", "code", "data", "del", "dfn", "em", "font", "i", "img", "ins", "kbd", "mark", "nobr", "q", "s", "samp", "small", "span", "strike",
    "strong", "sub", "sup", "time", "tt", "u", "var", "wbr", "area", "map", "label",
];
/// A picture no larger than this counts opens or keeps a gap.
const SPECK: f32 = 3.;
/// Text this large is a heading, whatever the element.
const HEADING: f32 = 20.;

/// Makes cleaned HTML (`html::clean`) readable. Without `pictures` those from the network give way to their descriptions.
pub fn readable(html: &str, pictures: bool) -> Readable {
    let tree = Tree::parse(html);
    let start = tree.quote();
    let write = |stop: Option<usize>, on: bool| {
        let mut writer = Writer { tree: &tree, pictures, stop, on, remote: false, out: String::new(), line: String::new(), marks: Vec::new(), opened: 0, pending: Pending::No };
        writer.children(0);
        writer.flush();
        (writer.out, writer.remote)
    };
    if let Some(start) = start {
        let (own, own_remote) = write(Some(start), true);
        // A message that is only a quote is a forwarded one: that is what there is to read.
        if !own.is_empty() {
            let (quote, quote_remote) = write(Some(start), false);
            return Readable { html: own, quote, remote: own_remote || quote_remote };
        }
    }
    let (html, remote) = write(None, true);
    Readable { html, quote: String::new(), remote }
}

/// Readable HTML cut at its quotes, each piece with how deep in them it is, so that every level can look its own way.
/// A quote inside a list or a table stays in the piece around it.
pub fn levels(html: &str) -> Vec<(u8, String)> {
    let mut pieces = Vec::new();
    let (mut depth, mut inside, mut from, mut at) = (0u8, 0usize, 0, 0);
    let mut cut = |depth: u8, piece: &str| {
        if !piece.trim().is_empty() {
            pieces.push((depth, piece.to_string()));
        }
    };
    while let Some(start) = html[at..].find('<').map(|start| at + start) {
        let end = html[start..].find('>').map_or(html.len(), |end| start + end + 1);
        let tag = &html[start + 1..end];
        let closes = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split([' ', '>', '/']).next().unwrap_or_default();
        if name == "blockquote" && inside == 0 {
            cut(depth, &html[from..start]);
            depth = if closes { depth.saturating_sub(1) } else { depth.saturating_add(1) };
            from = end;
        } else if closes {
            inside = inside.saturating_sub(1);
        } else if !VOID.contains(&name) {
            inside += 1;
        }
        at = end;
    }
    cut(depth, &html[from..]);
    pieces
}

#[derive(Default)]
pub(crate) struct Node {
    /// Empty for text.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    /// As it stands in the page, `&amp;` and all.
    pub text: String,
    pub children: Vec<usize>,
    /// Something in it starts a line of its own.
    pub blocks: bool,
    /// There is text or a picture to see in it.
    pub full: bool,
}

/// The elements of a cleaned page.
pub(crate) struct Tree {
    /// The root first, every element before what is in it.
    pub nodes: Vec<Node>,
    /// Classes and ids that the message's own styles hide.
    hidden: HashSet<String>,
    /// Those styles.
    pub css: String,
}

impl Tree {
    /// Reads what the cleaner wrote: every tag closed, every value in quotes.
    pub fn parse(html: &str) -> Tree {
        let mut nodes = vec![Node::default()];
        let mut open = vec![0];
        let (mut css, mut flat) = (String::new(), 0);
        let mut rest = html;
        while !rest.is_empty() {
            let at = *open.last().expect("the root stays open");
            if let Some(after) = rest.strip_prefix("</") {
                let (_, tail) = after.split_once('>').unwrap_or((after, ""));
                if flat > 0 {
                    flat -= 1;
                } else if open.len() > 1 {
                    open.pop();
                }
                rest = tail;
            } else if rest.starts_with('<') && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                let end = tag_end(rest);
                let inside = &rest[1..end];
                rest = rest.get(end + 1..).unwrap_or_default();
                let (name, attributes_text) = inside.split_once(char::is_whitespace).unwrap_or((inside, ""));
                if name == "style" {
                    let (sheet, tail) = rest.split_once("</style>").unwrap_or((rest, ""));
                    css += sheet;
                    rest = tail;
                    continue;
                }
                nodes.push(Node { name: name.to_string(), attributes: attributes(attributes_text), ..Node::default() });
                let new = nodes.len() - 1;
                nodes[at].children.push(new);
                if !VOID.contains(&name) {
                    if open.len() < DEEPEST { open.push(new) } else { flat += 1 }
                }
            } else {
                // The first letter may be a `<` that starts no tag.
                let first = rest.chars().next().map_or(0, char::len_utf8);
                let end = rest[first..].find('<').map_or(rest.len(), |end| end + first);
                nodes.push(Node { text: rest[..end].to_string(), ..Node::default() });
                let new = nodes.len() - 1;
                nodes[at].children.push(new);
                rest = &rest[end..];
            }
        }
        let mut tree = Tree { nodes, hidden: hidden_names(&css), css };
        // What is in an element comes after it, so from the end each one is known before what holds it.
        for at in (0..tree.nodes.len()).rev() {
            let node = &tree.nodes[at];
            let (blocks, full) = if node.name.is_empty() && at > 0 {
                (false, !blank(&node.text))
            } else if tree.is_hidden(at) {
                (false, false)
            } else {
                let inside = |mark: fn(&Node) -> bool| node.children.iter().any(|child| mark(&tree.nodes[*child]));
                let own = !INLINE.contains(&node.name.as_str());
                (own || inside(|child| child.blocks), node.name == "hr" || node.name == "img" && tree.picture(at).is_some() || inside(|child| child.full))
            };
            (tree.nodes[at].blocks, tree.nodes[at].full) = (blocks, full);
        }
        tree
    }

    pub fn get(&self, at: usize, name: &str) -> Option<&str> {
        self.nodes[at].attributes.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str())
    }

    /// The value of a property in the element's own style.
    pub fn style(&self, at: usize, property: &str) -> Option<String> {
        let style = self.get(at, "style")?;
        style.split(';').filter_map(|declaration| declaration.split_once(':')).find(|(name, _)| name.trim().eq_ignore_ascii_case(property)).map(|(_, value)| value.trim().to_ascii_lowercase())
    }

    pub fn is_hidden(&self, at: usize) -> bool {
        let node = &self.nodes[at];
        if node.attributes.is_empty() {
            return false;
        }
        let is = |property: &str, values: &[&str]| self.style(at, property).is_some_and(|value| values.contains(&value.trim_end_matches("!important").trim()));
        is("display", &["none"])
            || is("visibility", &["hidden"])
            || is("max-height", &["0", "0px"])
            || is("opacity", &["0"])
            || is("mso-hide", &["all"])
            // Around pictures a size of nothing only closes the gaps between them.
            || is("font-size", &["0", "0px", "1px"]) && node.children.iter().all(|child| self.nodes[*child].name.is_empty())
            || self.get(at, "class").is_some_and(|classes| classes.split_whitespace().any(|class| self.hidden.contains(&format!(".{class}"))))
            || self.get(at, "id").is_some_and(|id| self.hidden.contains(&format!("#{id}")))
    }

    /// The address of a picture that is there to be seen.
    pub fn picture(&self, at: usize) -> Option<&str> {
        let small = |name: &str| self.get(at, name).map(str::to_string).or_else(|| self.style(at, name)).and_then(|value| pixels(&value)).is_some_and(|size| size <= SPECK);
        self.get(at, "src").filter(|_| !small("width") && !small("height"))
    }

    /// Where the quoted message starts, if what is above it is the answer.
    pub fn quote(&self) -> Option<usize> {
        let start = (1..self.nodes.len()).find(|at| self.starts_quote(*at))?;
        // Answers written between or under the quoted parts must stay in sight.
        let node = &self.nodes[start];
        let encloses = node.name == "blockquote" || self.has_class(start, &["gmail_quote", "gmail_quote_container"]);
        if encloses {
            let parent = self.nodes.iter().position(|node| node.children.contains(&start))?;
            let after = self.nodes[parent].children.iter().skip_while(|child| **child != start).skip(1);
            if after.into_iter().any(|child| self.nodes[*child].full && !self.starts_quote(*child)) {
                return None;
            }
        }
        Some(start)
    }

    fn has_class(&self, at: usize, names: &[&str]) -> bool {
        self.get(at, "class").is_some_and(|classes| classes.split_whitespace().any(|class| names.contains(&class)))
    }

    fn starts_quote(&self, at: usize) -> bool {
        const HEADS: [&str; 8] = ["From:", "Od:", "Von:", "De:", "Da:", "Van:", "Från:", "Fra:"];
        let node = &self.nodes[at];
        if node.name.is_empty() {
            return false;
        }
        self.has_class(at, &["gmail_quote", "gmail_quote_container", "moz-cite-prefix", "yahoo_quoted", "protonmail_quote"])
            || node.name == "blockquote" && self.get(at, "type") == Some("cite")
            || self.get(at, "id").is_some_and(|id| ["appendonsend", "divRplyFwdMsg", "mail-editor-reference-message-container"].contains(&id))
            || self.get(at, "name").is_some_and(|name| ["messageReplySection", "_MailOriginal"].contains(&name))
            // Outlook on a computer draws a line above `From:` and marks it with nothing else.
            || node.name == "div" && self.get(at, "style").is_some_and(|style| style.contains("border-top")) && HEADS.iter().any(|head| self.text(at, 40).trim_start().starts_with(head))
    }

    /// The page again from an element on, with all that comes behind it.
    pub fn html(&self, start: usize) -> String {
        let mut html = if self.css.is_empty() { String::new() } else { format!("<style>{}</style>", self.css) };
        self.write(0, start, &mut false, &mut html);
        html
    }

    fn write(&self, at: usize, start: usize, on: &mut bool, html: &mut String) {
        *on |= at == start;
        let node = &self.nodes[at];
        // What stands around the first element was there for more than is left.
        let own = *on && !node.name.is_empty();
        if own {
            *html += &format!("<{}", node.name);
            for (name, value) in &node.attributes {
                *html += &format!(" {name}=\"{}\"", escape(value));
            }
            html.push('>');
        }
        if *on {
            *html += &node.text;
        }
        for child in &node.children {
            self.write(*child, start, on, html);
        }
        if own && !VOID.contains(&node.name.as_str()) {
            *html += &format!("</{}>", node.name);
        }
    }

    /// The first `most` or so characters of the text in an element.
    fn text(&self, at: usize, most: usize) -> String {
        let mut text = String::new();
        let mut next = vec![at];
        while let Some(at) = next.pop() {
            text += &self.nodes[at].text.replace("&nbsp;", " ");
            if text.len() >= most {
                break;
            }
            next.extend(self.nodes[at].children.iter().rev());
        }
        text
    }

    /// The rows of a table, without those of tables inside it.
    pub fn rows(&self, table: usize) -> Vec<Vec<usize>> {
        let mut rows = Vec::new();
        let mut next: Vec<usize> = self.nodes[table].children.iter().rev().copied().collect();
        while let Some(at) = next.pop() {
            let node = &self.nodes[at];
            match node.name.as_str() {
                "tbody" | "thead" | "tfoot" => next.extend(node.children.iter().rev()),
                "tr" => rows.push(node.children.iter().copied().filter(|cell| matches!(self.nodes[*cell].name.as_str(), "td" | "th") && !self.is_hidden(*cell)).collect()),
                _ => {}
            }
        }
        rows
    }

    /// Whether a table lines up facts, as a receipt or a timetable does, and is not there to place things on the page.
    pub fn is_data(&self, rows: &[Vec<usize>]) -> bool {
        let side_by_side = rows.iter().filter(|cells| cells.iter().filter(|cell| self.nodes[**cell].full).count() >= 2).count();
        side_by_side >= 2 && rows.iter().flatten().all(|cell| !self.has_table(*cell) && self.text(*cell, 300).len() < 300 && !self.has_picture(*cell))
    }

    fn any(&self, at: usize, test: impl Fn(usize) -> bool) -> bool {
        let mut next = vec![at];
        while let Some(at) = next.pop() {
            if test(at) {
                return true;
            }
            next.extend(&self.nodes[at].children);
        }
        false
    }

    fn has_table(&self, at: usize) -> bool {
        self.any(at, |at| self.nodes[at].name == "table" && self.nodes[at].full)
    }

    fn has_picture(&self, at: usize) -> bool {
        self.any(at, |at| self.nodes[at].name == "img" && self.nodes[at].full)
    }
}

/// How the next text stands to what is written.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pending {
    No,
    Line,
    Gap,
}

struct Writer<'a> {
    tree: &'a Tree,
    pictures: bool,
    /// Where writing ends, or with `on` false where it starts.
    stop: Option<usize>,
    on: bool,
    remote: bool,
    out: String,
    /// The paragraph being written.
    line: String,
    /// Links, bold and the like around the text now, as their tags.
    marks: Vec<(String, &'static str)>,
    /// How many of `marks` are open in `line`.
    opened: usize,
    pending: Pending,
}

impl Writer<'_> {
    fn children(&mut self, at: usize) {
        for child in &self.tree.nodes[at].children {
            self.node(*child);
        }
    }

    fn node(&mut self, at: usize) {
        if self.stop == Some(at) {
            self.flush();
            self.on = !self.on;
        }
        let tree = self.tree;
        let node = &tree.nodes[at];
        if node.name.is_empty() {
            return self.text(&node.text);
        }
        if tree.is_hidden(at) {
            return;
        }
        match node.name.as_str() {
            "br" => self.end(if self.line.is_empty() || self.pending >= Pending::Line { Pending::Gap } else { Pending::Line }),
            "hr" => {
                self.flush();
                self.raw("<hr>");
            }
            "img" => self.image(at),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.heading(at, node.name.as_bytes()[1] - b'0'),
            "ul" | "ol" | "dir" if node.full => {
                let start = tree.get(at, "start").and_then(|start| start.parse::<u32>().ok()).filter(|_| node.name == "ol").map(|start| format!(" start=\"{start}\"")).unwrap_or_default();
                let name = if node.name == "ol" { "ol" } else { "ul" };
                self.inside(&format!("<{name}{start}>"), if name == "ol" { "</ol>" } else { "</ul>" }, |writer| {
                    for item in &tree.nodes[at].children {
                        if tree.nodes[*item].full {
                            writer.inside("<li>", "</li>", |writer| writer.node(*item));
                        }
                    }
                });
            }
            "blockquote" if node.full => self.inside("<blockquote>", "</blockquote>", |writer| writer.children(at)),
            "pre" if node.full => {
                // A message that is one `<pre>` is a letter set in type; among other text it is code.
                let alone = tree.nodes.iter().filter(|node| node.name == "pre").count() == 1 && tree.text(0, usize::MAX).trim().len() < tree.text(at, usize::MAX).trim().len() + 40;
                let text = tree.text(at, usize::MAX);
                self.end(Pending::Gap);
                if alone {
                    for line in text.trim_matches('\n').lines() {
                        if blank(line) {
                            self.end(Pending::Gap);
                        } else {
                            self.text(line);
                            self.end(Pending::Line);
                        }
                    }
                } else {
                    self.flush();
                    self.raw(&format!("<pre>{}</pre>", text.trim_matches('\n')));
                }
                self.end(Pending::Gap);
            }
            "table" => self.table(at),
            name if INLINE.contains(&name) => self.marked(at, |writer| writer.children(at)),
            name => {
                let large = tree.style(at, "font-size").and_then(|size| pixels(&size)).filter(|size| *size >= HEADING);
                let nested = node.children.iter().any(|child| tree.nodes[*child].blocks);
                if let Some(size) = large
                    && !nested
                    && tree.text(at, 160).trim().len() < 140
                    && !tree.has_picture(at)
                {
                    return self.heading(at, if size >= 26. { 2 } else { 3 });
                }
                // Outlook's paragraphs are lines: it writes an empty one where it wants a gap.
                let plain =
                    name == "p" && (tree.has_class(at, &["MsoNormal", "MsoPlainText"]) || tree.style(at, "margin").is_some_and(|margin| matches!(margin.as_str(), "0" | "0px" | "0in" | "0cm")));
                let apart = if matches!(name, "p" | "tr" | "td" | "th" | "section" | "article" | "header" | "footer" | "center" | "dt") && !plain { Pending::Gap } else { Pending::Line };
                self.end(apart);
                if !node.full {
                    // A line with nothing on it is a gap; an empty cell or wrapper is nothing.
                    if matches!(name, "div" | "p") && !node.children.is_empty() {
                        self.end(Pending::Gap);
                    }
                    return;
                }
                self.marked(at, |writer| writer.children(at));
                self.end(apart);
            }
        }
    }

    /// Writes with the looks of an element around: its own and those of its style.
    fn marked(&mut self, at: usize, write: impl FnOnce(&mut Self)) {
        let tree = self.tree;
        let before = self.marks.len();
        let mut mark = |open: String, close: &'static str| {
            if !self.marks.iter().any(|(own, _)| *own == open) {
                self.marks.push((open, close));
            }
        };
        match tree.nodes[at].name.as_str() {
            "a" => {
                if let Some(address) = tree.get(at, "href") {
                    mark(format!("<a href=\"{}\">", escape(address)), "</a>");
                }
            }
            "b" | "strong" => mark("<b>".into(), "</b>"),
            "i" | "em" | "cite" | "dfn" | "var" => mark("<i>".into(), "</i>"),
            "s" | "strike" | "del" => mark("<s>".into(), "</s>"),
            "u" | "ins" => mark("<u>".into(), "</u>"),
            "code" | "kbd" | "samp" | "tt" => mark("<code>".into(), "</code>"),
            "sub" => mark("<sub>".into(), "</sub>"),
            "sup" => mark("<sup>".into(), "</sup>"),
            "mark" => mark("<mark>".into(), "</mark>"),
            _ => {}
        }
        if let Some(weight) = tree.style(at, "font-weight")
            && (weight.starts_with("bold") || weight.parse::<u32>().is_ok_and(|weight| weight >= 600))
        {
            mark("<b>".into(), "</b>");
        }
        if tree.style(at, "font-style").is_some_and(|style| style.starts_with("italic")) {
            mark("<i>".into(), "</i>");
        }
        if tree.style(at, "text-decoration").is_some_and(|line| line.contains("line-through")) {
            mark("<s>".into(), "</s>");
        }
        write(self);
        self.unmark(before);
    }

    /// Takes the marks after the first `keep` off, closing those that are open.
    fn unmark(&mut self, keep: usize) {
        while self.marks.len() > keep {
            if self.opened == self.marks.len() {
                self.line.push_str(self.marks[self.opened - 1].1);
                self.opened -= 1;
            }
            self.marks.pop();
        }
    }

    fn heading(&mut self, at: usize, level: u8) {
        self.end(Pending::Gap);
        if !self.tree.nodes[at].full {
            return;
        }
        self.flush();
        let from = self.out.len();
        let marks = std::mem::take(&mut self.marks);
        self.marks.extend(marks.iter().filter(|(open, _)| open.starts_with("<a ")).cloned());
        self.children(at);
        self.flush();
        // What came out as paragraphs is one heading; larger blocks inside stay what they are.
        let written = self.out.split_off(from);
        let one = written.strip_prefix("<p>").and_then(|rest| rest.strip_suffix("</p>")).filter(|rest| !rest.contains("<p>"));
        match one {
            Some(text) => self.out += &format!("<h{level}>{text}</h{level}>"),
            None => self.out += &written,
        }
        self.marks = marks;
    }

    fn table(&mut self, at: usize) {
        self.end(Pending::Gap);
        let tree = self.tree;
        if !tree.nodes[at].full {
            return;
        }
        let rows = tree.rows(at);
        if tree.is_data(&rows) {
            return self.inside("<table>", "</table>", |writer| {
                for cells in &rows {
                    // A cell that spans the table, such as a heading over a part of it, keeps the columns of the others.
                    writer.inside("<tr>", "</tr>", |writer| {
                        for cell in cells {
                            let name = if tree.nodes[*cell].name == "th" { ("<th>", "</th>") } else { ("<td>", "</td>") };
                            writer.inside(name.0, name.1, |writer| writer.marked(*cell, |writer| writer.children(*cell)));
                        }
                    });
                }
            });
        }
        for cells in rows {
            let full: Vec<usize> = cells.into_iter().filter(|cell| tree.nodes[*cell].full).collect();
            // A row of short things, such as the links of a menu, stays a row.
            let short = full.len() > 1 && full.iter().all(|cell| !tree.has_table(*cell) && tree.text(*cell, 40).trim().len() < 40);
            if short {
                for (number, cell) in full.iter().enumerate() {
                    if number > 0 && self.pending == Pending::No && !self.line.is_empty() {
                        self.put(if tree.has_picture(*cell) { " " } else { " · " });
                    }
                    let lines = self.pending;
                    self.marked(*cell, |writer| writer.children(*cell));
                    // Whatever line the cell ends with, the next cell goes on in this one.
                    self.pending = if self.line.is_empty() { lines } else { Pending::No };
                }
                self.end(Pending::Gap);
            } else {
                for cell in full {
                    self.node(cell);
                }
            }
        }
    }

    fn image(&mut self, at: usize) {
        let tree = self.tree;
        let Some(address) = tree.picture(at) else { return };
        let network = address.starts_with("http") || address.starts_with("//");
        self.remote |= network && self.on;
        let description = tree.get(at, "alt").map(str::trim).filter(|alt| !alt.is_empty());
        if network && !self.pictures {
            if let Some(description) = description {
                self.put(&escape(description));
            }
            return;
        }
        let size = |name: &str| tree.get(at, name).map(str::to_string).or_else(|| tree.style(at, name)).and_then(|value| pixels(&value)).filter(|size| *size < 4000.);
        let mut tag = format!("<img src=\"{}\"", escape(&if address.starts_with("//") { format!("https:{address}") } else { address.to_string() }));
        for (name, size) in [("width", size("width")), ("height", size("height"))] {
            if let Some(size) = size {
                tag += &format!(" {name}=\"{size}\"");
            }
        }
        if let Some(description) = description {
            tag += &format!(" alt=\"{}\"", escape(description));
        }
        self.put(&(tag + ">"));
    }

    /// Text of the message, still escaped: runs of white space are one space.
    fn text(&mut self, text: &str) {
        if blank(text) {
            // Between two words of one line even an empty text keeps them apart.
            if self.pending == Pending::No && !self.line.is_empty() && !self.line.ends_with(' ') && !text.is_empty() {
                self.put(" ");
            }
            return;
        }
        let starts_line = self.line.is_empty() || self.pending != Pending::No;
        let mut run = String::with_capacity(text.len());
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                let after_space = if run.is_empty() { starts_line || self.line.ends_with(' ') } else { run.ends_with(' ') };
                if !after_space {
                    run.push(' ');
                }
            } else {
                run.push(c);
            }
        }
        self.put(&run);
    }

    /// Adds to the paragraph, after the break that waits.
    fn put(&mut self, html: &str) {
        if !self.on {
            return;
        }
        match std::mem::replace(&mut self.pending, Pending::No) {
            Pending::Gap => self.flush(),
            Pending::Line if !self.line.is_empty() => self.line.push_str("<br>"),
            _ => {}
        }
        for (open, _) in &self.marks[self.opened..] {
            self.line.push_str(open);
        }
        self.opened = self.marks.len();
        self.line.push_str(html);
    }

    fn end(&mut self, how: Pending) {
        self.pending = self.pending.max(how);
    }

    /// Ends the paragraph.
    fn flush(&mut self) {
        self.pending = Pending::No;
        for (_, close) in self.marks[..self.opened].iter().rev() {
            self.line.push_str(close);
        }
        self.opened = 0;
        let line = std::mem::take(&mut self.line);
        let text = line.trim();
        if !text.is_empty() {
            self.out += &format!("<p>{text}</p>");
        }
    }

    fn raw(&mut self, html: &str) {
        if self.on {
            self.out += html;
        }
    }

    /// Writes into an element of its own. What it was opened with, it is closed with, also when the quote starts in it.
    fn inside(&mut self, open: &str, close: &str, write: impl FnOnce(&mut Self)) {
        self.flush();
        let opened = self.on;
        let from = self.out.len();
        self.raw(open);
        let start = self.out.len();
        write(self);
        self.flush();
        if opened {
            if self.out.len() == start && !matches!(open, "<td>" | "<th>") {
                self.out.truncate(from);
                return;
            }
            // A cell or an item of one paragraph is that text and no paragraph.
            if matches!(open, "<li>" | "<td>" | "<th>") {
                let written = self.out.split_off(start);
                self.out += &written.strip_prefix("<p>").map_or(written.clone(), |rest| rest.replacen("</p>", "", 1).replace("<p>", "<br>").replace("</p>", ""));
            }
            self.out += close;
        }
    }
}

/// Where the `>` of the tag `html` starts with is.
fn tag_end(html: &str) -> usize {
    let mut quoted = false;
    html.bytes()
        .position(|byte| {
            quoted ^= byte == b'"';
            byte == b'>' && !quoted
        })
        .unwrap_or(html.len())
}

/// Whether escaped text draws nothing.
fn blank(text: &str) -> bool {
    text.replace("&nbsp;", " ").chars().all(|c| c.is_whitespace() || is_padding(c))
}

/// A size in pixels: `24px`, `24`, `18pt`; nothing for percentages and words.
pub(crate) fn pixels(value: &str) -> Option<f32> {
    let value = value.trim_end_matches("!important").trim();
    let (number, unit) = value.split_at(value.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(value.len()));
    let number: f32 = number.parse().ok()?;
    match unit.trim() {
        "" | "px" => Some(number),
        "pt" => Some(number * 4. / 3.),
        "em" | "rem" => Some(number * 16.),
        _ => None,
    }
}

/// The classes and ids that a style sheet hides at every width: newsletters keep a second copy for phones that way.
fn hidden_names(css: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let selectors = rest[..open].rsplit(['}', ';']).next().unwrap_or_default().trim();
        let mut depth = 0;
        let close = rest[open..]
            .bytes()
            .position(|byte| {
                depth += i32::from(byte == b'{') - i32::from(byte == b'}');
                depth == 0
            })
            .map_or(rest.len(), |close| open + close);
        let rules: String = rest[open + 1..close.max(open + 1)].to_ascii_lowercase().split_whitespace().collect();
        if !selectors.starts_with('@') && rules.contains("display:none") {
            for selector in selectors.split(',').map(str::trim) {
                if !selector.contains([' ', '>', ':', '[', '+', '~'])
                    && let Some(start) = selector.find(['.', '#'])
                    && !selector[start + 1..].contains(['.', '#'])
                {
                    names.insert(selector[start..].to_string());
                }
            }
        }
        rest = rest.get(close + 1..).unwrap_or_default();
    }
    names
}

#[cfg(test)]
mod tests {
    use super::{hidden_names, readable};
    use crate::html::clean;

    fn read(html: &str) -> String {
        readable(&clean(html).html, true).html
    }

    #[test]
    fn a_letter_keeps_its_lines_and_paragraphs() {
        // Gmail writes lines as divs and empty lines as `<div><br></div>`.
        assert_eq!(read("<div dir=\"ltr\"><div>Cześć,</div><div><br></div><div>jutro <b>o 10</b>.</div><div>Jan</div></div>"), "<p>Cześć,</p><p>jutro <b>o 10</b>.<br>Jan</p>");
        // Outlook writes them as paragraphs without margins.
        assert_eq!(read("<p class=MsoNormal>One<o:p></o:p></p><p class=MsoNormal><o:p>&nbsp;</o:p></p><p class=MsoNormal>Two</p><p class=MsoNormal>Three</p>"), "<p>One</p><p>Two<br>Three</p>");
        assert_eq!(read("<p>A</p>\n  <p>B<br><br>C</p>"), "<p>A</p><p>B</p><p>C</p>");
    }

    #[test]
    fn marks_go_on_over_the_blocks_inside_them() {
        assert_eq!(read("<b>One<div>Two</div></b> three"), "<p><b>One<br>Two</b></p>".replace("</p>", "<br>three</p>"));
        assert_eq!(read("<a href=\"https://a.example\"><p>One</p><p>Two</p></a>"), "<p><a href=\"https://a.example\">One</a></p><p><a href=\"https://a.example\">Two</a></p>");
        assert_eq!(read("<span style=\"font-weight:700\">x</span> <span style='font-style: italic'>y</span>"), "<p><b>x</b> <i>y</i></p>");
    }

    #[test]
    fn a_newsletter_loses_its_layout_and_keeps_its_content() {
        let html = r#"<style>.phone{display:none} @media (max-width:600px){.wide{display:none}}</style>
            <div style="display:none;max-height:0">Preview text</div>
            <table width="600"><tr><td class="wide" style="font-size:28px">Sale</td></tr>
            <tr><td class="phone">Sale on phones</td></tr>
            <tr><td><table><tr><td><a href="https://x.example/m">Men</a></td><td><a href="https://x.example/w">Women</a></td></tr></table></td></tr>
            <tr><td>Everything is cheaper.<img src="https://x.example/open.gif" width="1" height="1"></td></tr></table>"#;
        assert_eq!(read(html), r#"<h2>Sale</h2><p><a href="https://x.example/m">Men</a> · <a href="https://x.example/w">Women</a></p><p>Everything is cheaper.</p>"#);
    }

    #[test]
    fn a_table_of_facts_stays_a_table() {
        let html = "<table><tr><th>Item</th><th>Price</th></tr><tr><td>Book</td><td><b>39 zł</b></td></tr><tr><td><p>Delivery</p><p>by post</p></td><td></td></tr></table>";
        assert_eq!(read(html), "<table><tr><th>Item</th><th>Price</th></tr><tr><td>Book</td><td><b>39 zł</b></td></tr><tr><td>Delivery<br>by post</td><td></td></tr></table>");
    }

    #[test]
    fn lists_and_headings_come_through() {
        assert_eq!(read("<h1>Plan</h1><ol start=3><li>One</li><li>Two<ul><li>Deep</li></ul></li></ol>"), "<h1>Plan</h1><ol start=\"3\"><li>One</li><li>Two<ul><li>Deep</li></ul></li></ol>");
    }

    #[test]
    fn pictures_from_the_network_wait_and_their_descriptions_stand_in() {
        let html = clean(r#"<p>Hi <img src="https://x.example/a.png" alt="Our shop" width="300"></p><img src="cid:logo">"#).html;
        let closed = readable(&html, false);
        assert_eq!((closed.html.as_str(), closed.remote), (r#"<p>Hi Our shop</p><p><img src="cid:logo"></p>"#, true));
        assert_eq!(readable(&html, true).html, r#"<p>Hi <img src="https://x.example/a.png" width="300" alt="Our shop"></p><p><img src="cid:logo"></p>"#);
        assert!(!readable("<p>Hi <img src=\"cid:logo\"></p>", false).remote);
    }

    #[test]
    fn the_quoted_message_comes_apart() {
        let gmail =
            clean(r#"<div dir="ltr">Yes.</div><br><div class="gmail_quote"><div class="gmail_attr">On Monday, Jan wrote:</div><blockquote class="gmail_quote">Coming?</blockquote></div>"#).html;
        let read = readable(&gmail, true);
        assert_eq!((read.html.as_str(), read.quote.as_str()), ("<p>Yes.</p>", "<p>On Monday, Jan wrote:</p><blockquote><p>Coming?</p></blockquote>"));
        let outlook = clean(r#"<div class="WordSection1"><p class="MsoNormal">Zgoda.</p><div><div style="border:none;border-top:solid #E1E1E1 1.0pt"><p class="MsoNormal"><b>Od:</b> Jan</p></div></div><p>Zgadzasz się?</p></div>"#).html;
        let read = readable(&outlook, true);
        assert_eq!((read.html.as_str(), read.quote.as_str()), ("<p>Zgoda.</p>", "<p><b>Od:</b> Jan</p><p>Zgadzasz się?</p>"));
    }

    #[test]
    fn a_bare_forward_and_answers_between_the_lines_are_shown_whole() {
        let forward = clean("<div class=\"gmail_quote\">Forwarded</div>").html;
        assert_eq!((readable(&forward, true).html.as_str(), readable(&forward, true).quote.as_str()), ("<p>Forwarded</p>", ""));
        let between = clean("<p>See below.</p><blockquote type=\"cite\">When?</blockquote><p>At ten.</p>").html;
        assert_eq!(readable(&between, true).quote, "");
        assert!(readable(&between, true).html.contains("At ten."));
    }

    #[test]
    fn styles_hide_by_simple_names_only() {
        let names = hidden_names(".a, td.b { DISPLAY : none } #c{color:red;display:none!important} .d .e{display:none} @media print{.f{display:none}} .g{display:block}");
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        assert_eq!(names, ["#c", ".a", ".b"]);
    }

    #[test]
    fn nesting_without_end_does_not_overflow_the_stack() {
        let deep = format!("{}text{}", "<div>".repeat(50_000), "</div>".repeat(50_000));
        assert!(readable(&deep, true).html.contains("text"));
    }

    #[test]
    fn quotes_come_apart_by_their_depth() {
        let page = "<p>Yes.</p><blockquote><p>Really?</p><blockquote><p>I <b>said</b></p></blockquote><p>so</p></blockquote><p>End<br>of it</p><ul><li>x<blockquote>y</blockquote></li></ul>";
        let pieces = super::levels(page);
        let pieces: Vec<(u8, &str)> = pieces.iter().map(|(depth, piece)| (*depth, piece.as_str())).collect();
        assert_eq!(pieces, [(0, "<p>Yes.</p>"), (1, "<p>Really?</p>"), (2, "<p>I <b>said</b></p>"), (1, "<p>so</p>"), (0, "<p>End<br>of it</p><ul><li>x<blockquote>y</blockquote></li></ul>")]);
        assert!(super::levels("").is_empty());
        assert_eq!(super::levels("plain"), [(0, "plain".to_string())]);
    }
}
