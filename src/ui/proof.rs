//! Reads a text along with whoever writes it: a line under each word that is spelled wrong, and another under what the
//! grammar has something against. The kit's field for whole texts knows the first only when its menu is called up.

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, InputEvent, TextDecoration, TextDecorationCollection};
use gpui_kit::*;

use crate::settings::Settings;
use crate::spelling::{self, Advice, Read, Words, Writing};

/// How long the keys rest before the text is read again: half a word is always wrong.
const PAUSE: Duration = Duration::from_millis(400);

pub struct Proof {
    text: WeakEntity<EditorState>,
    writing: Writing,
    wrong: TextDecorationCollection,
    odd: TextDecorationCollection,
    read: Read,
    /// The text changed since. The lines went along with their words, but only the field knows where to.
    stale: bool,
    /// The lines as they were drawn last. The field tells of each new set, also of the same, and is heard here again.
    drawn: Option<[Vec<TextDecoration>; 2]>,
    waiting: Task<()>,
    _subscriptions: [Subscription; 5],
}

impl Proof {
    pub fn new(text: &Entity<EditorState>, writing: Writing, cx: &mut App) -> Entity<Proof> {
        let mut marks = || text.update(cx, |text, cx| text.create_decorations_collection(Vec::new(), cx));
        let (wrong, odd) = (marks(), marks());
        cx.new(|cx| {
            let subscriptions = [
                cx.subscribe(text, |this: &mut Proof, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.read_after(PAUSE, cx);
                    }
                }),
                // The caret has left a word that was still being typed.
                cx.observe(text, |this, _, cx| this.mark(cx)),
                cx.observe_global::<Settings>(|this, cx| this.read_after(PAUSE, cx)),
                cx.observe_global::<Words>(|this, cx| this.read_after(Duration::ZERO, cx)),
                cx.observe_global::<gpui_kit::component::Theme>(Proof::mark),
            ];
            let mut proof = Proof { text: text.downgrade(), writing, wrong, odd, read: Read::default(), stale: true, drawn: None, waiting: Task::ready(()), _subscriptions: subscriptions };
            proof.read_after(PAUSE, cx);
            proof
        })
    }

    /// What there is to say about the grammar at this place of the text.
    pub fn advice(&self, at: usize) -> Option<&Advice> {
        self.read.advice.iter().find(|advice| !self.stale && advice.range.start <= at && at <= advice.range.end)
    }

    /// Reads the text once the user has paused for so long.
    fn read_after(&mut self, pause: Duration, cx: &mut Context<Proof>) {
        self.stale = true;
        self.waiting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let Ok(Some(heard)) = this.update(cx, |this, cx| this.ask(cx)) else { return };
            if let Ok(read) = heard.recv().await {
                let _ = this.update(cx, |this, cx| {
                    (this.read, this.stale, this.drawn) = (read, false, None);
                    this.mark(cx);
                });
            }
        });
    }

    fn ask(&self, cx: &App) -> Option<async_channel::Receiver<Read>> {
        let settings = cx.global::<Settings>();
        let text = self.text.upgrade()?.read(cx).value();
        let wanted = if self.writing.is_checked(cx) { text.as_ref() } else { "" };
        Some(spelling::read(wanted, &self.writing, settings.grammar))
    }

    fn mark(&mut self, cx: &mut Context<Proof>) {
        let Some(text) = self.text.upgrade().filter(|_| !self.stale) else { return };
        let (caret, chosen) = (text.read(cx).cursor(), text.read(cx).selected_range());
        // The word before the caret may not be all there yet.
        let typed = |range: &Range<usize>| chosen.is_empty() && range.end == caret;
        let line = |range: &Range<usize>, color: Hsla| {
            TextDecoration::new(range.clone(), HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: true }), ..Default::default() })
        };
        let (red, blue) = (cx.theme().danger, cx.theme().info);
        let lines = [self.read.wrong.iter().filter(|range| !typed(range)).map(|range| line(range, red)).collect(), self.read.advice.iter().map(|advice| line(&advice.range, blue)).collect::<Vec<_>>()];
        if self.drawn.as_ref() != Some(&lines) {
            self.drawn = Some(lines.clone());
            for (marks, lines) in [&self.wrong, &self.odd].into_iter().zip(lines) {
                marks.set(lines, cx);
            }
        }
    }
}
