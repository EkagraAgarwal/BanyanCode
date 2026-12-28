//! A bug report followed from a failing test to a one line fix, with one wrong turn on the way.

use super::kit::{self, Actor, Edit, HOME, Story, change, create};
use super::{Beat, Id, Millis, Scenario, Seed};

pub const SCENARIO: Option<Scenario> = Some(Scenario {
    id: "bug-hunt",
    title: "Find why bookings expire early",
    about: "A lead and a scout follow a bug from a failing test to its cause. The first guess is wrong and they say so.",
    seed,
    script,
    reply,
});

const SEARCH: &str = "List every use of a hold's end time";
const TEST: &str = "bun test test/bookings/extension-requests.spec.ts";

fn test() -> Edit {
    create(
        "test/bookings/extension-requests.spec.ts",
        &[
            "import { expect, test } from \"bun:test\";",
            "import { createHold } from \"../../src/bookings/booking-service\";",
            "import { extendHold } from \"../../src/bookings/extension-requests\";",
            "",
            "test(\"a hold with 15 extra minutes lasts 30 minutes\", () => {",
            "  const start = Date.parse(\"2026-06-01T10:00:00Z\");",
            "  const hold = extendHold(createHold(\"berth-12\", start), 15);",
            "  expect(hold.expiresAt - start).toBe(30 * 60_000);",
            "});",
        ],
    )
}

fn fix() -> Edit {
    change(
        "src/bookings/extension-requests.ts",
        1,
        &[
            "+import { minutes } from \"../lib/dates\";",
            " import type { Hold } from \"./booking-types\";",
            " ",
            " export function extendHold(hold: Hold, extra: number): Hold {",
            "-  return { ...hold, expiresAt: hold.expiresAt + extra * 60 };",
            "+  return { ...hold, expiresAt: hold.expiresAt + minutes(extra) };",
            " }",
        ],
    )
}

fn story(now: Millis) -> Story {
    let mut s = Story::new(now, "hunt");
    let mut lead = s.actor("lead", "orchestrator", kit::muse("high"), HOME);
    let mut scout = s.actor("scout", "scout", kit::deepseek(), HOME);

    lead.open(&mut s, 0, "Find why bookings expire early", None);
    lead.asked(
        &mut s,
        "A boat owner held a berth, asked for 15 more minutes, and still lost it at the first deadline. The screen showed the new time. Please find out why and fix it.",
    );
    lead.step(&mut s);
    lead.think(
        &mut s,
        "A hold lasts 15 minutes. The owner extended it and the screen showed 30, but the hold was gone after 15. Either the longer time is not saved, or something removes the hold too soon.",
    );
    lead.grep(
        &mut s,
        "expiresAt",
        "src",
        "src/bookings/booking-service.ts:34\nsrc/bookings/extension-requests.ts:5\nsrc/bookings/hold-expiry.ts:12\nsrc/jobs/expiry-sweeper.ts:19\nsrc/jobs/stale-holds.ts:8",
        9_000,
    );
    lead.read(
        &mut s,
        "src/bookings/hold-expiry.ts",
        46,
        "10 export function isExpired(hold: Hold, now = Date.now()) {\n12   return hold.expiresAt <= now;\n13 }",
        6_000,
    );
    lead.wait(8_000);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "I will do this in three steps:\n\n1. Write a test that fails the way the owner described.\n2. Find what makes it fail.\n3. Fix that and nothing else.\n\nA scout is listing every place that sets or reads the end time of a hold, so we do not miss one.",
    );
    lead.send(
        &mut s,
        &mut scout,
        SEARCH,
        "Find every place in src that sets, changes or reads expiresAt on a hold. For each one give the file, the line, and whether the number is in seconds or milliseconds.",
    );
    scout.wait(1_000);
    scout.step(&mut s);
    scout.grep(
        &mut s,
        "expiresAt\\s*[:=]",
        "src",
        "src/bookings/booking-service.ts:34\nsrc/bookings/extension-requests.ts:5",
        7_000,
    );
    scout.read(
        &mut s,
        "src/jobs/stale-holds.ts",
        38,
        "8 const stale = holds.filter((hold) => isExpired(hold));",
        5_000,
    );
    scout.read(
        &mut s,
        "src/jobs/expiry-sweeper.ts",
        64,
        "19 for (const hold of await loadHolds()) {\n20   if (isExpired(hold)) await release(hold);\n21 }",
        5_000,
    );
    lead.wait(12_000);
    lead.edit(&mut s, &test(), 2_500);
    s.opens(lead.at + 600);

    lead.wait(1_600);
    lead.shell(
        &mut s,
        TEST,
        "a hold with 15 extra minutes lasts 30 minutes\n  Expected: 1800000\n  Received: 900900\n0 pass\n1 fail",
        1,
        2_600,
    );
    scout.at = scout.at.max(lead.at + 900);

    wrong_turn(&mut s, &mut lead);
    scout_reports(&mut s, &mut scout);
    lead.hear(&mut s, &scout, SEARCH);

    lead.wait(1_200);
    lead.step(&mut s);
    lead.think(
        &mut s,
        "900900 is 15 minutes plus 900. The extra 15 minutes added 900 milliseconds, which is 15 times 60. That line counts in seconds.",
    );
    lead.read(
        &mut s,
        "src/bookings/extension-requests.ts",
        7,
        "3 export function extendHold(hold: Hold, extra: number): Hold {\n4   return { ...hold, expiresAt: hold.expiresAt + extra * 60 };\n5 }",
        900,
    );
    lead.say(
        &mut s,
        "Found it. `extendHold` adds `extra * 60`, which is seconds. The end time is in milliseconds, so 15 extra minutes became less than one second. The other places already use the `minutes` helper, so I will use it here too.",
    );
    lead.edit(&mut s, &fix(), 1_100);
    lead.shell(&mut s, TEST, "a hold with 15 extra minutes lasts 30 minutes\n1 pass\n0 fail", 0, 2_200);
    lead.wait(900);

    lead.step(&mut s);
    lead.say(&mut s, "The test passes now. I will run the other booking tests to see that nothing else moved.");
    lead.shell(&mut s, "bun test test/bookings test/http", "31 pass\n0 fail\nRan 31 tests in 2.6s", 0, 3_200);
    lead.wait(700);

    lead.step(&mut s);
    lead.say(
        &mut s,
        "Fixed. Holds now keep the extra time an owner asks for.\n\n- **Cause:** `extendHold` in `src/bookings/extension-requests.ts` added seconds to a time in milliseconds.\n- **Fix:** one line, using the same `minutes` helper as the rest of the code.\n- **Check:** a new test failed before the fix and passes after it. All 31 booking and API tests pass.\n\nI did not change the sweeper. Holds that were extended before this fix keep their old end time, and they run out within 15 minutes anyway.",
    );
    lead.finish(&mut s);
    s
}

fn wrong_turn(s: &mut Story, lead: &mut Actor) {
    lead.step(s);
    lead.think(
        s,
        "The test fails the same way. The hold lost almost all of the extra time. The sweeper removes holds every minute, so it is the first place I would look.",
    );
    lead.say(
        s,
        "The test fails just like the report: the hold ends after 15 minutes, not 30. My first guess is the sweeper, the job that removes old holds. It may work from an old copy of the end time.",
    );
    lead.read(
        s,
        "src/jobs/expiry-sweeper.ts",
        64,
        "17 export async function sweep() {\n18   // runs every minute\n19   for (const hold of await loadHolds()) {\n20     if (isExpired(hold)) await release(hold);",
        1_200,
    );
    lead.read(
        s,
        "src/bookings/booking-repository.ts",
        88,
        "41 export async function loadHolds() {\n42   return db.query(\"select * from holds\");\n43 }",
        1_000,
    );
    lead.wait(700);
    lead.step(s);
    lead.say(
        s,
        "That guess was wrong. The sweeper loads the holds fresh on every run and only removes the ones that are over. My test also fails without the sweeper running. So the end time is already wrong when it is saved.",
    );
}

fn scout_reports(s: &mut Story, scout: &mut Actor) {
    scout.step(s);
    scout.think(s, "Two places set the end time. I still need the unit each of them uses.");
    scout.read(
        s,
        "src/bookings/booking-service.ts",
        120,
        "33 const now = start ?? Date.now();\n34 return { berth, expiresAt: now + minutes(15) };",
        1_500,
    );
    scout.read(
        s,
        "src/lib/dates.ts",
        52,
        "7 /** Minutes as milliseconds. */\n8 export const minutes = (count: number) => count * 60_000;",
        1_400,
    );
    scout.read(
        s,
        "src/bookings/extension-requests.ts",
        7,
        "4   return { ...hold, expiresAt: hold.expiresAt + extra * 60 };",
        1_300,
    );
    scout.step(s);
    scout.say(
        s,
        "Two places set the end time of a hold:\n\n- `src/bookings/booking-service.ts:34` adds `minutes(15)`, in milliseconds.\n- `src/bookings/extension-requests.ts:4` adds `extra * 60`, in seconds.\n\nThree places only read it: `hold-expiry.ts`, `expiry-sweeper.ts` and `stale-holds.ts`. All three expect milliseconds.",
    );
    scout.finish(s);
}

fn seed(now: Millis) -> Seed {
    kit::seed(
        now,
        story(now).split(),
        &["ses_other_flaky", "ses_other_dates", "ses_other_map", "ses_other_availability"],
        vec![fix().diff(), test().diff()],
    )
}

fn script(now: Millis) -> Vec<Beat> {
    story(now).split().beats
}

fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    kit::reply(story(now), session, text, now)
}
