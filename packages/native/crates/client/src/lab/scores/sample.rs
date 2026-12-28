//! Made-up finished sessions, so the demos have a board worth looking at. The app says they are made up.

use super::*;

const DAY: f64 = 86_400_000.0;

const FLASH: &str = "deepseek-v4.1-flash";
const MUSE: &str = "muse-ember-1.1";
const SONNET: &str = "claude-sonnet-4.5";
const KIMI: &str = "kimi-k2.5";
const MINI: &str = "gpt-5.2-mini";

type Past = (Kind, &'static str, f64, f64, f64, How, &'static str);

/// Kind, model, days ago, cost, minutes, how it went, request.
#[rustfmt::skip]
const PAST: &[Past] = &[
    (Kind::Fix, FLASH, 6.0, 0.11, 5.0, How::Checked, "Fix the time zone bug in arrivals"),
    (Kind::Fix, FLASH, 9.0, 0.08, 4.0, How::Checked, "Fix the crash when a berth has no photo"),
    (Kind::Fix, FLASH, 13.0, 0.14, 7.0, How::Checked, "Fix the wrong total on split invoices"),
    (Kind::Fix, FLASH, 17.0, 0.09, 4.0, How::Finished, "Fix the broken link in the welcome mail"),
    (Kind::Fix, SONNET, 7.0, 0.52, 9.0, How::Checked, "Fix the stuck loading state on the map"),
    (Kind::Fix, SONNET, 12.0, 0.61, 11.0, How::StillBroken, "Fix the flaky sign-in on Safari"),
    (Kind::Fix, SONNET, 20.0, 0.44, 8.0, How::Failed, "Fix the double scroll bar"),
    (Kind::Fix, KIMI, 15.0, 0.22, 12.0, How::StillBroken, "Fix the wrong tide on leap days"),
    (Kind::Feature, MUSE, 5.0, 0.74, 14.0, How::Checked, "Add a waiting list for full marinas"),
    (Kind::Feature, MUSE, 8.0, 0.92, 19.0, How::Checked, "Add CSV export for bookings"),
    (Kind::Feature, MUSE, 16.0, 0.66, 12.0, How::Finished, "Add coupons to the checkout"),
    (Kind::Feature, FLASH, 10.0, 0.17, 9.0, How::StillBroken, "Add a reminder the day before arrival"),
    (Kind::Feature, FLASH, 18.0, 0.21, 11.0, How::Stopped, "Add group bookings"),
    (Kind::Feature, FLASH, 22.0, 0.15, 8.0, How::Checked, "Add a note to a booking"),
    (Kind::Feature, SONNET, 11.0, 0.81, 13.0, How::Checked, "Add saved searches"),
    (Kind::Ui, SONNET, 6.5, 0.48, 9.0, How::Liked, "Redesign the empty state of the calendar"),
    (Kind::Ui, SONNET, 14.0, 0.57, 10.0, How::Finished, "Redesign the berth card"),
    (Kind::Ui, SONNET, 19.0, 0.39, 7.0, How::Liked, "Dark mode for the price table"),
    (Kind::Ui, MUSE, 9.5, 0.71, 13.0, How::StillBroken, "Make the filter bar responsive"),
    (Kind::Ui, MUSE, 21.0, 0.63, 12.0, How::Finished, "Animate the booking steps"),
    (Kind::Ui, KIMI, 23.0, 0.19, 9.0, How::Stopped, "Redesign the sidebar"),
    (Kind::Tests, KIMI, 4.0, 0.16, 8.0, How::Checked, "Write tests for the refund rules"),
    (Kind::Tests, KIMI, 7.5, 0.18, 9.0, How::Checked, "Add tests for the tide parser"),
    (Kind::Tests, KIMI, 13.5, 0.12, 6.0, How::Checked, "Write tests for the coupon codes"),
    (Kind::Tests, FLASH, 11.5, 0.07, 5.0, How::Checked, "Write tests for the slug helper"),
    (Kind::Tests, FLASH, 24.0, 0.09, 6.0, How::Failed, "Add tests for the webhook retries"),
    (Kind::Docs, MINI, 8.5, 0.04, 3.0, How::Finished, "Document the import format"),
    (Kind::Docs, MINI, 19.5, 0.05, 3.0, How::Liked, "Update the README"),
    (Kind::Docs, FLASH, 14.5, 0.06, 4.0, How::Finished, "Write the changelog for 2.4"),
    (Kind::Explain, MUSE, 3.0, 0.21, 4.0, How::Liked, "How does the price rule engine work?"),
    (Kind::Explain, KIMI, 12.5, 0.08, 5.0, How::Finished, "Compare our two date libraries"),
    (Kind::Explain, MINI, 25.0, 0.03, 2.0, How::StillBroken, "Why is the staging build slow?"),
];

#[derive(Clone, Copy)]
enum How {
    Checked,
    Finished,
    Liked,
    StillBroken,
    Stopped,
    Failed,
}

pub fn past(now: Millis) -> Vec<Facts> {
    let session = |(ix, (kind, model, days, cost, minutes, how, title)): (usize, &Past)| {
        let provider = match *model {
            SONNET => "anthropic",
            MINI => "openai",
            _ => "opencode-go",
        };
        let reason = |good: bool, text: &str| Reason { good, text: text.into() };
        let done = || reason(true, "It finished.");
        let (odds, reasons) = match how {
            How::Checked => (0.9, vec![done(), reason(true, "The last check passed.")]),
            How::Finished => (0.75, vec![done()]),
            How::Liked => (0.95, vec![done(), reason(true, "You wrote \"looks good\".")]),
            How::StillBroken => {
                (0.35, vec![done(), reason(false, "You wrote \"still broken\" after it had finished.")])
            }
            How::Stopped => (0.3, vec![reason(false, "It was stopped before the end.")]),
            How::Failed => (0.08, vec![reason(false, "It ended with an error.")]),
        };
        Facts {
            session: format!("ses_sample_{ix}"),
            title: (*title).into(),
            ended: now - days * DAY,
            kind: *kind,
            kind_why: classify(title, "", None).1,
            models: vec![Share {
                model: ModelRef { id: (*model).into(), provider: provider.into(), variant: None },
                steps: (*minutes as u32).max(2),
            }],
            odds,
            reasons,
            cost: *cost,
            minutes: *minutes,
            tokens: minutes * 41_000.0,
            steps: (*minutes as u32).max(2),
            ..Default::default()
        }
    };
    PAST.iter().enumerate().map(session).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_read_as_the_kind_they_claim() {
        for (kind, .., title) in PAST {
            assert_eq!(classify(title, "", None).0, *kind, "{title}");
        }
    }

    #[test]
    fn samples_fill_a_board_with_clear_and_open_rows() {
        let mut book = Book { version: VERSION, ..Default::default() };
        book.facts.extend(past(40.0 * DAY).into_iter().map(|facts| (facts.session.clone(), facts)));
        let board = Board::new(&book, None);
        assert_eq!((board.columns.len(), board.rows.len()), (5, 6));
        let fix = board.row(Kind::Fix).unwrap();
        assert!(board.leader(fix, Lens::Odds).unwrap().1, "{}", board.headline(fix, Lens::Odds));
        assert!(board.rows.iter().any(|row| !board.leader(row, Lens::Odds).unwrap().1));
        assert!(!board.ideas().is_empty());
        for row in &board.rows {
            for lens in Lens::ALL {
                println!("{}", board.headline(row, lens));
            }
        }
        board.ideas().iter().take(4).for_each(|idea| println!("{}", idea.text));
    }
}
