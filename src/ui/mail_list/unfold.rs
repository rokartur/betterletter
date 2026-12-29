//! Conversations unfolded in the list: under the line of one stand its messages, each on a line of its own.

use std::collections::HashSet;
use std::time::Instant;

use betterletter_core::ThreadId;
use gpui_kit::*;

use super::MailList;

/// Which conversations are unfolded: those the user unfolded, or all but the ones they folded since.
#[derive(Clone, Default)]
pub struct Unfolded {
    all: bool,
    others: HashSet<ThreadId>,
}

impl Unfolded {
    pub fn has(&self, thread: ThreadId) -> bool {
        self.all != self.others.contains(&thread)
    }

    fn set(&mut self, thread: ThreadId, open: bool) {
        if open == self.all {
            self.others.remove(&thread);
        } else {
            self.others.insert(thread);
        }
    }
}

impl MailList {
    /// Shows the messages of these conversations under their lines, or takes them away.
    pub fn unfold(&mut self, threads: &[ThreadId], open: bool, window: &mut Window, cx: &mut Context<MailList>) {
        threads.iter().for_each(|thread| self.unfolded.set(*thread, open));
        self.refold(window, cx);
    }

    /// The same for every conversation, those too that come later.
    pub fn unfold_all(&mut self, open: bool, window: &mut Window, cx: &mut Context<MailList>) {
        self.unfolded = Unfolded { all: open, others: HashSet::new() };
        self.refold(window, cx);
    }

    fn refold(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let rows = self.state.read(cx).delegate();
        // The choice goes from a message whose line goes to its conversation.
        let mut keys: Vec<i64> = Vec::with_capacity(self.chosen.len());
        for key in &self.chosen {
            let folded = rows.find(*key).and_then(|ix| rows.line(ix)).filter(|line| line.part && !self.unfolded.has(line.conversation.thread));
            let key = folded.map_or(*key, |line| line.conversation.thread);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if keys != self.chosen {
            self.expected = Some((keys, Instant::now()));
        }
        self.read_now(window, cx);
    }

    /// The right key: unfolds what is chosen, and from a conversation that is unfolded goes to its first message.
    pub fn unfold_chosen(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let folded = self.chosen_threads(false, cx);
        if !folded.is_empty() {
            self.unfold(&folded, true, window, cx);
        } else if self.chosen.len() == 1 && !self.chosen_threads(true, cx).is_empty() {
            self.step(1, window, cx);
        }
    }

    /// The left key: goes from a message to its conversation, and folds that.
    pub fn fold_chosen(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let open = self.chosen_threads(true, cx);
        if !open.is_empty() {
            return self.unfold(&open, false, window, cx);
        }
        let rows = self.state.read(cx).delegate();
        if let Some(line) = self.chosen.first().and_then(|key| rows.line(rows.find(*key)?)).filter(|line| line.part) {
            self.choose(line.conversation.thread, window, cx);
        }
    }

    /// The chosen conversations that are unfolded, or those that could be.
    fn chosen_threads(&self, open: bool, cx: &App) -> Vec<ThreadId> {
        let rows = self.state.read(cx).delegate();
        self.chosen.iter().filter_map(|key| rows.line(rows.find(*key)?)).filter(|line| line.open == Some(open)).map(|line| line.conversation.thread).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Unfolded;

    #[test]
    fn one_folded_after_all_were_unfolded_stays_so() {
        let mut unfolded = Unfolded::default();
        unfolded.set(1, true);
        unfolded.set(2, false);
        assert_eq!([1, 2, 3].map(|thread| unfolded.has(thread)), [true, false, false]);
        unfolded = Unfolded { all: true, ..Unfolded::default() };
        unfolded.set(2, false);
        assert_eq!([1, 2, 3].map(|thread| unfolded.has(thread)), [true, false, true]);
        unfolded.set(2, true);
        assert!(unfolded.has(2) && unfolded.others.is_empty());
    }
}
