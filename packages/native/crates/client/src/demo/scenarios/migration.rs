//! A big, boring change split over many agents: forty files move from one database call to another.

use super::kit::{self, Actor, Edit, HOME, Story, change};
use super::{Beat, Id, Millis, Scenario, Seed};

pub const SCENARIO: Option<Scenario> = Some(Scenario {
    id: "migration",
    title: "Move 40 files to the new API",
    about: "Seven agents change forty files in two waves while a reviewer checks their work and finds one real mistake.",
    seed,
    script,
    reply,
});

/// File, line, function and query. A name in braces is a value the query takes.
type Call = (&'static str, u32, &'static str, &'static str);

const BERTHS: &[Call] = &[
    ("src/berths/berth-repository.ts", 18, "findBerth(id: string)", "select * from berths where id = {id}"),
    (
        "src/berths/availability.ts",
        9,
        "takenBerths(night: Date)",
        "select berth_id from bookings where night = {night}",
    ),
    ("src/berths/mooring-rates.ts", 22, "ratesFor(marina: string)", "select * from rates where marina_id = {marina}"),
    (
        "src/berths/marina-map.ts",
        31,
        "berthPins(marina: string)",
        "select id, x, y from berths where marina_id = {marina}",
    ),
    SORTED,
    ("src/berths/berth-photos.ts", 12, "photosOf(berth: string)", "select * from photos where berth_id = {berth}"),
    (
        "src/berths/seasonal-pricing.ts",
        27,
        "season(day: Date)",
        "select * from seasons where {day} between starts and ends",
    ),
    ("src/berths/berth-access.ts", 15, "accessCode(berth: string)", "select code from gates where berth_id = {berth}"),
];

const SORTED: Call =
    ("src/berths/berth-search.ts", 40, "searchBerths(column: string)", "select * from berths order by {column}");

const BOOKINGS: &[Call] = &[
    ("src/bookings/booking-repository.ts", 24, "findBooking(id: string)", "select * from bookings where id = {id}"),
    (
        "src/bookings/booking-service.ts",
        51,
        "confirm(id: string)",
        "update bookings set confirmed = true where id = {id}",
    ),
    (
        "src/bookings/booking-confirmation.ts",
        14,
        "codeFor(id: string)",
        "select code from confirmations where booking_id = {id}",
    ),
    ("src/bookings/calendar-feed.ts", 19, "feed(owner: string)", "select * from bookings where owner_id = {owner}"),
    (
        "src/bookings/waitlist.ts",
        11,
        "waitlist(berth: string)",
        "select * from waitlist where berth_id = {berth} order by joined_at, id",
    ),
    (
        "src/bookings/booking-archive.ts",
        8,
        "archive(before: Date)",
        "update bookings set archived = true where night < {before}",
    ),
    ("src/bookings/checkout-session.ts", 33, "checkout(id: string)", "select * from checkouts where id = {id}"),
    (
        "src/bookings/booking-receipts.ts",
        17,
        "receipts(booking: string)",
        "select * from receipts where booking_id = {booking}",
    ),
];

const PAYMENTS: &[Call] = &[
    ("src/payments/payment-service.ts", 28, "findPayment(id: string)", "select * from payments where id = {id}"),
    ("src/payments/stripe-webhooks.ts", 47, "seen(event: string)", "select 1 from webhook_events where id = {event}"),
    (
        "src/payments/refunds.ts",
        16,
        "refundsFor(payment: string)",
        "select * from refunds where payment_id = {payment}",
    ),
    ("src/payments/invoices.ts", 21, "invoice(number: number)", "select * from invoices where number = {number}"),
    (
        "src/payments/payment-methods.ts",
        10,
        "methods(owner: string)",
        "select * from payment_methods where owner_id = {owner}",
    ),
    (
        "src/payments/payout-report.ts",
        36,
        "payouts(from: Date, to: Date)",
        "select * from payouts where day between {from} and {to}",
    ),
];

const USERS: &[Call] = &[
    ("src/users/user-repository.ts", 20, "findUser(id: string)", "select * from users where id = {id}"),
    ("src/users/user-profile.ts", 13, "profile(user: string)", "select name, photo from users where id = {user}"),
    ("src/users/preferences.ts", 9, "preferences(user: string)", "select * from preferences where user_id = {user}"),
    (
        "src/users/account-deletion.ts",
        25,
        "remove(user: string)",
        "update users set deleted_at = now() where id = {user}",
    ),
    (
        "src/users/email-verification.ts",
        18,
        "verified(email: string)",
        "select verified from emails where address = {email}",
    ),
    ("src/users/owner-onboarding.ts", 30, "steps(owner: string)", "select * from onboarding where owner_id = {owner}"),
];

const ADMIN: &[Call] = &[
    ("src/admin/berth-management.ts", 29, "close(berth: string)", "update berths set closed = true where id = {berth}"),
    (
        "src/admin/booking-management.ts",
        38,
        "cancel(id: string)",
        "update bookings set cancelled = true where id = {id}",
    ),
    ("src/admin/audit-log.ts", 11, "entries(admin: string)", "select * from audit_log where admin_id = {admin}"),
    ("src/reports/occupancy-report.ts", 23, "occupied(day: Date)", "select count(*) from bookings where night = {day}"),
    (
        "src/reports/revenue-report.ts",
        26,
        "revenue(month: Date)",
        "select sum(amount) from payments where month = {month}",
    ),
];

const JOBS: &[Call] = &[
    ("src/jobs/expiry-sweeper.ts", 17, "expired(now: Date)", "select * from holds where expires_at <= {now}"),
    ("src/jobs/stale-holds.ts", 8, "stale(before: Date)", "delete from holds where created_at < {before}"),
    (
        "src/notifications/notification-repository.ts",
        14,
        "unread(user: string)",
        "select * from notifications where user_id = {user} and read = false",
    ),
    (
        "src/notifications/device-tokens.ts",
        12,
        "tokens(user: string)",
        "select token from devices where user_id = {user}",
    ),
];

const SCRIPTS: &[Call] = &[
    (
        "src/search/search-service.ts",
        34,
        "search(words: string)",
        "select * from search_index where document @@ to_tsquery({words})",
    ),
    (
        "scripts/export-bookings.ts",
        9,
        "bookings(year: number)",
        "select * from bookings where extract(year from night) = {year}",
    ),
    (
        "scripts/prune-photos.ts",
        13,
        "orphans(before: Date)",
        "select id from photos where berth_id is null and added < {before}",
    ),
];

const GROUPS: [&[Call]; 7] = [BERTHS, BOOKINGS, PAYMENTS, USERS, ADMIN, JOBS, SCRIPTS];

fn old_call(query: &str) -> String {
    let mut text = String::new();
    let mut values = Vec::new();
    for (ix, piece) in query.split('{').enumerate() {
        let Some((name, rest)) = piece.split_once('}').filter(|_| ix > 0) else {
            text.push_str(piece);
            continue;
        };
        values.push(name);
        text.push_str(&format!("${}{rest}", values.len()));
    }
    format!("  return db.query(\"{text}\", [{}]);", values.join(", "))
}

fn new_call(query: &str) -> String {
    format!("  return db.sql`{}`;", query.replace('{', "${"))
}

/// A column cannot be passed as a value, so the old code pasted it into the text.
fn old_sorted() -> String {
    "  return db.query(\"select * from berths order by \" + column);".to_owned()
}

fn fixed_sorted() -> String {
    "  return db.sql`select * from berths order by ${db.name(column)}`;".to_owned()
}

fn swap(call: &Call, old: &str, new: &str) -> Edit {
    let (file, line, function, _) = call;
    change(file, *line, &[&format!(" export function {function} {{"), &format!("-{old}"), &format!("+{new}"), " }"])
}

fn moved(call: &Call) -> Edit {
    let old = if call.0 == SORTED.0 { old_sorted() } else { old_call(call.3) };
    swap(call, &old, &new_call(call.3))
}

fn client() -> Edit {
    change(
        "src/db/client.ts",
        21,
        &[
            "   query(text: string, values: unknown[] = []) { return pool.query(text, values); },",
            "+  sql(parts: TemplateStringsArray, ...values: unknown[]) { return run(parts, values); },",
            "+  name(identifier: string) { return new Name(identifier); },",
            " };",
        ],
    )
}

fn sort_test() -> Edit {
    change(
        "test/http/berths-api.spec.ts",
        57,
        &[
            " });",
            "+",
            "+test(\"berths can be sorted by price\", async () => {",
            "+  const berths = await get(\"/berths?sort=price\");",
            "+  expect(berths.map((berth) => berth.price)).toEqual([20, 35, 80]);",
            "+});",
        ],
    )
}

fn task(folders: &str) -> String {
    format!(
        "Move every db.query call in {folders} to db.sql. Values go inside the text as ${{value}}. Do not change what a query does. Leave other folders alone, other agents work there."
    )
}

fn story(now: Millis) -> Story {
    let mut s = Story::new(now, "move");
    let mut lead = s.actor("lead", "orchestrator", kit::muse("high"), HOME);
    let mut scout = s.actor("scout", "scout", kit::deepseek(), HOME);
    let mut movers = ["berths", "bookings", "payments", "users", "admin", "jobs", "scripts"]
        .map(|short| s.actor(short, "coder", kit::deepseek(), HOME));
    let mut reviewer = s.actor("reviewer", "reviewer", kit::muse("medium"), HOME);

    lead.open(&mut s, 0, "Move 40 files to the new API", None);
    lead.asked(
        &mut s,
        "We want to stop building queries with db.query and a list of values. Add db.sql, where the values sit inside the text, and move all the code over to it.",
    );
    lead.step(&mut s);
    lead.think(&mut s, "Before I split this up I need to know how many calls there are and which folders they are in.");
    let count = lead.delegate(
        &mut s,
        &mut scout,
        "Count the old calls",
        "Find every db.query call in src and scripts. Give the number of files for each folder.",
    );
    counted(&mut s, &mut scout);
    lead.collect(&mut s, count, &scout);
    lead.wait(4_000);
    lead.step(&mut s);
    lead.read(
        &mut s,
        "src/db/client.ts",
        48,
        "21   query(text: string, values: unknown[] = []) { return pool.query(text, values); },",
        3_000,
    );
    lead.edit(&mut s, &client(), 2_500);
    lead.say(
        &mut s,
        "`db.sql` is in `src/db/client.ts`. For a column or a table there is `db.name`, because a name cannot be passed as a value.\n\n40 files use the old call. I am splitting them by folder, so no two agents touch the same file:\n\n| Wave | Folders | Files |\n| --- | --- | --- |\n| 1 | berths, bookings, payments, users | 28 |\n| 2 | admin, reports, jobs, notifications, search, scripts | 12 |\n\nA reviewer checks wave 1 while wave 2 runs.",
    );
    lead.step(&mut s);
    let plan = [
        ("Berths: 8 files", "src/berths"),
        ("Bookings: 8 files", "src/bookings"),
        ("Payments: 6 files", "src/payments"),
        ("Users: 6 files", "src/users"),
        ("Admin and reports: 5 files", "src/admin and src/reports"),
        ("Jobs and notifications: 4 files", "src/jobs and src/notifications"),
        ("Search and scripts: 3 files", "src/search and scripts"),
    ];
    let mut open = Vec::new();
    for (mover, (title, folders)) in movers.iter_mut().zip(plan).take(4) {
        open.push(lead.delegate(&mut s, mover, title, &task(folders)));
    }
    s.opens(lead.at + 3_400);

    let [berths, bookings, payments, users, admin, jobs, scripts] = &mut movers;
    moves(&mut s, berths, BERTHS, "bun test test/http/berths-api.spec.ts", 14);
    moves(&mut s, bookings, BOOKINGS, "bun test test/http/bookings-api.spec.ts", 22);
    payments_ask(&mut s, payments);
    moves(&mut s, users, USERS, "bun test test/http/users-api.spec.ts", 11);
    for (handoff, mover) in open.drain(..).zip([&*berths, &*bookings, &*payments, &*users]) {
        lead.collect(&mut s, handoff, mover);
    }

    lead.step(&mut s);
    lead.say(&mut s, "Wave 1 is done: 28 of 40 files. Starting wave 2, and a reviewer for what is already there.");
    for (mover, (title, folders)) in [&mut *admin, &mut *jobs, &mut *scripts].into_iter().zip(plan.into_iter().skip(4))
    {
        open.push(lead.delegate(&mut s, mover, title, &task(folders)));
    }
    let review = lead.delegate(
        &mut s,
        &mut reviewer,
        "Review wave 1",
        "Read the diff of src/berths, src/bookings, src/payments and src/users. Look for queries that do something else than before. The tests pass, so look for what they do not cover.",
    );
    moves(&mut s, admin, ADMIN, "bun test test/http/router.spec.ts", 9);
    moves(&mut s, jobs, JOBS, "bun run typecheck", 0);
    moves(&mut s, scripts, SCRIPTS, "bun run typecheck", 0);
    reviewed(&mut s, &mut reviewer);
    for (handoff, mover) in open.drain(..).zip([&*admin, &*jobs, &*scripts]) {
        lead.collect(&mut s, handoff, mover);
    }
    lead.collect(&mut s, review, &reviewer);
    wrap_up(&mut s, &mut lead);
    s
}

fn counted(s: &mut Story, scout: &mut Actor) {
    scout.step(s);
    scout.grep(s, "db\\.query\\(", "src", "38 calls in 38 files", 3_000);
    scout.grep(s, "db\\.query\\(", "scripts", "2 calls in 2 files", 2_000);
    scout.step(s);
    scout.say(s, "40 files use `db.query`, one call each.");
    scout.finish(s);
}

fn moves(s: &mut Story, mover: &mut Actor, calls: &[Call], check: &str, tests: u32) {
    swaps(s, mover, calls);
    checks(s, mover, calls, check, tests);
}

fn swaps(s: &mut Story, mover: &mut Actor, calls: &[Call]) {
    mover.step(s);
    let folder = calls[0].0.rsplit_once('/').map_or("src", |(folder, _)| folder);
    let found: Vec<_> = calls.iter().map(|(file, line, ..)| format!("{file}:{}", line + 1)).collect();
    let shared = calls.iter().all(|call| call.0.starts_with(folder));
    mover.grep(s, "db\\.query\\(", if shared { folder } else { "." }, &found.join("\n"), 600);
    for group in calls.chunks(3) {
        mover.step(s);
        for call in group {
            mover.edit(s, &moved(call), 700);
        }
    }
}

fn checks(s: &mut Story, mover: &mut Actor, calls: &[Call], check: &str, tests: u32) {
    mover.step(s);
    let result = if tests == 0 { "No errors in 131 files.".to_owned() } else { format!("{tests} pass\n0 fail") };
    mover.shell(s, check, &result, 0, 1_800);
    mover.step(s);
    mover.say(s, &format!("Moved {} files. `{check}` passes.", calls.len()));
    mover.finish(s);
}

fn payments_ask(s: &mut Story, payments: &mut Actor) {
    const RESET: &str = "bun run db:reset --env test";
    swaps(s, payments, PAYMENTS);
    payments.step(s);
    payments.say(
        s,
        "All six files are moved. The payment tests need a clean test database, so I have to reset that first.",
    );
    let asked = payments.at + 1_000;
    payments.shell(s, RESET, "Dropped and rebuilt harbor_test in 1.9s", 0, 14_600);
    s.permission(
        asked,
        asked + 12_000,
        payments,
        RESET,
        "This empties the local test database and builds it again. It does not touch any other database.",
    );
    checks(s, payments, PAYMENTS, "bun test test/http/payments-api.spec.ts", 12);
}

fn reviewed(s: &mut Story, reviewer: &mut Actor) {
    reviewer.step(s);
    reviewer.shell(
        s,
        "git diff --stat src/berths src/bookings src/payments src/users",
        " 28 files changed, 28 insertions(+), 28 deletions(-)",
        0,
        900,
    );
    reviewer.think(s, "One line in each file. Most of them are the same change. The ones to read closely are those where the old text was not a plain query.");
    reviewer.read(
        s,
        "src/berths/availability.ts",
        66,
        "10   return db.sql`select berth_id from bookings where night = ${night}`;",
        700,
    );
    reviewer.read(
        s,
        "src/bookings/waitlist.ts",
        74,
        "12   return db.sql`select * from waitlist where berth_id = ${berth} order by joined_at, id`;",
        700,
    );
    reviewer.read(
        s,
        "src/payments/payout-report.ts",
        90,
        "37   return db.sql`select * from payouts where day between ${from} and ${to}`;",
        700,
    );
    reviewer.read(
        s,
        "src/berths/berth-search.ts",
        118,
        "41   return db.sql`select * from berths order by ${column}`;",
        900,
    );
    reviewer.step(s);
    reviewer.think(s, "This one is different. The column goes in as a value now. The database then sorts by a fixed word, which is the same for every row.");
    reviewer.grep(s, "sort=", "test/http", "", 800);
    reviewer.step(s);
    reviewer.say(
        s,
        "27 of the 28 files do the same as before. One does not.\n\n`src/berths/berth-search.ts:41` passes the column as a value. The query still runs, but it no longer sorts, and no test would notice. It should use `db.name(column)`.",
    );
    reviewer.finish(s);
}

fn wrap_up(s: &mut Story, lead: &mut Actor) {
    lead.step(s);
    lead.say(
        s,
        "The last 12 files are done, and the reviewer found one real mistake. Berth search takes a column to sort by, and that column went in as a value. The list would come back unsorted without any error.\n\nI will fix that line and add a test for sorting.",
    );
    lead.edit(s, &swap(&SORTED, &new_call(SORTED.3), &fixed_sorted()), 900);
    lead.edit(s, &sort_test(), 1_000);
    lead.step(s);
    lead.say(s, "Now I check that nobody else made the same mistake, and that no old call is left.");
    lead.grep(s, "order by \\$\\{(?!db\\.name)", "src", "", 700);
    lead.grep(s, "db\\.query\\(", "src", "", 700);
    lead.shell(
        s,
        "bun run typecheck && bun test",
        "No errors in 131 files.\n148 pass\n0 fail\nRan 148 tests in 6.2s",
        0,
        3_200,
    );
    lead.step(s);
    lead.say(
        s,
        "All 40 files use `db.sql` now, and all 148 tests pass.\n\n- **One mistake found and fixed:** sorting in berth search. It has a test now.\n- **Same mistake elsewhere:** I searched for it and found none.\n- **Still there:** `db.query` itself, in `src/db/client.ts`. Nothing uses it any more, so you can remove it when you like.\n\nEach file has a change of one line. You can go through them under Review.",
    );
    lead.finish(s);
}

fn seed(now: Millis) -> Seed {
    let mut edits = vec![client()];
    for call in GROUPS.into_iter().flatten() {
        edits.push(if call.0 == SORTED.0 { swap(call, &old_sorted(), &fixed_sorted()) } else { moved(call) });
    }
    edits.push(sort_test());
    kit::seed(
        now,
        story(now).split(),
        &[
            "ses_other_search",
            "ses_other_search_scout",
            "ses_other_search_coder",
            "ses_other_dates",
            "ses_other_payments",
        ],
        edits.iter().map(Edit::diff).collect(),
    )
}

fn script(now: Millis) -> Vec<Beat> {
    story(now).split().beats
}

fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    kit::reply(story(now), session, text, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_forty_files_and_keeps_the_values() {
        assert_eq!(GROUPS.iter().map(|group| group.len()).sum::<usize>(), 40);
        let query = "select * from payouts where day between {from} and {to}";
        assert_eq!(
            old_call(query),
            "  return db.query(\"select * from payouts where day between $1 and $2\", [from, to]);"
        );
        assert_eq!(new_call(query), "  return db.sql`select * from payouts where day between ${from} and ${to}`;");
    }
}
