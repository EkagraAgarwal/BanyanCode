//! The user changes the task while two agents work on it. One is stopped, the other goes on.

use super::kit::{self, Actor, Edit, HOME, Story, change};
use super::{Beat, Id, Millis, Scenario, Seed};

pub const SCENARIO: Option<Scenario> = Some(Scenario {
    id: "steer",
    title: "Change your mind halfway",
    about: "Two agents work on a slow report. A new message arrives while they work, so the lead stops one of them and goes on with the other.",
    seed,
    script,
    reply,
});

const MEASURE: &str = "bun run bench reports/occupancy";
const INDEX: &str = "Database: add the missing index";

fn index() -> Edit {
    change(
        "src/db/migrations.ts",
        92,
        &[
            "   \"create index holds_expires_at on holds (expires_at)\",",
            "+  \"create index bookings_night_berth on bookings (night, berth_id)\",",
            " ];",
        ],
    )
}

fn one_query() -> Edit {
    change(
        "src/reports/occupancy-report.ts",
        20,
        &[
            " export async function occupancy(from: Date, to: Date) {",
            "-  const nights = [];",
            "-  for (const night of days(from, to)) {",
            "-    nights.push(await db.query(\"select count(*) from bookings where night = $1\", [night]));",
            "-  }",
            "-  return nights;",
            "+  return db.query(",
            "+    \"select count(berth_id) from nights left join bookings using (night) where night between $1 and $2 group by night\",",
            "+    [from, to],",
            "+  );",
            " }",
        ],
    )
}

fn story(now: Millis) -> Story {
    let mut s = Story::new(now, "turn");
    let mut lead = s.actor("lead", "orchestrator", kit::muse("high"), HOME);
    let mut cache = s.actor("cache", "coder", kit::kimi(), HOME);
    let mut database = s.actor("database", "coder", kit::deepseek(), HOME);

    lead.open(&mut s, 0, "Make the occupancy report faster", None);
    lead.asked(&mut s, "The occupancy report takes ten seconds to load. Please make it faster.");
    lead.step(&mut s);
    lead.think(&mut s, "First I want to see where the ten seconds go.");
    lead.read(
        &mut s,
        "src/reports/occupancy-report.ts",
        64,
        "20 export async function occupancy(from: Date, to: Date) {\n21   const nights = [];\n22   for (const night of days(from, to)) {\n23     nights.push(await db.query(\"select count(*) from bookings where night = $1\", [night]));",
        4_000,
    );
    lead.read(&mut s, "src/admin/reports.ts", 90, "31 router.get(\"/reports/occupancy\", async (req) => {", 3_000);
    lead.grep(&mut s, "create index", "src/db", "src/db/migrations.ts:71\nsrc/db/migrations.ts:92", 2_000);
    lead.wait(4_000);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "The report asks the database once for every night, and each time it reads all bookings. I see two ways to make it faster, and they do not depend on each other:\n\n- **Cache:** keep a finished report for an hour and show it again.\n- **Database:** ask once for all nights, with an index that fits.\n\nI am trying both at the same time.",
    );
    lead.send(
        &mut s,
        &mut cache,
        "Cache: keep reports for an hour",
        "Keep each finished occupancy report in src/lib/cache.ts for one hour, and use it when someone asks for the same dates again. Read first how the other caches work.",
    );
    lead.send(
        &mut s,
        &mut database,
        INDEX,
        "Change src/reports/occupancy-report.ts to use one query for all nights. Add an index on bookings that fits it. The numbers must stay the same.",
    );
    s.opens(database.at + 2_400);

    caching(&mut s, &mut cache);
    lead.step(&mut s);
    lead.say(&mut s, "While they work, I am measuring how long the report takes now, with a full year of bookings.");
    lead.shell(&mut s, MEASURE, "occupancy, 365 nights: 10.4s", 0, 7_500);
    let written = lead.at - 3_400;
    lead.told(
        &mut s,
        written,
        "One more thing: please do not show saved numbers. The harbour office uses this report to assign berths, so it has to be live.",
    );
    lead.step(&mut s);
    lead.think(&mut s, "That rules out the cache. The database change always gives live numbers, so it can go on.");
    lead.say(
        &mut s,
        "Understood, live numbers only. That rules out the cache, so I am stopping that agent. It has only read files so far, and there is nothing to undo. The database change always shows live numbers, so it goes on.",
    );
    lead.stop(&mut s, &mut cache, "The user needs live numbers, so no cache.");
    querying(&mut s, &mut database);
    lead.hear(&mut s, &database, INDEX);

    lead.step(&mut s);
    lead.say(&mut s, "The database part is ready. I will measure it the same way as before.");
    lead.shell(&mut s, MEASURE, "occupancy, 365 nights: 0.3s", 0, 2_600);
    lead.shell(&mut s, "bun test test/http", "38 pass\n0 fail\nRan 38 tests in 2.2s", 0, 2_400);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "The report now loads in 0.3 seconds instead of 10.4, and the numbers are live.\n\n- It asks the database once, not once for every night.\n- A new index helps the database find the right bookings.\n- Nothing is saved for later. I stopped the cache as soon as I read your message, and none of it is in your project.\n\nThe change is in two files. The index is a migration, so it has to run on your server when you deploy.",
    );
    lead.finish(&mut s);
    s
}

fn caching(s: &mut Story, cache: &mut Actor) {
    cache.wait(300);
    cache.step(s);
    cache.read(
        s,
        "src/lib/cache.ts",
        58,
        "9 export function remember<T>(key: string, ms: number, make: () => Promise<T>) {",
        1_300,
    );
    cache.grep(s, "remember\\(", "src", "src/berths/marina-map.ts:28\nsrc/search/facets.ts:16", 1_500);
    cache.read(
        s,
        "src/berths/marina-map.ts",
        77,
        "28 return remember(`pins:${marina}`, 60_000, () => berthPins(marina));",
        1_600,
    );
    cache.step(s);
    cache.think(s, "The map keeps its pins for a minute under a key with the marina in it. A report would need both dates in its key.");
    cache.read(s, "src/reports/report-scheduler.ts", 70, "14 every(\"night\", () => refreshReports());", 1_800);
    cache.read(
        s,
        "src/reports/report-types.ts",
        41,
        "6 export type Occupancy = { night: Date; count: number };",
        1_700,
    );
    cache.step(s);
    cache.think(
        s,
        "I have what I need. The place for this is around the call in the report itself, so every caller gets it.",
    );
}

fn querying(s: &mut Story, database: &mut Actor) {
    database.wait(200);
    database.step(s);
    database.read(
        s,
        "src/reports/occupancy-report.ts",
        64,
        "22   for (const night of days(from, to)) {\n23     nights.push(await db.query(\"select count(*) from bookings where night = $1\", [night]));",
        1_500,
    );
    database.read(
        s,
        "src/db/migrations.ts",
        93,
        "92   \"create index holds_expires_at on holds (expires_at)\",\n93 ];",
        1_400,
    );
    database.step(s);
    database.think(s, "One query can count every night at once. Sorting by night keeps the order the page expects.");
    database.edit(s, &one_query(), 2_200);
    database.edit(s, &index(), 1_700);
    database.step(s);
    database.shell(
        s,
        "bun run db:migrate && bun run typecheck",
        "Applied 1 migration\nNo errors in 131 files.",
        0,
        3_000,
    );
    database.shell(s, "bun run bench reports/occupancy --compare HEAD", "365 nights compared, 0 differences", 0, 2_600);
    database.step(s);
    database.say(
        s,
        "The report uses one query for all nights now, and there is an index on night and berth. I compared a full year with the old code: 365 nights, no differences.",
    );
    database.finish(s);
}

fn seed(now: Millis) -> Seed {
    kit::seed(
        now,
        story(now).split(),
        &["ses_other_search", "ses_other_search_scout", "ses_other_search_coder", "ses_other_exports", "ses_other_map"],
        vec![index().diff(), one_query().diff()],
    )
}

fn script(now: Millis) -> Vec<Beat> {
    story(now).split().beats
}

fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    kit::reply(story(now), session, text, now)
}
