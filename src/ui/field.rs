//! Text fields with a menu in the looks of every other one of the app. The kit would call up one of the system's, which
//! has none of the app's icons and stands over whatever is on the screen until someone shuts it.

use std::ops::Range;
use std::rc::Rc;

use betterletter_core::marks;
use gpui_kit::base::input::InputBaseState;
use gpui_kit::component::input::{
    Copy, CorrectSpelling, Cut, Editor, EditorState, GutterStyle, Input, InputEvent, InputMode, InputModeKind, InputState, LearnSpelling, Misspelling, Paste, SelectAll, Textarea, TextareaState,
};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable, Size};
use gpui_kit::*;

use super::icons::AppIcon;
use super::{Proof, TEXT, in_menu};
use crate::spelling::{Advice, Writing};
use crate::tr;

/// Longer than this, it is no word to look up in a dictionary.
const WORD: usize = 48;

type More = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// @rokartur/ui's input: `control-md` high, 12 px side padding, `text-sm`. The kit's medium size has the height and padding.
pub fn input(state: &Entity<InputState>) -> Field<Input, InputMode> {
    Field::new(Input::new(state), state).text_size(TEXT)
}

/// A field of several lines, for a few words.
pub fn textarea(state: &Entity<TextareaState>) -> Field<Textarea, gpui_kit::component::input::TextareaMode> {
    Field::new(Textarea::new(state), state).text_size(TEXT)
}

/// A field for a whole text, without the room of the line numbers it does not have.
pub fn editor(state: &Entity<EditorState>) -> Field<Editor, gpui_kit::component::input::EditorMode> {
    Field::new(Editor::new(state).gutter_style(GutterStyle::default().with_gap(px(0.))).appearance(false).bordered(false), state)
}

/// Whether the keyboard has left a field for good, and not only for the menu of the field itself.
pub fn left<M: InputModeKind>(field: &Entity<InputBaseState<M>>, event: &InputEvent, window: &Window, cx: &App) -> bool {
    matches!(event, InputEvent::Blur) && !field.read(cx).has_selection_focus(window, cx)
}

/// The kinds of text field the kit has.
pub trait Kind: IntoElement + Styled + 'static {
    fn on_menu(self, call: impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static) -> Self;
}

impl Kind for Input {
    fn on_menu(self, call: impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static) -> Self {
        self.context_menu(call)
    }
}

impl Kind for Textarea {
    fn on_menu(self, call: impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static) -> Self {
        self.context_menu(call)
    }
}

impl Kind for Editor {
    fn on_menu(self, call: impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static) -> Self {
        self.context_menu(call)
    }
}

#[derive(IntoElement)]
pub struct Field<K: Kind, M: InputModeKind> {
    kit: K,
    state: Entity<InputBaseState<M>>,
    more: Option<More>,
    writing: Option<Writing>,
    proof: Option<Entity<Proof>>,
}

impl<K: Kind, M: InputModeKind> Field<K, M> {
    fn new(kit: K, state: &Entity<InputBaseState<M>>) -> Self {
        Field { kit, state: state.clone(), more: None, writing: None, proof: None }
    }

    /// Sets what the kit's own field has to say about.
    pub fn look(mut self, look: impl FnOnce(K) -> K) -> Self {
        self.kit = look(self.kit);
        self
    }

    /// What the menu of this field offers after what every text can do.
    pub fn more(mut self, more: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> Self {
        self.more = Some(Rc::new(more));
        self
    }

    /// The message this is a part of: a word can be right in it that is wrong elsewhere.
    pub fn writing(mut self, writing: Writing) -> Self {
        self.writing = Some(writing);
        self
    }

    /// What reads its text along. What that has against some words is in their menu.
    pub fn proof(mut self, proof: &Entity<Proof>) -> Self {
        self.proof = Some(proof.clone());
        self
    }
}

impl Field<Input, InputMode> {
    pub fn aria_label(self, name: impl Into<SharedString>) -> Self {
        self.look(|field| field.aria_label(name))
    }

    pub fn prefix(self, prefix: impl IntoElement) -> Self {
        self.look(|field| field.prefix(prefix))
    }

    pub fn suffix(self, suffix: impl IntoElement) -> Self {
        self.look(|field| field.suffix(suffix))
    }

    pub fn cleanable(self, cleanable: bool) -> Self {
        self.look(|field| field.cleanable(cleanable))
    }

    pub fn mask_toggle(self) -> Self {
        self.look(Input::mask_toggle)
    }

    pub fn disabled(self, disabled: bool) -> Self {
        self.look(|field| field.disabled(disabled))
    }

    /// Without the box around it.
    pub fn bare(self) -> Self {
        self.look(|field| field.appearance(false))
    }
}

impl<K: Kind, M: InputModeKind> Styled for Field<K, M> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.kit.style()
    }
}

impl<K: Kind + Sizable, M: InputModeKind> Sizable for Field<K, M> {
    fn with_size(self, size: impl Into<Size>) -> Self {
        self.look(|field| field.with_size(size))
    }
}

/// The menu that is open over a field, and where.
#[derive(Default)]
struct Opened {
    menu: Option<(Entity<PopupMenu>, gpui_kit::Point<Pixels>)>,
    _closed: Option<Subscription>,
}

impl<K: Kind, M: InputModeKind> RenderOnce for Field<K, M> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let opened = window.use_keyed_state(("field-menu", self.state.entity_id()), cx, |_, _| Opened::default());
        let menu = opened.read(cx).menu.clone();
        let (state, more, writing, proof) = (self.state, self.more, self.writing, self.proof);
        let field = self.kit.on_menu(move |none, window, cx| {
            open(&opened, &state, more.as_ref(), writing.as_ref(), proof.as_ref(), window, cx);
            none
        });
        Over { field: field.into_any_element(), menu }
    }
}

fn open<M: InputModeKind>(
    opened: &Entity<Opened>,
    state: &Entity<InputBaseState<M>>,
    more: Option<&More>,
    writing: Option<&Writing>,
    proof: Option<&Entity<Proof>>,
    window: &mut Window,
    cx: &mut App,
) {
    let field = state.read(cx);
    let (able, keyboard, pointer) = (field.context_menu_capabilities(), field.focus_handle(cx), field.context_menu_hit().map(|_| window.mouse_position()));
    // Called up by a key, it opens under the caret.
    let caret = field.range_to_bounds(&(field.cursor()..field.cursor())).map(|caret| caret.bottom_left());
    let at = pointer.or(caret).unwrap_or_else(|| field.input_bounds().bottom_left());
    let wrong = field.context_menu_misspelling(cx).filter(|wrong| is_under(field, &wrong.range, pointer));
    let offset = field.context_menu_offset().unwrap_or(field.cursor());
    let advice = proof.and_then(|proof| proof.read(cx).advice(offset)).filter(|advice| is_under(field, &advice.range, pointer)).cloned();
    let look_up = if able.is_masked() { None } else { word(field, pointer) };
    let more = more.cloned();
    let menu = PopupMenu::build(window, cx, |menu, window, cx| {
        let editable = !able.is_disabled() && !able.is_readonly();
        let mut menu = spelling(menu.min_w(px(200.)).action_context(keyboard), wrong.as_ref(), writing);
        if let Some(advice) = advice.filter(|_| editable) {
            menu = grammar(menu, state, advice);
        }
        if let Some((words, at)) = look_up {
            menu = menu.item(look_up_item(words, at)).separator();
        }
        if editable {
            menu = menu.item(PopupMenuItem::new(tr!("menu.cut")).icon(in_menu(AppIcon::Scissors)).disabled(!able.is_copyable()).action(Box::new(Cut)));
        }
        menu = menu.item(PopupMenuItem::new(tr!("menu.copy")).icon(in_menu(IconName::Copy)).disabled(!able.is_copyable()).action(Box::new(Copy)));
        if editable {
            menu = menu.item(PopupMenuItem::new(tr!("menu.paste")).icon(in_menu(AppIcon::ClipboardPaste)).action(Box::new(Paste)));
        }
        if let Some(more) = &more {
            menu = more(menu, window, cx);
        }
        menu.separator().item(PopupMenuItem::new(tr!("menu.select_all")).icon(in_menu(AppIcon::SquareDashedText)).action(Box::new(SelectAll)))
    });
    // The field asks right after this who has the keyboard now, and keeps its selection drawn for it.
    menu.focus_handle(cx).focus(window, cx);
    let closed = window.subscribe(&menu, cx, {
        let opened = opened.downgrade();
        move |_, _: &DismissEvent, window, cx| {
            let _ = opened.update(cx, |opened, _| opened.menu = None);
            window.refresh();
        }
    });
    opened.update(cx, |opened, _| *opened = Opened { menu: Some((menu, at)), _closed: Some(closed) });
    window.refresh();
}

/// What can be done about a word that is spelled wrong.
fn spelling(mut menu: PopupMenu, wrong: Option<&Misspelling>, writing: Option<&Writing>) -> PopupMenu {
    let Some(wrong) = wrong else { return menu };
    let icon = || in_menu(AppIcon::SpellCheck);
    if wrong.guesses.is_empty() {
        menu = menu.item(PopupMenuItem::new(tr!("field.no_guesses")).icon(icon()).disabled(true));
    }
    for guess in &wrong.guesses {
        menu = menu.item(PopupMenuItem::new(guess.clone()).icon(icon()).action(Box::new(CorrectSpelling { replacement: guess.clone() })));
    }
    if let Some(writing) = writing.cloned() {
        let word = wrong.word.clone();
        menu = menu.item(PopupMenuItem::new(tr!("field.spare")).icon(in_menu(IconName::EyeOff)).on_click(move |_, _, cx| writing.spare(&word, cx)));
    }
    menu.item(PopupMenuItem::new(tr!("field.learn", word = marks::strip(&wrong.word))).icon(in_menu(AppIcon::BookPlus)).action(Box::new(LearnSpelling))).separator()
}

/// What the system says about the grammar of some words, and what it would write instead.
fn grammar<M: InputModeKind>(mut menu: PopupMenu, state: &Entity<InputBaseState<M>>, advice: Advice) -> PopupMenu {
    let note = advice.note;
    menu = menu.item(PopupMenuItem::element(move |_, cx| div().max_w(px(280.)).py_1().whitespace_normal().text_color(cx.theme().muted_foreground).child(note.clone())).disabled(true));
    for words in advice.instead {
        let (state, range, label) = (state.clone(), advice.range.clone(), words.clone());
        let change = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            state.update(cx, |field, cx| {
                field.set_selected_range(range.clone(), cx);
                field.replace(words.clone(), window, cx);
            });
        };
        menu = menu.item(PopupMenuItem::new(label).icon(in_menu(IconName::Check)).on_click(change));
    }
    menu.separator()
}

/// What the system's dictionary knows of `words`, which stand with their left end at `at`.
pub fn look_up_item(words: SharedString, at: gpui_kit::Point<Pixels>) -> PopupMenuItem {
    PopupMenuItem::new(tr!("field.look_up", words = words)).icon(in_menu(AppIcon::BookA)).on_click(move |_, window, _| {
        #[cfg(target_os = "macos")]
        crate::native::look_up(&words, at, window);
        #[cfg(not(target_os = "macos"))]
        let _ = (&words, at, window);
    })
}

/// Whether there is a dictionary to ask.
pub const DICTIONARY: bool = cfg!(target_os = "macos");

/// Whether these are words a dictionary may know.
pub fn is_word(words: &str) -> bool {
    let of_words = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '\'' | '’' | '-');
    words.len() <= WORD && words.chars().all(of_words) && words.chars().any(char::is_alphabetic) && words.split_whitespace().count() <= 4
}

/// Whether the pointer is on this part of a text. The field gives the nearest letter for every place in it, also for one
/// far from any.
fn is_under<M: InputModeKind>(field: &InputBaseState<M>, range: &Range<usize>, pointer: Option<gpui_kit::Point<Pixels>>) -> bool {
    pointer.is_none_or(|pointer| field.range_to_bounds(range).is_some_and(|bounds| bounds.contains(&pointer)))
}

/// The words chosen in a field, or the one the menu was called up on, and where they stand.
fn word<M: InputModeKind>(field: &InputBaseState<M>, pointer: Option<gpui_kit::Point<Pixels>>) -> Option<(SharedString, gpui_kit::Point<Pixels>)> {
    let text = field.value();
    let mut range = field.selected_range();
    if range.is_empty() {
        range = word_at(&text, field.context_menu_offset()?);
        if !is_under(field, &range, pointer) {
            return None;
        }
    }
    // Marks between the letters are no letters.
    let words = marks::strip(text.get(range.clone())?);
    let words = words.trim();
    // The baseline is about a quarter of the line above its lower edge.
    let at = field.range_to_bounds(&range).map(|bounds| point(bounds.left(), bounds.bottom() - bounds.size.height * 0.25))?;
    (DICTIONARY && is_word(words)).then(|| (words.to_string().into(), at))
}

/// The word around a place in a text; empty between words.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let of_word = |c: &char| c.is_alphanumeric() || marks::is_mark(*c) || matches!(c, '\'' | '’' | '-');
    let Some((before, after)) = text.split_at_checked(at) else { return at..at };
    let start = at - before.chars().rev().take_while(of_word).map(char::len_utf8).sum::<usize>();
    let end = at + after.chars().take_while(of_word).map(char::len_utf8).sum::<usize>();
    start..end
}

/// A field with its menu over everything, which takes no room of its own.
struct Over {
    field: AnyElement,
    menu: Option<(Entity<PopupMenu>, gpui_kit::Point<Pixels>)>,
}

impl Element for Over {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.field.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.field.prepaint(window, cx);
        let (menu, at) = self.menu.take()?;
        let layer = gpui_kit::base::layer_priority(gpui_kit::base::POPUP_PRIORITY);
        // What lies behind an open menu stays where it is.
        let still = div().w(window.viewport_size().width).h(window.viewport_size().height).on_scroll(|_, _, cx| cx.stop_propagation());
        let menu = deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(layer);
        let menu = if gpui_kit::base::popups_beyond_window(cx) { menu.beyond_window() } else { menu };
        let mut over = div().child(deferred(anchored().child(still)).with_priority(layer)).child(menu).into_any_element();
        over.prepaint_as_root(bounds.origin, window.viewport_size().into(), window, cx);
        Some(over)
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), over: &mut Option<AnyElement>, window: &mut Window, cx: &mut App) {
        self.field.paint(window, cx);
        if let Some(over) = over {
            over.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_word, word_at};

    #[test]
    fn a_word_ends_where_its_letters_do() {
        let text = "Zażółć gęślą, it’s pół-żart";
        let of = |at: usize| &text[word_at(text, at)];
        assert_eq!(of(0), "Zażółć");
        assert_eq!(of(text.find("gęś").unwrap() + 1), "gęślą");
        assert_eq!(of(text.find("’").unwrap()), "it’s");
        assert_eq!(of(text.len()), "pół-żart");
        assert_eq!(of(text.find(", ").unwrap() + 1), "");
        // Inside a letter there is no word to find.
        assert!(word_at(text, 3).is_empty());
    }

    #[test]
    fn only_a_few_words_are_worth_a_dictionary() {
        assert!(is_word("piece of cake"));
        assert!(!is_word("2026"));
        assert!(!is_word("one\ntwo"));
        assert!(!is_word("done. Ann, will"));
        assert!(!is_word("a whole sentence is nothing to look up"));
    }
}
