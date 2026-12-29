//! Asks for a day and a time: when to be reminded, when a message leaves.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::time_field::{HourCycle, TimePrecision};
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::*;
use jiff::ToSpan as _;

use crate::ui::dialog::failure;
use crate::{dates, tr, ui};

/// `done` gets the time as seconds since 1970, and only one that is still to come.
pub fn ask(title: SharedString, ok: SharedString, window: &mut Window, cx: &mut App, done: impl Fn(i64, &mut Window, &mut App) + 'static) {
    let now = dates::now();
    let start = now.saturating_add(1.day()).datetime().date().at(9, 0, 0, 0);
    let today = now.date();
    let zone = now.time_zone().clone();
    let state = cx.new(|cx| {
        let mut state = DatePickerState::new(window, cx)
            .date_formatter(move |own| own.start().and_then(|at| at.to_zoned_datetime(zone.clone()).ok()).map(|at| dates::full(at.timestamp().as_second(), &zone)).unwrap_or_default())
            .time_precision(TimePrecision::Minute)
            .hour_cycle(if dates::whole_day() { HourCycle::H23 } else { HourCycle::H12 })
            .first_day_of_week(dates::first_weekday())
            .disabled_matcher(move |day: &jiff::civil::Date| *day < today);
        state.set_date_time(start, window, cx);
        state
    });
    let (past, done) = (Rc::new(Cell::new(false)), Rc::new(done));
    window.open_dialog(cx, move |dialog, window, cx| {
        let accept = {
            let (state, past, done, zone) = (state.clone(), past.clone(), done.clone(), now.time_zone().clone());
            move |window: &mut Window, cx: &mut App| {
                let at = state.read(cx).date_time().start().and_then(|at| at.to_zoned_datetime(zone.clone()).ok()).map(|at| at.timestamp().as_second());
                let Some(at) = at.filter(|at| *at > betterletter_core::oauth::now()) else {
                    past.set(true);
                    window.refresh();
                    return false;
                };
                // Once this dialog is gone, so that the next one can open.
                let done = done.clone();
                window.defer(cx, move |window, cx| done(at, window, cx));
                true
            }
        };
        let clicked = accept.clone();
        let wrong = failure(past.get().then(|| tr!("later.past")), window, cx);
        ui::dialog(dialog, &title, px(400.), cx).child(v_flex().child(DatePicker::new(&state)).children(wrong)).on_ok(move |_, window, cx| accept(window, cx)).footer(ui::buttons(ok.clone(), clicked))
    });
}
