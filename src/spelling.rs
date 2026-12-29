//! The spelling and the grammar of what the user writes, by the system's own checker: it finds out the language by itself
//! and knows the words the user taught it in other apps.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use betterletter_core::marks::{self, Text};
use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::{App, Entity, Global, SharedString};

use crate::settings::{Settings, Spelling};

/// Longer texts are not checked: it would take longer than the user rests.
const LONGEST: usize = 40_000;

/// A text being written, as the checker has to know it. The fields of one message share the words to leave alone.
#[derive(Clone, Default)]
pub struct Writing {
    /// Whether it has no marks, so that a star in it is a star. None for a text that never has any.
    plain: Option<Rc<Cell<bool>>>,
    /// The words that are right here, whatever the system has against them.
    spared: Rc<RefCell<BTreeSet<String>>>,
    /// The user was told of wrong words and may want to see which, though nothing is marked as they type.
    told: Rc<Cell<bool>>,
}

impl Writing {
    /// A text with marks, unless `plain` says otherwise.
    pub fn marked(plain: Rc<Cell<bool>>) -> Writing {
        Writing { plain: Some(plain), ..Writing::default() }
    }

    /// Another field of the same message, which has no marks.
    pub fn beside(&self) -> Writing {
        Writing { plain: None, ..self.clone() }
    }

    pub fn is_plain(&self) -> bool {
        self.plain.as_ref().is_none_or(|plain| plain.get())
    }

    /// Whether what is wrong shows in the text itself.
    pub fn is_checked(&self, cx: &App) -> bool {
        let wanted = cx.global::<Settings>().spelling;
        wanted == Spelling::Typing || wanted == Spelling::Sending && self.told.get()
    }

    /// Marks what is wrong from now on, for the user to find it.
    pub fn show(&self, cx: &mut App) {
        if !self.told.replace(true) {
            cx.default_global::<Words>();
        }
    }

    /// Leaves a word alone wherever it stands in this message.
    pub fn spare(&self, word: &str, cx: &mut App) {
        self.spared.borrow_mut().insert(marks::strip(word));
        cx.default_global::<Words>();
    }
}

/// Changes when words that were wrong no longer are, for the user taught them to the system or spared them, and when
/// they are to be shown.
#[derive(Default)]
pub struct Words;

impl Global for Words {}

/// What there is to say about a text.
#[derive(Debug, Default, PartialEq)]
pub struct Read {
    /// The words that are spelled wrong.
    pub wrong: Vec<Range<usize>>,
    pub advice: Vec<Advice>,
}

/// What the system has against the grammar of some words.
#[derive(Clone, Debug, PartialEq)]
pub struct Advice {
    pub range: Range<usize>,
    pub note: SharedString,
    /// What may stand there instead, best first.
    pub instead: Vec<SharedString>,
}

/// Gives a text field the system's guesses for words that are spelled wrong. A field of one line, or for a few of them,
/// draws the lines under them too; for one with a whole text there is `ui::Proof`.
pub fn checked<M: InputModeKind>(state: InputBaseState<M>, writing: &Writing, cx: &App) -> InputBaseState<M> {
    if !writing.is_checked(cx) {
        return state;
    }
    #[cfg(target_os = "macos")]
    let state = state.spell_checker(macos::Checker::new(writing.clone()));
    #[cfg(not(target_os = "macos"))]
    let _ = writing;
    state
}

/// Has a field look at its words once more.
pub fn check_again<M: InputModeKind>(state: &Entity<InputBaseState<M>>, writing: &Writing, cx: &mut App) {
    #[cfg(target_os = "macos")]
    if writing.is_checked(cx) {
        state.update(cx, |state, cx| state.set_spell_checker(Some(Rc::new(macos::Checker::new(writing.clone()))), cx));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (state, writing, cx);
}

/// Reads a text while the user goes on. Nothing comes back where there is no checker.
pub fn read(text: &str, writing: &Writing, grammar: bool) -> async_channel::Receiver<Read> {
    let (told, hear) = async_channel::bounded(1);
    let own = Own::of(text, writing.is_plain());
    #[cfg(target_os = "macos")]
    if own.is_worth_it() {
        macos::read(own, writing.spared.borrow().clone(), grammar, told);
        return hear;
    }
    let _ = (own, grammar);
    let _ = told.try_send(Read::default());
    hear
}

/// The misspelled words of a text, each once, to ask about before it is sent.
pub fn mistakes(text: &str, writing: &Writing) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let mut words: Vec<String> = Vec::new();
        for range in macos::Checker::new(writing.clone()).find(text) {
            let word = marks::strip(&text[range]);
            if !words.contains(&word) {
                words.push(word);
            }
        }
        words.truncate(8);
        words
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, writing);
        Vec::new()
    }
}

/// The words of a text that are the writer's own: without marks, code and what is quoted from others.
#[derive(Debug, Default)]
struct Own {
    text: String,
    /// Where each piece of it starts, here and in the whole text.
    pieces: Vec<(usize, usize)>,
}

impl Own {
    fn of(text: &str, plain: bool) -> Own {
        let mut own = Own::default();
        let mut keep = |range: Range<usize>| {
            if !range.is_empty() {
                own.pieces.push((own.text.len(), range.start));
                own.text += &text[range];
            }
        };
        if plain {
            let mut at = 0;
            for line in text.split_inclusive('\n') {
                let end = at + line.len();
                keep(if line.starts_with('>') { end - usize::from(line.ends_with('\n'))..end } else { at..end });
                at = end;
            }
        } else {
            for (number, line) in Text::read(text).lines.iter().enumerate() {
                if number > 0 {
                    keep(line.raw.start - 1..line.raw.start);
                }
                let own = line.runs.iter().filter(|run| line.frame.quote == 0 && !line.frame.code && !run.dress.look.code && run.picture.is_none());
                own.for_each(|run| keep(run.raw.start..run.raw.start + run.words.len()));
            }
        }
        own
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn is_worth_it(&self) -> bool {
        // Tests share one checker over many threads, which the system does not allow.
        !self.text.trim().is_empty() && self.text.len() <= LONGEST && !cfg!(test)
    }

    /// Where these words stand in the whole text.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn there(&self, range: Range<usize>) -> Range<usize> {
        let place = |at: usize| {
            let (own, whole) = self.pieces[self.pieces.partition_point(|(own, _)| *own <= at).saturating_sub(1)];
            whole + at - own
        };
        // The end belongs to the last letter, not to the piece that may start right after it.
        place(range.start)..place(range.end.max(1) - 1) + 1
    }

    /// The range that is counted in UTF-16 units.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn found(&self, start: usize, length: usize) -> Option<Range<usize>> {
        bytes(&self.text, start, length).filter(|range| !range.is_empty()).map(|range| self.there(range))
    }

    /// The same for a word that is wrong, unless it is one of `spared`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn wrong(&self, start: usize, length: usize, spared: &BTreeSet<String>) -> Option<Range<usize>> {
        bytes(&self.text, start, length).filter(|range| !range.is_empty() && !spared.contains(&self.text[range.clone()])).map(|range| self.there(range))
    }
}

/// The byte range of `text` that `start..start + length` is in UTF-16.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn bytes(text: &str, start: usize, length: usize) -> Option<Range<usize>> {
    let (mut from, mut units) = (None, 0);
    for (at, c) in text.char_indices() {
        if units == start {
            from = Some(at);
        }
        if units == start + length {
            return Some(from?..at);
        }
        units += c.len_utf16();
    }
    (units == start + length).then(|| from.map(|from| from..text.len())).flatten()
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::ops::Range;
    use std::ptr::NonNull;

    use async_channel::Sender;
    use gpui_kit::component::input::SpellChecker;
    use gpui_kit::{App, SharedString};
    use objc2::rc::Retained;
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSArray, NSGrammarCorrections, NSGrammarRange, NSGrammarUserDescription, NSInteger, NSOrthography, NSRange, NSString, NSTextCheckingResult, NSTextCheckingType, NSValue};

    use betterletter_core::marks;

    use super::{Advice, Own, Read, Words, Writing};

    pub struct Checker {
        writing: Writing,
        /// What the last checked text was written in, for the guesses.
        language: RefCell<Option<Retained<NSString>>>,
    }

    impl Checker {
        pub fn new(writing: Writing) -> Checker {
            Checker { writing, language: RefCell::default() }
        }

        pub fn find(&self, text: &str) -> Vec<Range<usize>> {
            let own = Own::of(text, self.writing.is_plain());
            if !own.is_worth_it() {
                return Vec::new();
            }
            let string = NSString::from_str(&own.text);
            let mut writing = None;
            // SAFETY: no options, and the word count is not asked for.
            let found = unsafe {
                NSSpellChecker::sharedSpellChecker().checkString_range_types_options_inSpellDocumentWithTag_orthography_wordCount(
                    &string,
                    NSRange::new(0, string.length()),
                    NSTextCheckingType::Spelling.0,
                    None,
                    0,
                    Some(&mut writing),
                    std::ptr::null_mut(),
                )
            };
            *self.language.borrow_mut() = writing.map(|writing| writing.dominantLanguage());
            let spared = self.writing.spared.borrow();
            found.iter().filter_map(|word| own.wrong(word.range().location, word.range().length, &spared)).collect()
        }
    }

    pub fn read(own: Own, spared: BTreeSet<String>, grammar: bool, told: Sender<Read>) {
        let string = NSString::from_str(&own.text);
        let done = block2::RcBlock::new(move |_: NSInteger, found: NonNull<NSArray<NSTextCheckingResult>>, _: NonNull<NSOrthography>, _: NSInteger| {
            let mut read = Read::default();
            // SAFETY: it is there for as long as this runs.
            for found in unsafe { found.as_ref() } {
                match found.resultType() {
                    NSTextCheckingType::Spelling => read.wrong.extend(own.wrong(found.range().location, found.range().length, &spared)),
                    NSTextCheckingType::Grammar => read.advice.extend(advice(&own, &found)),
                    _ => {}
                }
            }
            let _ = told.try_send(read);
        });
        // At the grammar alone it does not look.
        let kinds = NSTextCheckingType::Spelling.0 | NSTextCheckingType::Orthography.0 | if grammar { NSTextCheckingType::Grammar.0 } else { 0 };
        // SAFETY: no options, and the block may be called on any thread.
        unsafe {
            NSSpellChecker::sharedSpellChecker().requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                &string,
                NSRange::new(0, string.length()),
                kinds,
                None,
                0,
                Some(&done),
            )
        };
    }

    /// What there is to say about one sentence.
    fn advice(own: &Own, sentence: &NSTextCheckingResult) -> Vec<Advice> {
        // SAFETY: these are the names the framework gives its details.
        let (range, note, instead) = unsafe { (NSGrammarRange, NSGrammarUserDescription, NSGrammarCorrections) };
        let mut all = Vec::new();
        for detail in sentence.grammarDetails().iter().flat_map(|details| details.iter()) {
            // Counted from the start of the sentence.
            let place = detail.objectForKey(range).and_then(|place| place.downcast::<NSValue>().ok()).and_then(|place| place.get_range());
            let Some(range) = place.and_then(|place| own.found(sentence.range().location + place.location, place.length)) else { continue };
            let note = detail.objectForKey(note).and_then(|note| note.downcast::<NSString>().ok()).map(|note| note.to_string()).unwrap_or_default();
            let instead = detail.objectForKey(instead).and_then(|words| words.downcast::<NSArray>().ok());
            let instead = instead.iter().flat_map(|words| words.iter()).filter_map(|word| word.downcast::<NSString>().ok()).map(|word| word.to_string().into()).take(5);
            all.push(Advice { range, note: note.split_whitespace().collect::<Vec<_>>().join(" ").into(), instead: instead.collect() });
        }
        all
    }

    impl SpellChecker for Checker {
        fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
            self.find(text)
        }

        fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
            let string = NSString::from_str(&marks::strip(word));
            let guesses =
                NSSpellChecker::sharedSpellChecker().guessesForWordRange_inString_language_inSpellDocumentWithTag(NSRange::new(0, string.length()), &string, self.language.borrow().as_deref(), 0);
            guesses.map(|guesses| guesses.iter().take(5).map(|guess| guess.to_string().into()).collect()).unwrap_or_default()
        }

        fn learn(&self, word: &str, cx: &mut App) {
            let (checker, word) = (NSSpellChecker::sharedSpellChecker(), NSString::from_str(&marks::strip(word)));
            // What a test drives must not reach the user's own dictionary: there the word is known until the app quits.
            if cfg!(feature = "driver") {
                checker.ignoreWord_inSpellDocumentWithTag(&word, 0);
            } else {
                checker.learnWord(&word);
            }
            cx.default_global::<Words>();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use betterletter_core::marks;

    use super::Own;

    #[test]
    fn a_spared_word_is_not_wrong() {
        let own = Own::of("wrod i zdnaie", true);
        let spared = BTreeSet::from(["wrod".to_string()]);
        assert_eq!((own.wrong(0, 4, &spared), own.wrong(7, 6, &spared)), (None, Some(7..13)));
    }

    #[test]
    fn a_word_is_found_again_after_letters_that_take_two_units() {
        // "żółć" takes two bytes a letter and one unit, the smile four bytes and two units.
        let text = "żółć 🙂 wrod";
        assert_eq!(super::bytes(text, 8, 4).map(|range| &text[range]), Some("wrod"));
        assert_eq!(super::bytes(text, 0, 4).map(|range| &text[range]), Some("żółć"));
        assert_eq!(super::bytes(text, 9, 9), None);
    }

    #[test]
    fn only_the_own_words_are_read_and_found_where_they_stand() {
        let html = "<div>To jest <b>waż</b>ne, <b>bardoz</b>.</div><blockquote>cytta</blockquote><pre>let x</pre><div><a href=\"https://example.org\">stronna</a> i <code>kod</code></div>";
        let text = &marks::from_html(html);
        let own = Own::of(text, false);
        assert_eq!(own.text, "To jest ważne, bardoz.\n\n\nstronna i ");
        for word in ["bardoz", "stronna", "To jest "] {
            let at = own.text.find(word).unwrap();
            assert_eq!(&text[own.there(at..at + word.len())], word);
        }
        // A word with a mark in its middle has it inside.
        let at = own.text.find("ważne").unwrap();
        let there = &text[own.there(at..at + "ważne".len())];
        assert!(there.len() > "ważne".len() && marks::strip(there) == "ważne");
        // Without marks a star is a star; what is quoted is still someone else's.
        assert_eq!(Own::of("a **b**\n> c\nd", true).text, "a **b**\n\nd");
    }
}
